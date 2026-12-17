use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use whatsapp_rust::download::{DownloadLimits, DownloadParams, DownloadWriter, Downloadable};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::wacore::poll::compute_option_hash;
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::{
    BlockingError, ClearChatOptions, CommunityError, CreateCommunityOptions, CreateSubgroupOptions,
    EditRequest, EventCreationParams, EventResponseType, GroupCreateOptions, GroupDescription,
    GroupError, GroupHierarchy, GroupParticipantOptions, GroupSubject, Jid, JoinGroupResult,
    MediaRetryResult, MediaReuploadRequest, MemberAddMode, MembershipApprovalMode, MessageRef,
    NewsletterMediaType, NewsletterMessage, NewsletterMessageType, NewsletterMetadata,
    NewsletterMyAddOns, NewsletterRole, NewsletterVerification, PinDuration, PreviousDescription, ProfilePictureLookup, ProfilePictureRequest,
    ProfilePictureTarget, ProfilePictureType, PushNameOutcome, SecurityCodeVersion, SpamFlow,
    SpamReportRequest, StarredMessages, StatusPrivacySetting, StatusSendOptions, SubgroupKind,
    TextStatusExpiry,
};

use whatsapp_rust::download::MediaType;
use whatsapp_rust::waproto::protobuf::{Enumeration as _, MessageField};

use super::core::{
    ChatFlags, Core, OwnStatusMeta, PendingAction, PendingReadBatches, jid_of, lock, now, set_last,
};
use super::jid;
use super::outgoing::{NOT_CONNECTED, encode_group_avatar, raw_message};
use crate::media::StickerCatalog;
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    CHANNEL_PAGE_SIZE, CallOutcome, CallRecord, ChannelPollOption, ChannelPost, ChannelPostKind,
    ChannelReactionCount, ChannelRole, ChannelSummary, ChatFilter, ChatId, ChatKind, ChatLabel,
    ChatSummary, CommentItem, CommunitySubgroup,
    CommunitySummary, ContactInfo, EventRsvp, EventRsvpStatus, GroupInfo, GroupJoinRequest,
    GroupParticipant, GroupParticipantAction, MUTED_FOREVER, MediaMeta, MediaStatus, MessageId,
    MessageItem, MessageKind, OwnProfile, PollOption, PollVote, PresenceState, PrivacyScope,
    PrivacySettingKind, PrivacySettings, Reaction, ReceiptState, STATUS_TTL_SECS,
    SearchMediaFilter, StatusAuthorGroup, StatusContent, StatusItem, UserId,
    full_avatar_path,
};

async fn run_remote<F, Fut>(
    core: &Core,
    client: Option<Arc<Client>>,
    chat: &ChatId,
    what: &'static str,
    call: F,
) -> bool
where
    F: FnOnce(Arc<Client>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let Some(client) = client else {
        offline(core, chat, what);
        return false;
    };
    match call(client).await {
        Ok(()) => true,
        Err(error) => {
            core.error(Some(chat.clone()), format!("Could not {what}: {error}"));
            false
        }
    }
}

pub fn offline(core: &Core, chat: &ChatId, what: &str) {
    core.error(
        Some(chat.clone()),
        format!("Could not {what}: {NOT_CONNECTED}"),
    );
}

pub fn load_messages(
    core: &Core,
    chat: ChatId,
    before: Option<crate::domain::MessageCursor>,
    limit: usize,
) {
    let chat = core.resolve_merged(&chat);
    let Some(mut messages) = core.checked(core.store.list_messages(
        &chat,
        before.as_ref(),
        limit.saturating_add(1),
    )) else {
        return;
    };
    let has_more = messages.len() > limit;
    if has_more {
        messages.drain(..messages.len() - limit);
    }
    core.emit(BackendEvent::MessagesLoaded {
        chat,
        before,
        messages,
        has_more,
    });
}

pub fn load_around(core: &Core, chat: ChatId, anchor: MessageId, limit: usize) {
    let chat = core.resolve_merged(&chat);
    let Some(messages) = core.checked(core.store.list_messages_around(&chat, &anchor, limit))
    else {
        return;
    };
    if messages.is_empty() {
        core.error(Some(chat), "That message is no longer available");
        return;
    }
    core.emit(BackendEvent::MessagesAroundLoaded {
        chat,
        anchor,
        messages,
    });
}

pub async fn fetch_remote_history(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    oldest_id: MessageId,
    oldest_from_me: bool,
    oldest_timestamp: i64,
    count: u32,
) -> Option<String> {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "load older messages");
        core.emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
        return None;
    };
    let chat_jid = match jid_of(chat.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(
                Some(chat.clone()),
                format!("Could not load older messages: {error}"),
            );
            core.emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
            return None;
        }
    };
    let count = if count == 0 { 50 } else { count.clamp(1, 100) };
    let oldest_timestamp_ms = oldest_timestamp.saturating_mul(1000);
    match client
        .fetch_message_history(
            &chat_jid,
            oldest_id.as_str(),
            oldest_from_me,
            oldest_timestamp_ms,
            count as i32,
        )
        .await
    {
        Ok(request_id) => Some(request_id),
        Err(error) => {
            core.error(
                Some(chat.clone()),
                format!("Could not load older messages: {error}"),
            );
            core.emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
            None
        }
    }
}

pub fn search(
    core: &Core,
    request_id: u64,
    query: &str,
    chat: Option<&ChatId>,
    filter: Option<SearchMediaFilter>,
    limit: usize,
) {
    let resolved = chat.map(|c| core.resolve_merged(c));
    if let Some(hits) = core.checked(core.store.search_messages_filtered(
        query,
        resolved.as_ref(),
        filter,
        limit,
    )) {
        core.emit(BackendEvent::SearchResults { request_id, hits });
    }
}

pub fn jump_to_date(core: &Core, chat: ChatId, timestamp: i64) {
    let chat = core.resolve_merged(&chat);
    let Some(found) = core.checked(core.store.find_message_on_or_after(&chat, timestamp)) else {
        return;
    };
    match found {
        Some(anchor) => load_around(core, chat, anchor, 50),
        None => core.emit(BackendEvent::Toast {
            message: "No messages on or after that date".to_owned(),
            is_error: false,
        }),
    }
}

pub fn load_gallery(core: &Core, chat: ChatId, limit: usize) {
    let chat = core.resolve_merged(&chat);
    let limit = if limit == 0 { 200 } else { limit.min(500) };
    if let Some(messages) = core.checked(core.store.list_chat_gallery(&chat, limit)) {
        core.emit(BackendEvent::ChatGalleryLoaded { chat, messages });
    }
}

pub fn load_common_groups(core: &Core, user: UserId) {
    let canonical = core.canonical_str(user.as_str());
    if let Some(groups) = core.checked(core.store.list_common_groups(&UserId::new(canonical))) {
        core.emit(BackendEvent::CommonGroupsLoaded { user, groups });
    }
}

pub async fn load_blocklist(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = client else {
        core.emit(BackendEvent::BlocklistLoaded(Vec::new()));
        return;
    };
    match client.blocking().get_blocklist().await {
        Ok(entries) => {
            let mut users: Vec<UserId> = Vec::new();
            for entry in entries {
                let canonical = core.canonical(&entry.jid, None);
                let user = UserId::new(canonical);
                if !users.contains(&user) {
                    users.push(user);
                }
            }
            core.emit(BackendEvent::BlocklistLoaded(users));
        }
        Err(error) => core.error(None, format!("Could not load blocked contacts: {error}")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BlockIdentities {
    lid: Option<String>,
    pn: Option<String>,
}

fn known_block_identities(core: &Core, user: &UserId) -> Result<BlockIdentities, String> {
    let raw = jid_of(user.as_str())?;
    let bare = raw.to_non_ad();
    if !(bare.is_lid() || bare.is_pn()) {
        return Err("This contact can't be blocked".to_owned());
    }
    let bare_str = bare.to_non_ad_string();
    let canonical = core.canonical(&bare, None);
    let mut lid = None;
    let mut pn = None;
    for candidate in [bare_str.clone(), canonical] {
        let Ok(parsed) = jid_of(&candidate) else {
            continue;
        };
        if parsed.is_lid() {
            lid = Some(parsed.to_non_ad_string());
        } else if parsed.is_pn() {
            pn = Some(parsed.to_non_ad_string());
        }
    }
    if (lid.is_none() || pn.is_none())
        && let Some(swapped) = core.swap_user(&bare_str)
        && let Ok(parsed) = jid_of(&swapped)
    {
        if parsed.is_lid() {
            lid = Some(parsed.to_non_ad_string());
        } else if parsed.is_pn() {
            pn = Some(parsed.to_non_ad_string());
        }
    }
    Ok(BlockIdentities { lid, pn })
}

fn missing_block_mapping(ids: &BlockIdentities, bare: &Jid, blocked: bool) -> bool {
    if !blocked && bare.is_lid() {
        return false;
    }
    ids.lid.is_none() || ids.pn.is_none()
}

async fn resolve_block_jid(
    core: &Core,
    client: &Client,
    user: &UserId,
    blocked: bool,
) -> Result<Jid, String> {
    let raw = jid_of(user.as_str())?;
    let bare = raw.to_non_ad();
    let mut ids = known_block_identities(core, user)?;
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&bare).await {
        let lid = format!("{}@lid", entry.lid);
        let pn = format!("{}@s.whatsapp.net", entry.phone_number);
        if let (Some(lid_jid), Some(pn_jid)) = (jid::parse(&lid), jid::parse(&pn)) {
            core.learn(&lid_jid, &pn_jid);
            ids.lid = Some(lid_jid.to_non_ad_string());
            ids.pn = Some(pn_jid.to_non_ad_string());
        }
    }
    if missing_block_mapping(&ids, &bare, blocked) {
        return Err(
            "WhatsApp hasn't shared a phone-number mapping for this contact yet. \
             Try again after exchanging a message."
                .to_owned(),
        );
    }
    let target = bare.clone();
    if let (Some(lid), Some(pn)) = (&ids.lid, &ids.pn)
        && client
            .get_lid_pn_entry(&bare)
            .await
            .ok()
            .flatten()
            .is_none()
    {
        let lid_user = lid.split('@').next().unwrap_or(lid.as_str());
        let pn_user = pn.split('@').next().unwrap_or(pn.as_str());
        let _ = client
            .add_lid_pn_mapping(
                lid_user,
                pn_user,
                whatsapp_rust::lid_pn_cache::LearningSource::Other,
            )
            .await;
    }
    Ok(target)
}

pub async fn set_blocked(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    blocked: bool,
) {
    let action = if blocked { "block" } else { "unblock" };
    let Some(client) = client else {
        core.error(
            Some(ChatId::new(user.0.clone())),
            format!("Could not {action} this contact: {NOT_CONNECTED}"),
        );
        return;
    };
    let target = match resolve_block_jid(&core, &client, &user, blocked).await {
        Ok(jid) => jid,
        Err(error) => {
            core.error(
                Some(ChatId::new(user.0.clone())),
                format!("Could not {action} this contact: {error}"),
            );
            return;
        }
    };
    let result = if blocked {
        client.blocking().block(&target).await
    } else {
        client.blocking().unblock(&target).await
    };
    match result {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: if blocked {
                    "Contact blocked".to_owned()
                } else {
                    "Contact unblocked".to_owned()
                },
                is_error: false,
            });
            load_blocklist(core, Some(client)).await;
        }
        Err(error) => {
            let detail = match error {
                BlockingError::InvalidJid(reason) => reason,
                other => other.to_string(),
            };
            core.error(
                Some(ChatId::new(user.0.clone())),
                format!("Could not {action} this contact: {detail}"),
            );
        }
    }
}

fn spam_media_type(kind: &MessageKind) -> Option<&'static str> {
    match kind {
        MessageKind::Image { .. } => Some("image"),
        MessageKind::Video { .. } => Some("video"),
        MessageKind::Audio { .. } => Some("audio"),
        MessageKind::Document { .. } => Some("document"),
        MessageKind::Sticker { .. } => Some("sticker"),
        _ => None,
    }
}

fn spam_local_type(kind: &MessageKind) -> &'static str {
    match kind {
        MessageKind::Text(_) => "text",
        MessageKind::Image { .. } => "image",
        MessageKind::Video { .. } => "video",
        MessageKind::Audio { .. } => "audio",
        MessageKind::Document { .. } => "document",
        MessageKind::Sticker { .. } => "sticker",
        MessageKind::Poll { .. } => "poll",
        MessageKind::Event { .. } => "event",
        MessageKind::Location { .. } => "location",
        MessageKind::ContactCard { .. } => "contact",
        MessageKind::GroupInvite { .. } => "group_invite",
        MessageKind::System(_) => "system",
        MessageKind::Unavailable => "unavailable",
    }
}

pub fn build_spam_report(
    core: &Core,
    chat: &ChatId,
    message_id: Option<&MessageId>,
) -> Result<SpamReportRequest, String> {
    let chat = core.resolve_merged(chat);
    let chat_jid = jid_of(chat.as_str())?;
    let is_group = chat.as_str().ends_with("@g.us");
    let mut request = SpamReportRequest {
        spam_flow: if message_id.is_some() {
            SpamFlow::MessageMenu
        } else if is_group {
            SpamFlow::GroupInfoReport
        } else {
            SpamFlow::ContactInfo
        },
        ..SpamReportRequest::default()
    };
    if is_group {
        request.group_jid = Some(chat_jid.clone());
        request.group_subject = core
            .get_chat(&chat)
            .map(|summary| summary.title)
            .filter(|subject| !subject.trim().is_empty());
    }
    match message_id {
        Some(id) => {
            let message = core
                .get_message(&chat, id)
                .filter(|message| !message.deleted)
                .ok_or_else(|| "That message is no longer available".to_owned())?;
            request.message_id = id.0.clone();
            request.message_timestamp = u64::try_from(message.timestamp.max(0)).unwrap_or(0);
            if is_group {
                let wire = core.wire_sender(&message);
                request.participant_jid = jid::parse(&wire)
                    .or_else(|| jid::parse(message.sender_id.as_str()))
                    .or_else(|| Some(chat_jid.clone()))
                    .map(|jid| jid.to_non_ad());
            } else {
                request.from_jid = Some(chat_jid.to_non_ad());
            }
            request.raw_message = core.checked(core.store.get_raw_message(&chat, id)).flatten();
            request.media_type = spam_media_type(&message.kind).map(str::to_owned);
            request.local_message_type = Some(spam_local_type(&message.kind).to_owned());
        }
        None => {
            request.message_timestamp = u64::try_from(now()).unwrap_or(0);
            if !is_group {
                request.from_jid = Some(chat_jid.to_non_ad());
            }
        }
    }
    Ok(request)
}

pub async fn report_spam(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: Option<MessageId>,
    block_after: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "report to WhatsApp");
        return;
    };
    let request = match build_spam_report(&core, &chat, message_id.as_ref()) {
        Ok(request) => request,
        Err(error) => {
            core.error(Some(chat), format!("Could not report to WhatsApp: {error}"));
            return;
        }
    };
    match client.send_spam_report(request).await {
        Ok(_) => {
            core.emit(BackendEvent::Toast {
                message: "Thanks for reporting".to_owned(),
                is_error: false,
            });
            if block_after && !chat.as_str().ends_with("@g.us") {
                set_blocked(core.clone(), Some(client), UserId::new(chat.0.clone()), true).await;
            }
        }
        Err(error) => core.error(
            Some(chat),
            format!("Could not report to WhatsApp: {error}"),
        ),
    }
}

pub async fn fetch_security_code(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
) {
    let fail = |core: &Core, message: String| {
        core.error(
            Some(ChatId::new(user.0.clone())),
            format!("Could not load security code: {message}"),
        );
        core.emit(BackendEvent::SecurityCodeLoaded {
            user: user.clone(),
            digits: String::new(),
            qr_data: None,
        });
    };
    let Some(client) = client else {
        fail(&core, NOT_CONNECTED.to_owned());
        return;
    };
    let raw = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            fail(&core, error);
            return;
        }
    };
    let bare = raw.to_non_ad();
    let (peer, version) = if bare.is_lid() {
        let mut resolved_pn = None;
        if let Ok(Some(entry)) = client.get_lid_pn_entry(&bare).await {
            let lid = format!("{}@lid", entry.lid);
            let pn = format!("{}@s.whatsapp.net", entry.phone_number);
            if let (Some(lid_jid), Some(pn_jid)) = (jid::parse(&lid), jid::parse(&pn)) {
                core.learn(&lid_jid, &pn_jid);
                resolved_pn = Some(pn_jid.to_non_ad());
            }
        }
        if resolved_pn.is_none()
            && let Some(swapped) = core.swap_user(user.as_str())
            && let Some(pn_jid) = jid::parse(&swapped)
            && pn_jid.is_pn()
        {
            resolved_pn = Some(pn_jid.to_non_ad());
        }
        match resolved_pn {
            Some(pn) => (pn, SecurityCodeVersion::V3),
            None => (bare.clone(), SecurityCodeVersion::V4),
        }
    } else if bare.is_pn() {
        (bare.clone(), SecurityCodeVersion::V3)
    } else {
        fail(&core, "This contact can't be verified".to_owned());
        return;
    };
    match client.signal().security_code(&peer, version).await {
        Ok(raw_digits) => {
            let digits: String = raw_digits.chars().filter(char::is_ascii_digit).collect();
            if digits.len() != 60 {
                fail(&core, "WhatsApp returned an unexpected security code".to_owned());
                return;
            }
            core.emit(BackendEvent::SecurityCodeLoaded {
                user,
                digits,
                qr_data: None,
            });
        }
        Err(error) => fail(&core, error.to_string()),
    }
}

pub fn load_contacts(core: &Core) {
    if let Some(contacts) = core.checked(core.store.list_contacts()) {
        core.emit(BackendEvent::ContactsLoaded(contacts));
    }
}

pub const CALL_LOG_LIMIT: usize = 500;

fn resolved_call_record(core: &Core, mut record: CallRecord) -> CallRecord {
    if record.is_group {
        if let Some(chat_id) = record.chat_id.as_ref() {
            let name = core
                .get_group(chat_id)
                .map(|group| group.subject)
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    core.get_chat(chat_id)
                        .map(|chat| chat.title)
                        .filter(|name| !name.trim().is_empty())
                });
            if let Some(name) = name {
                record.peer_name = name;
            }
        }
    } else {
        let name = core
            .contact(record.peer_id.as_str())
            .map(|contact| contact.display_name())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| {
                core.get_chat(&ChatId::new(record.peer_id.as_str()))
                    .map(|chat| chat.title)
                    .filter(|name| !name.trim().is_empty())
            });
        if let Some(name) = name {
            record.peer_name = name;
        } else if record.peer_name.trim().is_empty() {
            record.peer_name = core.name_of(record.peer_id.as_str());
        }
    }
    record
}

pub fn load_call_logs(core: &Core) {
    let Some(records) = core.checked(core.store.list_call_logs(CALL_LOG_LIMIT)) else {
        return;
    };
    let records = records
        .into_iter()
        .map(|record| resolved_call_record(core, record))
        .collect();
    core.emit(BackendEvent::CallLogsLoaded(records));
}

pub async fn decline_incoming_call(core: Arc<Core>, client: Option<Arc<Client>>, call_id: String) {
    let incoming = core.take_incoming_call(&call_id);
    if let Some(incoming) = incoming.as_ref()
        && let Some(client) = client.filter(|client| client.is_socket_connected())
        && let Err(error) = client.voip().reject(incoming).await
    {
        tracing::warn!(%error, "could not reject incoming call");
    }
    let existing = core
        .checked(core.store.list_call_logs(usize::MAX))
        .and_then(|records| {
            records
                .into_iter()
                .find(|record| record.call_id == call_id)
        });
    if let Some(mut record) = existing
        && (incoming.is_some() || record.outcome == CallOutcome::Ongoing)
    {
        record.outcome = CallOutcome::Declined;
        record.duration_secs = None;
        let record = resolved_call_record(&core, record);
        let _ = core.checked(core.store.upsert_call_log(&record));
    }
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: call_id.clone(),
        reason: "declined".to_owned(),
    });
    load_call_logs(&core);
}

pub fn silence_incoming_call(core: &Core, call_id: String) {
    let _ = core.take_incoming_call(&call_id);
    core.emit(BackendEvent::IncomingCallEnded {
        call_id,
        reason: "silenced".to_owned(),
    });
}

pub fn delete_call_log(core: &Core, call_id: String) {
    let _ = core.checked(core.store.delete_call_log(&call_id));
    load_call_logs(core);
}

pub fn clear_call_logs(core: &Core) {
    let _ = core.checked(core.store.clear_call_logs());
    load_call_logs(core);
}

pub fn load_starred(core: &Core, chat: Option<ChatId>, limit: usize) {
    let chat = chat.map(|c| core.resolve_merged(&c));
    let limit = limit.min(500);
    if let Some(messages) = core.checked(core.store.list_starred_messages(chat.as_ref(), limit)) {
        core.emit(BackendEvent::StarredMessagesLoaded { chat, messages });
    }
}

pub fn load_message_info(core: &Core, chat: ChatId, message_id: MessageId) {
    let chat = core.resolve_merged(&chat);
    let mut receipts = match core
        .checked(core.store.list_message_receipts(&chat, &message_id))
    {
        Some(receipts) => receipts,
        None => return,
    };
    let group = core.get_group(&chat);
    for entry in &mut receipts {
        let id = entry.user_id.as_str();
        let canonical = core.canonical_str(id);
        let group_name = group.as_ref().and_then(|group| {
            group
                .participants
                .iter()
                .find(|participant| {
                    participant.id.as_str() == id
                        || participant.id.as_str() == canonical.as_str()
                        || participant.wire.as_deref() == Some(id)
                })
                .and_then(|participant| participant.name.clone())
                .filter(|name| !name.trim().is_empty())
        });
        let contact_name = core
            .contact(id)
            .map(|contact| contact.display_name())
            .filter(|name| !name.trim().is_empty());
        let name = group_name.or(contact_name).unwrap_or_else(|| core.name_of(id));
        entry.user_name = (!name.trim().is_empty()).then_some(name);
    }
    core.emit(BackendEvent::MessageInfoLoaded {
        chat,
        message_id,
        receipts,
    });
}

pub fn load_stickers(core: &Core) {
    core.emit(BackendEvent::StickersLoaded(core.sticker_entries()));
}

pub fn import_sticker(core: &Core, path: &std::path::Path) {
    match StickerCatalog::import_webp(&core.cache_dir, path, now()) {
        Ok(entry) => {
            core.update_sticker_catalog(|catalog| catalog.add_imported(entry));
        }
        Err(error) => {
            let message = if error.kind() == std::io::ErrorKind::InvalidData {
                "Only WebP stickers can be imported".to_owned()
            } else {
                format!("Could not import the sticker: {error}")
            };
            core.error(None, message);
        }
    }
}

pub fn set_sticker_favorite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    favorite: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core
        .get_message(&chat, &id)
        .filter(|m| !m.deleted && matches!(m.kind, MessageKind::Sticker { .. }));
    let path = message
        .as_ref()
        .and_then(|m| m.kind.media())
        .and_then(|m| m.local_path.clone())
        .filter(|p| p.is_file());
    let mut filehash = String::new();
    if let (Some(message), Some(path)) = (&message, path) {
        match crate::media::sticker_filehash_of_path(&path) {
            Some(hash) => {
                filehash = hash;
                let width = message.kind.media().and_then(|m| m.width);
                let height = message.kind.media().and_then(|m| m.height);
                let timestamp = now();
                core.update_sticker_catalog(|catalog| {
                    catalog.set_favorite(
                        &filehash,
                        favorite,
                        timestamp,
                        Some(path.clone()),
                        width,
                        height,
                    )
                });
            }
            None => core.error(Some(chat.clone()), "Could not read the sticker file"),
        }
    } else if message.is_some() {
        core.error(
            Some(chat.clone()),
            "Download the sticker before saving it to favorites",
        );
    }
    async move {
        if filehash.is_empty() {
            return;
        }
        let Some(message) = message else {
            return;
        };
        let Some(client) = client else {
            offline(&core, &chat, "sync the sticker favorite");
            return;
        };
        let mut sticker = wa::sync_action_value::StickerAction::default();
        sticker.is_favorite = Some(favorite);
        if let Some(media) = message.kind.media() {
            if !media.mime_type.is_empty() {
                sticker.mimetype = Some(media.mime_type.clone());
            }
            sticker.width = media.width;
            sticker.height = media.height;
            sticker.file_length = media.size_bytes;
        }
        if let Some(raw) = raw_message(&core, &chat, &id)
            && let Some(m) = raw.get_base_message().sticker_message.as_option()
        {
            sticker.direct_path = m.direct_path.clone();
            sticker.media_key = m.media_key.clone();
            sticker.file_enc_sha256 = m.file_enc_sha256.clone();
            if sticker.mimetype.is_none() {
                sticker.mimetype = m.mimetype.clone();
            }
            if sticker.width.is_none() {
                sticker.width = m.width;
            }
            if sticker.height.is_none() {
                sticker.height = m.height;
            }
            if sticker.file_length.is_none() {
                sticker.file_length = m.file_length;
            }
        }
        let mut value = wa::SyncActionValue::default();
        value.sticker_action = MessageField::some(sticker);
        value.timestamp = Some(now().saturating_mul(1000));
        let result = client
            .send_app_state_action(
                &whatsapp_rust::schemas::FAVORITE_STICKER,
                &[filehash.as_str()],
                &value,
            )
            .await;
        if let Err(error) = result {
            core.error(
                Some(chat),
                format!("Could not sync the sticker favorite: {error}"),
            );
        }
    }
}

pub(crate) fn phone_digits(phone: &str) -> String {
    phone.chars().filter(char::is_ascii_digit).collect()
}

async fn contact_pn_jid(
    core: &Core,
    client: Option<&Client>,
    user: &UserId,
) -> Result<Jid, String> {
    let raw = jid_of(user.as_str())?;
    if raw.is_lid() {
        if let Some(client) = client
            && let Ok(Some(entry)) = client.get_lid_pn_entry(&raw).await
            && let Some(pn) = jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
        {
            core.learn(&raw, &pn);
        }
        let canonical = core.canonical(&raw, None);
        let resolved = jid::parse(&canonical).ok_or("Invalid contact address")?;
        if resolved.is_pn() {
            return Ok(resolved);
        }
        return Err("Can't save a contact without a phone number".to_owned());
    }
    if !raw.is_pn() {
        return Err("Invalid contact address".to_owned());
    }
    let normalized =
        jid::parse(&raw.to_non_ad_string()).ok_or("Invalid contact address")?;
    if normalized.is_pn() {
        Ok(normalized)
    } else {
        Err("Invalid contact address".to_owned())
    }
}

fn save_local_contact(core: &Core, contact: &ContactInfo, create_chat: bool) -> bool {
    let chat_id = ChatId::new(contact.id.0.clone());
    let summary = {
        let _guard = lock(&core.writes);
        if core.checked(core.store.upsert_contact(contact)).is_none() {
            return false;
        }
        match core.checked(core.store.get_chat(&chat_id)).flatten() {
            Some(mut chat) => {
                let title = contact.display_name();
                chat.title = title.clone();
                chat.initials = jid::initials(&title);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return false;
                }
                Some(chat)
            }
            None if create_chat => {
                let chat = core.blank_chat(&chat_id);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return false;
                }
                Some(chat)
            }
            None => None,
        }
    };
    core.emit(BackendEvent::ContactInfoLoaded(contact.clone()));
    if let Some(chat) = summary {
        core.emit_chat(chat);
    }
    true
}

pub async fn start_chat_by_phone(core: Arc<Core>, client: Option<Arc<Client>>, phone: String) {
    let digits = phone_digits(&phone);
    if !(7..=15).contains(&digits.len()) {
        core.error(None, "Enter the phone number with its country code");
        return;
    }
    let Some(client) = client else {
        core.error(None, format!("Could not start chat: {NOT_CONNECTED}"));
        return;
    };
    let jid = Jid::pn(digits);
    let found = match client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(&jid))
        .await
    {
        Ok(results) => results.into_iter().find(|result| result.is_registered),
        Err(error) => {
            core.error(None, format!("Could not check that phone number: {error}"));
            return;
        }
    };
    let Some(found) = found else {
        core.error(None, "This phone number isn't on WhatsApp");
        return;
    };
    if let Some(lid) = &found.lid {
        core.learn(&jid, lid);
    }
    if let Some(pn) = &found.pn_jid {
        core.learn(pn, &found.jid);
    }
    let chat_id = ChatId::new(core.canonical(&found.jid, Some(&jid)));
    let (contact, summary) = {
        let _guard = lock(&core.writes);
        lock(&core.deleted_chats).remove(&chat_id);
        let user_id = UserId::new(chat_id.0.clone());
        let stored = core.checked(core.store.get_contact(&user_id)).flatten();
        let mut contact = stored.clone().unwrap_or_else(|| ContactInfo {
            id: user_id,
            name: None,
            push_name: None,
            phone: jid::phone_of(chat_id.as_str()),
            about: None,
            avatar_path: None,
        });
        if contact.phone.is_none() {
            contact.phone = jid::phone_of(chat_id.as_str());
        }
        let contact_changed = stored.as_ref() != Some(&contact);
        if contact_changed && core.checked(core.store.upsert_contact(&contact)).is_none() {
            return;
        }
        let summary = match core.checked(core.store.get_chat(&chat_id)).flatten() {
            Some(chat) => Some(chat),
            None => {
                let chat = core.blank_chat(&chat_id);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return;
                }
                Some(chat)
            }
        };
        (contact_changed.then_some(contact), summary)
    };
    if let Some(contact) = contact {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
    if let Some(chat) = summary {
        core.emit_chat(chat);
    }
    core.emit(BackendEvent::ChatStarted(chat_id));
}

pub async fn save_contact(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    full_name: String,
    first_name: String,
) {
    let trimmed_full = full_name.trim().to_owned();
    let trimmed_first = first_name.trim().to_owned();
    let name = if trimmed_full.is_empty() {
        trimmed_first.clone()
    } else {
        trimmed_full.clone()
    };
    if name.is_empty() {
        core.error(None, "Enter a contact name");
        return;
    }
    let pn = match contact_pn_jid(&core, client.as_deref(), &user).await {
        Ok(pn) => pn,
        Err(error) => {
            core.error(None, error);
            return;
        }
    };
    let pn_id = UserId::new(pn.to_non_ad_string());
    let mut contact = core.contact(pn_id.as_str()).unwrap_or_else(|| ContactInfo {
        id: pn_id.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(pn_id.as_str()),
        about: None,
        avatar_path: None,
    });
    contact.name = Some(name);
    if contact.phone.is_none() {
        contact.phone = jid::phone_of(pn_id.as_str());
    }
    if !save_local_contact(&core, &contact, true) {
        return;
    }
    let chat = ChatId::new(pn_id.0);
    let Some(client) = client else {
        offline(&core, &chat, "sync the contact");
        return;
    };
    let full = (!trimmed_full.is_empty()).then_some(trimmed_full);
    let first = (!trimmed_first.is_empty()).then_some(trimmed_first);
    if let Err(error) = client
        .chat_actions()
        .save_contact(&pn, full, first, true)
        .await
    {
        core.error(Some(chat), format!("Could not save the contact: {error}"));
    }
}

pub async fn remove_contact(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let pn = match contact_pn_jid(&core, client.as_deref(), &user).await {
        Ok(pn) => pn,
        Err(error) => {
            core.error(None, error);
            return;
        }
    };
    let pn_id = UserId::new(pn.to_non_ad_string());
    let fallback = ContactInfo {
        id: pn_id.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(pn_id.as_str()),
        about: None,
        avatar_path: None,
    };
    match core.contact(pn_id.as_str()) {
        Some(mut contact) => {
            contact.name = None;
            if !save_local_contact(&core, &contact, false) {
                return;
            }
        }
        None => {
            let chat_id = ChatId::new(pn_id.0.clone());
            let summary = {
                let _guard = lock(&core.writes);
                core.checked(core.store.get_chat(&chat_id))
                    .flatten()
                    .and_then(|mut chat| {
                        let title = fallback.display_name();
                        chat.title = title.clone();
                        chat.initials = jid::initials(&title);
                        core.checked(core.store.upsert_chat(&chat))
                            .is_some()
                            .then_some(chat)
                    })
            };
            core.emit(BackendEvent::ContactInfoLoaded(fallback));
            if let Some(chat) = summary {
                core.emit_chat(chat);
            }
        }
    }
    let chat = ChatId::new(pn_id.0);
    let Some(client) = client else {
        offline(&core, &chat, "sync the contact removal");
        return;
    };
    if let Err(error) = client.chat_actions().remove_contact(&pn).await {
        core.error(
            Some(chat),
            format!("Could not remove the contact: {error}"),
        );
    }
}

fn trimmed_opt(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn message_creator_jid(core: &Core, message: &MessageItem) -> Result<Jid, String> {
    let wire = core.wire_sender(message);
    jid::parse(&wire)
        .or_else(|| jid::parse(message.sender_id.as_str()))
        .or_else(|| core.own().pn.as_deref().and_then(jid::parse))
        .or_else(|| core.own().lid.as_deref().and_then(jid::parse))
        .ok_or_else(|| "Invalid sender address".to_owned())
}

fn record_sent_creation(
    core: &Core,
    chat: &ChatId,
    id: MessageId,
    kind: MessageKind,
    raw: &wa::Message,
    secret: &[u8],
    creator: &Jid,
) {
    let ephemeral_expiration = core.get_chat(chat).map_or(0, |c| c.ephemeral_expiration);
    let item = MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(core.own().id()),
        sender_name: "You".to_owned(),
        outgoing: true,
        timestamp: now(),
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration,
        link_preview: None,
    };
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(raw);
    let Some((saved, _)) =
        core.insert_message_with_chat(item, Some(&encoded), false, |summary, saved| {
            if saved.timestamp >= summary.last_message_ts {
                set_last(summary, saved);
            }
            summary.unread_count = 0;
        })
    else {
        return;
    };
    let _ = core.checked(
        core.store
            .set_message_secret(&saved.chat_id, &saved.id, secret),
    );
    core.remember_wire_sender(&saved.chat_id, &saved.id, creator);
}

pub async fn create_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    question: String,
    options: Vec<String>,
    selectable_count: u32,
    correct_option: Option<usize>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "create the poll");
        return;
    };
    let question = question.trim().to_owned();
    let options: Vec<String> = options
        .into_iter()
        .map(|option| option.trim().to_owned())
        .filter(|option| !option.is_empty())
        .collect();
    if question.is_empty() {
        core.error(Some(chat), "Enter a question for the poll");
        return;
    }
    if options.len() < 2 {
        core.error(Some(chat), "Add at least two options");
        return;
    }
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let created = match correct_option {
        Some(index) => client
            .polls()
            .create_quiz(&chat_jid, &question, &options, index)
            .await
            .map_err(|error| error.to_string()),
        None => client
            .polls()
            .create(&chat_jid, &question, &options, selectable_count)
            .await
            .map_err(|error| error.to_string()),
    };
    let created = match created {
        Ok(created) => created,
        Err(error) => {
            core.error(Some(chat), format!("Could not create the poll: {error}"));
            return;
        }
    };
    let is_quiz = correct_option.is_some();
    let kind = MessageKind::Poll {
        question,
        options: options
            .iter()
            .map(|name| PollOption { name: name.clone() })
            .collect(),
        selectable_count: if is_quiz {
            1
        } else {
            selectable_count.max(1)
        },
        is_quiz,
        correct_option: correct_option.and_then(|index| options.get(index).cloned()),
        votes: Vec::new(),
    };
    let send_result = created.send_result();
    let id = MessageId::new(send_result.message_id.as_str());
    let chat = core.resolve_merged(&chat);
    record_sent_creation(
        &core,
        &chat,
        id,
        kind,
        send_result.message.as_ref(),
        created.secret().as_bytes(),
        created.creator(),
    );
}

pub async fn vote_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    selected_options: Vec<String>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &message_id) else {
        core.error(Some(chat), "That poll is no longer available");
        return;
    };
    let MessageKind::Poll { options, .. } = &message.kind else {
        core.error(Some(chat), "That message is not a poll");
        return;
    };
    let selected: Vec<String> = selected_options
        .into_iter()
        .filter(|name| options.iter().any(|option| &option.name == name))
        .collect();
    let Some(client) = client else {
        offline(&core, &chat, "vote in the poll");
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, &message_id))
        .flatten()
    else {
        core.error(Some(chat), "Could not vote: the poll key is missing");
        return;
    };
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let creator = match message_creator_jid(&core, &message) {
        Ok(creator) => creator,
        Err(error) => {
            core.error(Some(chat), format!("Could not vote: {error}"));
            return;
        }
    };
    if let Err(error) = client
        .polls()
        .vote_raw(
            chat_jid,
            message_id.as_str(),
            &creator,
            &secret,
            &selected,
        )
        .await
    {
        core.error(Some(chat), format!("Could not vote: {error}"));
        return;
    }
    let chat = core.resolve_merged(&chat);
    let mut kind = message.kind.clone();
    if kind.apply_poll_vote(PollVote {
        voter_id: UserId::new(core.own().id()),
        voter_name: Some("You".to_owned()),
        selected,
        timestamp: now(),
    }) && core
        .checked(core.store.update_message_kind(&chat, &message_id, &kind))
        == Some(true)
    {
        core.emit_message(&chat, &message_id);
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn create_event(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    name: String,
    description: Option<String>,
    start_time: i64,
    end_time: Option<i64>,
    location_name: Option<String>,
    join_link: Option<String>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "create the event");
        return;
    };
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(Some(chat), "Enter a name for the event");
        return;
    }
    let description = trimmed_opt(description);
    let location_name = trimmed_opt(location_name);
    let join_link = trimmed_opt(join_link);
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let location = location_name.as_ref().map(|name| {
        let mut location = wa::message::LocationMessage::default();
        location.name = Some(name.clone());
        location
    });
    let params = EventCreationParams::builder()
        .name(name.clone())
        .maybe_description(description.clone())
        .maybe_start_time(Some(start_time))
        .maybe_end_time(end_time)
        .maybe_join_link(join_link.clone())
        .maybe_location(location)
        .build();
    let created = match client.events().create(&chat_jid, params).await {
        Ok(created) => created,
        Err(error) => {
            core.error(Some(chat), format!("Could not create the event: {error}"));
            return;
        }
    };
    let kind = MessageKind::Event {
        name,
        description,
        start_time,
        end_time,
        location_name,
        location_address: None,
        join_link,
        canceled: false,
        extra_guests_allowed: false,
        responses: Vec::new(),
    };
    let send_result = created.send_result();
    let id = MessageId::new(send_result.message_id.as_str());
    let chat = core.resolve_merged(&chat);
    record_sent_creation(
        &core,
        &chat,
        id,
        kind,
        send_result.message.as_ref(),
        created.secret().as_bytes(),
        created.creator(),
    );
}

fn event_response_type(status: EventRsvpStatus) -> EventResponseType {
    match status {
        EventRsvpStatus::Going => EventResponseType::Going,
        EventRsvpStatus::NotGoing => EventResponseType::NotGoing,
        EventRsvpStatus::Maybe => EventResponseType::Maybe,
    }
}

pub async fn respond_event(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    status: EventRsvpStatus,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &message_id) else {
        core.error(Some(chat), "That event is no longer available");
        return;
    };
    if !matches!(message.kind, MessageKind::Event { .. }) {
        core.error(Some(chat), "That message is not an event");
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "respond to the event");
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, &message_id))
        .flatten()
    else {
        core.error(Some(chat), "Could not respond: the event key is missing");
        return;
    };
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let creator = match message_creator_jid(&core, &message) {
        Ok(creator) => creator,
        Err(error) => {
            core.error(Some(chat), format!("Could not respond: {error}"));
            return;
        }
    };
    if let Err(error) = client
        .events()
        .respond_raw(
            chat_jid,
            message_id.as_str(),
            &creator,
            &secret,
            event_response_type(status),
            None,
        )
        .await
    {
        core.error(Some(chat), format!("Could not respond: {error}"));
        return;
    }
    let chat = core.resolve_merged(&chat);
    let mut kind = message.kind.clone();
    if kind.apply_event_rsvp(EventRsvp {
        user_id: UserId::new(core.own().id()),
        user_name: Some("You".to_owned()),
        status,
        extra_guests: 0,
        timestamp: now(),
    }) && core
        .checked(core.store.update_message_kind(&chat, &message_id, &kind))
        == Some(true)
    {
        core.emit_message(&chat, &message_id);
    }
}

pub async fn join_group_invite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    group_jid: String,
    invite_code: String,
    expiration: Option<i64>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "join the group");
        return;
    };
    let invite_code = invite_code.trim();
    if invite_code.is_empty() {
        core.error(Some(chat), "This group invite has no code");
        return;
    }
    let admin = core
        .get_message(&chat, &message_id)
        .and_then(|message| message_creator_jid(&core, &message).ok());
    let result = match (jid_of(group_jid.trim()), admin) {
        (Ok(group), Some(admin)) => {
            client
                .groups()
                .join_with_invite_v4(group, invite_code, expiration.unwrap_or(0), admin)
                .await
        }
        _ => client.groups().join_with_invite_code(invite_code).await,
    };
    match result {
        Ok(JoinGroupResult::Joined(jid)) => {
            let group_chat = ChatId::new(jid.to_non_ad_string());
            group_info(core.clone(), Some(client.clone()), group_chat.clone()).await;
            if core.lacks_chat(&group_chat) {
                core.add_joined_group(&group_chat, None, now());
            }
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Ok(JoinGroupResult::PendingApproval(_)) => core.emit(BackendEvent::Toast {
            message: "Join request sent".to_owned(),
            is_error: false,
        }),
        Err(error) => core.error(Some(chat), format!("Could not join the group: {error}")),
    }
}

pub async fn clear_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    delete_starred: bool,
) {
    let chat = core.resolve_merged(&chat);
    super::ingest::remove_chat(&core, &chat, now(), true, delete_starred);
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "clear the chat on your other devices");
        return;
    };
    run_remote(&core, Some(client), &chat, "clear the chat", |client| {
        let chat = chat.clone();
        async move {
            let options = ClearChatOptions::default().with_starred_messages(
                if delete_starred {
                    StarredMessages::Delete
                } else {
                    StarredMessages::Keep
                },
            );
            client
                .chat_actions()
                .clear_chat_with_options(&jid_of(chat.as_str())?, options, None)
                .await
                .map_err(|e| e.to_string())
        }
    })
    .await;
}

struct Target {
    chat: Jid,
    id: whatsapp_rust::MessageId,
    sender: Option<Jid>,
    from_me: bool,
}

impl Target {
    fn of(core: &Core, message: &MessageItem) -> Result<Self, String> {
        let chat = jid_of(message.chat_id.as_str())?;
        let sender = if message.outgoing {
            None
        } else {
            jid::parse(&core.wire_sender(message))
        };
        Ok(Self {
            chat,
            id: whatsapp_rust::MessageId::new(message.id.as_str()).map_err(|e| e.to_string())?,
            sender,
            from_me: message.outgoing,
        })
    }

    fn as_ref(&self) -> Result<MessageRef<'_>, String> {
        MessageRef::new(
            &self.chat,
            self.id.clone(),
            self.sender.as_ref(),
            self.from_me,
        )
        .map_err(|e| e.to_string())
    }
}

const EDIT_WINDOW_SECS: i64 = 15 * 60;
const REVOKE_WINDOW_SECS: i64 = 48 * 60 * 60;
const SETTING_TIMEOUT: Duration = Duration::from_secs(30);

fn pin_duration(secs: u32) -> Option<PinDuration> {
    match secs {
        86_400 => Some(PinDuration::Hours24),
        604_800 => Some(PinDuration::Days7),
        2_592_000 => Some(PinDuration::Days30),
        _ => None,
    }
}

fn target_for_id(core: &Core, chat: &ChatId, id: &MessageId) -> Result<Target, String> {
    if let Some(message) = core.get_message(chat, id) {
        return Target::of(core, &message);
    }
    let address = jid_of(chat.as_str())?;
    let message_id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|e| e.to_string())?;
    if address.is_group() {
        return Err("The message is no longer available".to_owned());
    }
    Ok(Target {
        chat: address,
        id: message_id,
        sender: None,
        from_me: false,
    })
}

pub async fn pin_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    duration_secs: u32,
) {
    let chat = core.resolve_merged(&chat);
    let Some(duration) = pin_duration(duration_secs) else {
        return core.error(Some(chat), "Unsupported pin duration");
    };
    let target = match target_for_id(&core, &chat, &id) {
        Ok(target) => target,
        Err(error) => return core.error(Some(chat), error),
    };
    let until = now().saturating_add(i64::from(duration_secs));
    core.set_chat_pinned_message(&chat, Some(&id), Some(until));
    let Some(client) = client else {
        return offline(&core, &chat, "pin the message");
    };
    let sent = async {
        let reference = target.as_ref()?;
        client
            .pin_message(&reference, duration)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    .await;
    if let Err(error) = sent {
        core.error(Some(chat), format!("Could not pin the message: {error}"));
    }
}

pub async fn unpin_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let target = target_for_id(&core, &chat, &id);
    core.set_chat_pinned_message(&chat, None, None);
    let target = match target {
        Ok(target) => target,
        Err(error) => return core.error(Some(chat), error),
    };
    let Some(client) = client else {
        return offline(&core, &chat, "unpin the message");
    };
    let sent = async {
        let reference = target.as_ref()?;
        client
            .unpin_message(&reference)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    .await;
    if let Err(error) = sent {
        core.error(Some(chat), format!("Could not unpin the message: {error}"));
    }
}

pub async fn set_disappearing_timer(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    duration_secs: u32,
) {
    let chat = core.resolve_merged(&chat);
    let is_group = chat.as_str().ends_with("@g.us")
        || core
            .get_chat(&chat)
            .is_some_and(|summary| summary.kind == ChatKind::Group);
    core.set_chat_ephemeral(&chat, duration_secs);
    if is_group
        && let Some(mut group) = core.get_group(&chat)
    {
        group.ephemeral_expiration = duration_secs;
        if core.checked(core.store.upsert_group(&group)).is_some() {
            core.emit(BackendEvent::GroupInfoLoaded(group));
        }
    }
    let Some(client) = client else {
        return offline(&core, &chat, "change disappearing messages");
    };
    let result = async {
        let address = jid_of(chat.as_str())?;
        let call = async {
            if is_group {
                client
                    .groups()
                    .set_ephemeral(address, duration_secs)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                client
                    .set_chat_disappearing_timer(address, duration_secs)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        };
        tokio::time::timeout(SETTING_TIMEOUT, call)
            .await
            .map_err(|_| "timed out".to_owned())?
    }
    .await;
    if let Err(error) = result {
        core.error(
            Some(chat),
            format!("Could not change disappearing messages: {error}"),
        );
    }
}

pub async fn keep_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    keep: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    if core.checked(core.store.set_message_kept(&chat, &id, keep)) == Some(true) {
        core.emit_message(&chat, &id);
    }
    let Some(client) = client else {
        return offline(
            &core,
            &chat,
            if keep {
                "keep the message"
            } else {
                "unkeep the message"
            },
        );
    };
    let sent = async {
        let target = Target::of(&core, &message)?;
        let reference = target.as_ref()?;
        client
            .keep_message(&reference, keep)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    .await;
    if let Err(error) = sent {
        core.error(
            Some(chat),
            if keep {
                format!("Could not keep the message: {error}")
            } else {
                format!("Could not unkeep the message: {error}")
            },
        );
    }
}

pub async fn mark_view_once_opened(core: Arc<Core>, chat: ChatId, id: MessageId) {
    let chat = core.resolve_merged(&chat);
    if core.checked(core.store.mark_view_once_opened(&chat, &id)) == Some(true) {
        core.emit_message(&chat, &id);
    }
}

pub async fn sync_link_previews(client: Arc<Client>, disabled: bool) {
    if let Err(error) = client
        .app_state_settings()
        .set_link_previews_disabled(disabled)
        .await
    {
        tracing::warn!(%error, "could not sync the link preview setting");
    }
}

fn privacy_category(kind: PrivacySettingKind) -> whatsapp_rust::privacy_settings::PrivacyCategory {
    use whatsapp_rust::privacy_settings::PrivacyCategory;
    match kind {
        PrivacySettingKind::LastSeen => PrivacyCategory::Last,
        PrivacySettingKind::Online => PrivacyCategory::Online,
        PrivacySettingKind::ProfilePhoto => PrivacyCategory::Profile,
        PrivacySettingKind::About => PrivacyCategory::Status,
        PrivacySettingKind::GroupAdd => PrivacyCategory::GroupAdd,
        PrivacySettingKind::ReadReceipts => PrivacyCategory::ReadReceipts,
        PrivacySettingKind::CallAdd => PrivacyCategory::CallAdd,
        PrivacySettingKind::Messages => PrivacyCategory::Messages,
        PrivacySettingKind::DefenseMode => PrivacyCategory::DefenseMode,
    }
}

fn privacy_kind(category: &whatsapp_rust::privacy_settings::PrivacyCategory) -> Option<PrivacySettingKind> {
    use whatsapp_rust::privacy_settings::PrivacyCategory;
    match category {
        PrivacyCategory::Last => Some(PrivacySettingKind::LastSeen),
        PrivacyCategory::Online => Some(PrivacySettingKind::Online),
        PrivacyCategory::Profile => Some(PrivacySettingKind::ProfilePhoto),
        PrivacyCategory::Status => Some(PrivacySettingKind::About),
        PrivacyCategory::GroupAdd => Some(PrivacySettingKind::GroupAdd),
        PrivacyCategory::ReadReceipts => Some(PrivacySettingKind::ReadReceipts),
        PrivacyCategory::CallAdd => Some(PrivacySettingKind::CallAdd),
        PrivacyCategory::Messages => Some(PrivacySettingKind::Messages),
        PrivacyCategory::DefenseMode => Some(PrivacySettingKind::DefenseMode),
        _ => None,
    }
}

fn privacy_value(scope: &PrivacyScope) -> whatsapp_rust::privacy_settings::PrivacyValue {
    use whatsapp_rust::privacy_settings::PrivacyValue;
    match scope {
        PrivacyScope::Everyone => PrivacyValue::All,
        PrivacyScope::Contacts => PrivacyValue::Contacts,
        PrivacyScope::ContactsExcept => PrivacyValue::ContactBlacklist,
        PrivacyScope::Nobody => PrivacyValue::None,
        PrivacyScope::MatchLastSeen => PrivacyValue::MatchLastSeen,
        PrivacyScope::Known => PrivacyValue::Known,
        PrivacyScope::Off => PrivacyValue::Off,
        PrivacyScope::OnStandard => PrivacyValue::OnStandard,
        PrivacyScope::Unknown(value) => PrivacyValue::Other(value.clone()),
    }
}

fn privacy_scope(value: &whatsapp_rust::privacy_settings::PrivacyValue) -> PrivacyScope {
    use whatsapp_rust::privacy_settings::PrivacyValue;
    match value {
        PrivacyValue::All => PrivacyScope::Everyone,
        PrivacyValue::Contacts => PrivacyScope::Contacts,
        PrivacyValue::None => PrivacyScope::Nobody,
        PrivacyValue::ContactBlacklist => PrivacyScope::ContactsExcept,
        PrivacyValue::MatchLastSeen => PrivacyScope::MatchLastSeen,
        PrivacyValue::Known => PrivacyScope::Known,
        PrivacyValue::Off => PrivacyScope::Off,
        PrivacyValue::OnStandard => PrivacyScope::OnStandard,
        PrivacyValue::Other(value) => PrivacyScope::Unknown(value.clone()),
    }
}

pub fn privacy_scope_valid(kind: PrivacySettingKind, scope: &PrivacyScope) -> bool {
    privacy_category(kind).is_valid_value(&privacy_value(scope))
}

pub fn map_privacy_settings(
    response: whatsapp_rust::privacy_settings::PrivacySettingsResponse,
    base: &PrivacySettings,
) -> PrivacySettings {
    let mut mapped = base.clone();
    mapped.loaded = true;
    for setting in response.settings {
        if let Some(kind) = privacy_kind(&setting.category) {
            mapped.set_scope(kind, Some(privacy_scope(&setting.value)));
        }
    }
    mapped
}

pub async fn load_privacy_settings(core: Arc<Core>, client: Option<Arc<Client>>) {
    let base = core.privacy_settings();
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not load privacy settings: {NOT_CONNECTED}"),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(base));
        return;
    };
    match client.fetch_privacy_settings().await {
        Ok(response) => {
            let mapped = map_privacy_settings(response, &base);
            core.set_privacy_settings(mapped.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(mapped));
        }
        Err(error) => {
            core.error(None, format!("Could not load privacy settings: {error}"));
            core.emit(BackendEvent::PrivacySettingsLoaded(base));
        }
    }
}

pub async fn set_privacy_setting(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    kind: PrivacySettingKind,
    scope: PrivacyScope,
) {
    if !privacy_scope_valid(kind, &scope) {
        core.emit(BackendEvent::Toast {
            message: format!("{} can't use that privacy option", kind.label()),
            is_error: true,
        });
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    }
    let category = privacy_category(kind);
    let value = privacy_value(&scope);
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not update privacy settings: {NOT_CONNECTED}"),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    };
    match client.set_privacy_setting(category, value).await {
        Ok(_) => {
            let mut next = core.privacy_settings();
            next.set_scope(kind, Some(scope));
            next.loaded = true;
            core.set_privacy_settings(next.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(next));
            core.emit(BackendEvent::Toast {
                message: format!("{} updated", kind.label()),
                is_error: false,
            });
        }
        Err(error) => {
            core.error(None, format!("Could not update privacy settings: {error}"));
            core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        }
    }
}

pub async fn set_default_disappearing_timer(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    secs: u32,
) {
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not change default disappearing messages: {NOT_CONNECTED}"),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    };
    match client.set_default_disappearing_mode(secs).await {
        Ok(()) => {
            let mut next = core.privacy_settings();
            next.default_disappearing_secs = secs;
            core.set_privacy_settings(next.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(next));
            core.emit(BackendEvent::Toast {
                message: if secs == 0 {
                    "Default disappearing messages turned off".to_owned()
                } else {
                    "Default disappearing messages updated".to_owned()
                },
                is_error: false,
            });
        }
        Err(error) => {
            core.error(
                None,
                format!("Could not change default disappearing messages: {error}"),
            );
            core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        }
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

pub async fn set_keep_chats_archived(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    keep_archived: bool,
) {
    let mut settings = core.settings();
    if settings.keep_chats_archived != keep_archived {
        settings.keep_chats_archived = keep_archived;
        core.set_settings(settings);
    }
    let Some(client) = client else {
        return;
    };
    let mut value = wa::SyncActionValue::default();
    let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
    action.unarchive_chats = Some(!keep_archived);
    value.unarchive_chats_setting = MessageField::some(action);
    value.timestamp = Some(now_millis());
    if let Err(error) = client
        .send_app_state_action(
            &whatsapp_rust::schemas::UNARCHIVE_CHATS_SETTING,
            &[],
            &value,
        )
        .await
    {
        core.error(
            None,
            format!("Could not sync the archived chats setting: {error}"),
        );
    }
}

pub async fn react(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    emoji: String,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let Some(client) = client else {
        return offline(&core, &chat, "react");
    };
    let own_sender = UserId::new(core.own().id());
    let previous = message
        .reactions
        .iter()
        .find(|r| r.sender_id == own_sender)
        .cloned();
    let sent = async {
        let target = Target::of(&core, &message)?;
        client
            .send_reaction(&target.as_ref()?, &emoji)
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    let res = match sent {
        Ok(res) => res,
        Err(error) => return core.error(Some(chat), format!("Could not react: {error}")),
    };
    if let Some(code) = core.take_nack_or_register(
        res.message_id.to_string(),
        PendingAction::React {
            chat: chat.clone(),
            id: id.clone(),
            previous,
            own_sender: own_sender.clone(),
        },
    ) {
        return core.error(Some(chat), format!("Could not react (server code {code})"));
    }
    let reaction = Reaction {
        emoji,
        sender_id: own_sender,
        sender_name: Some("You".to_owned()),
    };
    if core.checked(core.store.set_reaction(&chat, &id, &reaction)) == Some(true) {
        core.emit_message(&chat, &id);
    }
}

fn placeholder_message_info(
    core: &Core,
    chat: &ChatId,
    message: &MessageItem,
) -> Result<MessageInfo, String> {
    let chat_jid = jid_of(chat.as_str())?;
    let is_group = chat_jid.is_group();
    let sender_jid = if message.outgoing {
        let own = core.own();
        own.pn
            .as_deref()
            .or(own.lid.as_deref())
            .and_then(jid::parse)
            .or_else(|| jid::parse(message.sender_id.as_str()))
            .unwrap_or_else(|| chat_jid.clone())
    } else {
        jid::parse(&core.wire_sender(message))
            .or_else(|| jid::parse(message.sender_id.as_str()))
            .unwrap_or_else(|| chat_jid.clone())
    };
    Ok(MessageInfo {
        source: MessageSource {
            chat: chat_jid,
            sender: sender_jid,
            is_from_me: message.outgoing,
            is_group,
            ..MessageSource::default()
        },
        id: message.id.as_str().to_owned().into(),
        push_name: message.sender_name.clone().into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(message.timestamp),
        ..MessageInfo::default()
    })
}

pub async fn retry_placeholder(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| m.kind == MessageKind::Unavailable)
    else {
        return;
    };
    let Some(client) = client else {
        return offline(&core, &chat, "request this message again");
    };
    if !client.is_socket_connected() {
        return offline(&core, &chat, "request this message again");
    }
    let info = match placeholder_message_info(&core, &chat, &message) {
        Ok(info) => Arc::new(info),
        Err(error) => {
            return core.error(
                Some(chat),
                format!("Could not request this message again: {error}"),
            );
        }
    };
    if let Err(error) = client.retry_pdo_placeholder_resend_request(&info).await {
        core.error(
            Some(chat),
            format!("Could not request this message again: {error}"),
        );
    }
}

pub async fn edit(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    text: String,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| m.outgoing && !m.deleted)
    else {
        return;
    };
    if message.timestamp > 0 && now().saturating_sub(message.timestamp) > EDIT_WINDOW_SECS {
        return core.error(Some(chat), "Messages can only be edited within 15 minutes");
    }
    let old_body = match &message.kind {
        MessageKind::Text(body) => body.clone(),
        MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
            caption.clone().unwrap_or_default()
        }
        _ => return core.error(Some(chat), "This message cannot be edited"),
    };
    let old_raw = core
        .checked(core.store.get_raw_message(&chat, &id))
        .flatten();
    let content = match &message.kind {
        MessageKind::Text(_) => Some(wa::Message::text(text.as_str())),
        MessageKind::Image { .. } | MessageKind::Video { .. } => {
            raw_message(&core, &chat, &id).and_then(|raw| raw.media_with_caption(&text))
        }
        _ => None,
    };
    let Some(content) = content else {
        return core.error(Some(chat), "This message cannot be edited");
    };
    let encoded_raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&content);
    let Some(client) = client else {
        return offline(&core, &chat, "edit the message");
    };
    let sent = async {
        let target = Target::of(&core, &message)?;
        client
            .edit_message(EditRequest::new(target.as_ref()?, content))
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    let res = match sent {
        Ok(res) => res,
        Err(error) => {
            return core.error(Some(chat), format!("Could not edit the message: {error}"));
        }
    };
    if let Some(code) = core.take_nack_or_register(
        res.message_id.to_string(),
        PendingAction::Edit {
            chat: chat.clone(),
            id: id.clone(),
            old_body,
            old_raw,
        },
    ) {
        return core.error(
            Some(chat),
            format!("Could not edit the message (server code {code})"),
        );
    }
    if core.checked(core.store.update_body(&chat, &id, &text)) == Some(true) {
        let _ = core.checked(core.store.set_raw_message(&chat, &id, &encoded_raw));
        core.emit_message_and_preview(&chat, &id);
    }
}

pub fn delete_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    for_everyone: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core.get_message(&chat, &id);
    let unsent = message.as_ref().is_some_and(|m| {
        m.outgoing
            && match m.receipt {
                ReceiptState::Failed => true,
                ReceiptState::Pending => !lock(&core.sending).contains_key(id.as_str()),
                _ => false,
            }
    });
    if message.is_some() && (unsent || !for_everyone) {
        super::ingest::remove_message(&core, &chat, &id);
    }
    async move {
        if let Some(message) = message.filter(|_| !unsent) {
            delete_remote(core, client, chat, id, message, for_everyone).await;
        }
    }
}

async fn delete_remote(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    message: MessageItem,
    for_everyone: bool,
) {
    let chat = core.resolve_merged(&chat);
    if for_everyone
        && message.outgoing
        && message.timestamp > 0
        && now().saturating_sub(message.timestamp) > REVOKE_WINDOW_SECS
    {
        return core.error(
            Some(chat),
            "Messages can only be deleted for everyone within 2 days",
        );
    }
    let Some(client) = client else {
        return offline(&core, &chat, "delete the message");
    };
    if for_everyone {
        let sent = async {
            let target = Target::of(&core, &message)?;
            let target = target.as_ref()?;
            client
                .revoke_message(&target)
                .await
                .map_err(|e| e.to_string())
        }
        .await;
        let chat = core.resolve_merged(&chat);
        let res = match sent {
            Ok(res) => res,
            Err(error) => {
                return core.error(Some(chat), format!("Could not delete the message: {error}"));
            }
        };
        if let Some(code) = core.take_nack_or_register(
            res.message_id.to_string(),
            PendingAction::Revoke {
                chat: chat.clone(),
                id: id.clone(),
                old_item: Box::new(message),
            },
        ) {
            return core.error(
                Some(chat),
                format!("Could not delete the message for everyone (server code {code})"),
            );
        }
        if core.checked(core.store.mark_deleted(&chat, &id)) == Some(true) {
            core.emit_message_and_preview(&chat, &id);
        }
    } else {
        run_remote(&core, Some(client), &chat, "delete the message", |client| {
            let core = core.clone();
            let message = message.clone();
            async move {
                let target = Target::of(&core, &message)?;
                let target = target.as_ref()?;
                client
                    .chat_actions()
                    .delete_message_for_me(&target, true, Some(message.timestamp))
                    .await
                    .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}

pub fn set_starred(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    starred: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core
        .get_message(&chat, &id)
        .filter(|_| core.checked(core.store.set_starred(&chat, &id, starred)) == Some(true));
    if message.is_some() {
        core.emit_message(&chat, &id);
    }
    async move {
        let Some(message) = message else {
            return;
        };
        run_remote(&core, client, &chat, "sync the star", |client| {
            let core = core.clone();
            async move {
                let target = Target::of(&core, &message)?;
                let target = target.as_ref()?;
                let actions = client.chat_actions();
                if starred {
                    actions.star_message(&target).await
                } else {
                    actions.unstar_message(&target).await
                }
                .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}

fn merge_pending_reads(core: &Core, chat: ChatId, batches: PendingReadBatches) {
    let mut map = lock(&core.pending_reads);
    let entry = map.entry(chat).or_default();
    for (sender, ids) in batches {
        match entry.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, existing)) => {
                for id in ids {
                    if !existing.contains(&id) {
                        existing.push(id);
                    }
                }
            }
            None => entry.push((sender, ids)),
        }
    }
}

fn mark_read_locally(core: &Core, chat: &ChatId) -> Option<PendingReadBatches> {
    let summary = core.get_chat(chat).filter(|c| c.unread_count > 0)?;
    let recent = core
        .checked(core.store.list_messages(chat, None, 200))
        .unwrap_or_default();
    let mut by_sender: PendingReadBatches = Vec::new();
    for message in recent
        .iter()
        .filter(|m| !m.outgoing && m.receipt != ReceiptState::Read)
    {
        core.checked(
            core.store
                .update_receipt(chat, &message.id, ReceiptState::Read),
        );
        let sender = (summary.kind == ChatKind::Group).then(|| core.wire_sender(message));
        match by_sender.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, ids)) => ids.push(message.id.0.clone()),
            None => by_sender.push((sender, vec![message.id.0.clone()])),
        }
    }
    let _ = core.checked(core.store.mark_incoming_read(chat));
    core.update_chat(chat, |c| {
        c.unread_count = 0;
        true
    });
    Some(by_sender)
}

pub fn mark_read(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let unread = mark_read_locally(&core, &chat);
    async move {
        let Some(by_sender) = unread else {
            return;
        };
        let chat = core.resolve_merged(&chat);
        let (Some(client), Ok(address)) = (client, jid_of(chat.as_str())) else {
            lock(&core.pending_unreads).remove(&chat);
            merge_pending_reads(&core, chat, by_sender);
            return;
        };
        let mut failed_batches: PendingReadBatches = Vec::new();
        for (sender, ids) in by_sender {
            let sender_jid = sender.as_deref().and_then(jid::parse);
            let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = client
                .mark_as_read(&address, sender_jid.as_ref(), &id_refs)
                .await
            {
                tracing::warn!(%error, "could not send read receipts");
                failed_batches.push((sender, ids));
            }
        }
        let sync_ok = match client
            .chat_actions()
            .mark_chat_as_read(&address, true, None)
            .await
        {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "could not sync the read state");
                false
            }
        };
        let chat = core.resolve_merged(&chat);
        if failed_batches.is_empty() && sync_ok {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).remove(&chat);
        } else {
            lock(&core.pending_unreads).remove(&chat);
            merge_pending_reads(&core, chat, failed_batches);
        }
    }
}

pub async fn mark_audio_played(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| {
            !m.outgoing
                && !m.deleted
                && matches!(m.kind, MessageKind::Audio { ptt: true, .. })
        })
    else {
        return;
    };
    let Some(client) = client else {
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let group = chat.as_str().ends_with("@g.us")
        || chat.as_str().ends_with("@broadcast")
        || core
            .get_chat(&chat)
            .is_some_and(|c| c.kind == ChatKind::Group);
    let sender = if group {
        let Some(sender) = jid::parse(&core.wire_sender(&message)) else {
            return;
        };
        Some(sender)
    } else {
        None
    };
    if let Err(error) = client
        .mark_as_played(&address, sender.as_ref(), &[id.as_str()])
        .await
    {
        tracing::debug!(%error, "could not send played receipt");
    }
}

pub fn mark_unread(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    core.update_chat(&chat, |c| {
        c.unread_count = c.unread_count.max(1);
        true
    });
    async move {
        let chat = core.resolve_merged(&chat);
        let Some(client) = client else {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).insert(chat.clone());
            return offline(&core, &chat, "mark the chat unread");
        };
        let ok = run_remote(
            &core,
            Some(client),
            &chat,
            "mark the chat unread",
            |client| {
                let chat = chat.clone();
                async move {
                    client
                        .chat_actions()
                        .mark_chat_as_read(&jid_of(chat.as_str())?, false, None)
                        .await
                        .map_err(|e| e.to_string())
                }
            },
        )
        .await;
        let chat = core.resolve_merged(&chat);
        if ok {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).remove(&chat);
        } else {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).insert(chat);
        }
    }
}

pub async fn flush_pending_reads(core: Arc<Core>, client: Arc<Client>) {
    let reads: Vec<(ChatId, PendingReadBatches)> = lock(&core.pending_reads).drain().collect();
    for (raw_chat, batches) in reads {
        let chat = core.resolve_merged(&raw_chat);
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        let mut remaining: PendingReadBatches = Vec::new();
        for (sender, ids) in batches {
            let sender_jid = sender.as_deref().and_then(jid::parse);
            let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = client
                .mark_as_read(&address, sender_jid.as_ref(), &id_refs)
                .await
            {
                tracing::warn!(%error, "could not flush read receipts");
                remaining.push((sender, ids));
            }
        }
        let sync_ok = client
            .chat_actions()
            .mark_chat_as_read(&address, true, None)
            .await
            .is_ok();
        if !remaining.is_empty() || !sync_ok {
            let chat = core.resolve_merged(&chat);
            merge_pending_reads(&core, chat, remaining);
        }
    }
    let unreads: Vec<ChatId> = lock(&core.pending_unreads).drain().collect();
    for raw_chat in unreads {
        let chat = core.resolve_merged(&raw_chat);
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        if client
            .chat_actions()
            .mark_chat_as_read(&address, false, None)
            .await
            .is_err()
        {
            let chat = core.resolve_merged(&chat);
            lock(&core.pending_unreads).insert(chat);
        }
    }
}

pub fn set_flags(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    flags: ChatFlags,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    core.set_flags(&chat, flags);
    sync_flags(core, client, chat, flags)
}

async fn sync_flags(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId, flags: ChatFlags) {
    run_remote(&core, client, &chat, "sync the chat setting", |client| {
        let chat = chat.clone();
        async move {
            let address = jid_of(chat.as_str())?;
            let actions = client.chat_actions();
            if let Some(pinned) = flags.pinned {
                if pinned {
                    actions.pin_chat(&address).await
                } else {
                    actions.unpin_chat(&address).await
                }
                .map_err(|e| e.to_string())?;
            }
            if let Some(until) = flags.muted_until {
                match until {
                    Some(MUTED_FOREVER) => actions.mute_chat(&address).await,
                    Some(until) if until > now() => {
                        actions
                            .mute_chat_until(&address, until.saturating_mul(1000))
                            .await
                    }
                    _ => actions.unmute_chat(&address).await,
                }
                .map_err(|e| e.to_string())?;
            }
            if let Some(archived) = flags.archived {
                if archived {
                    actions.archive_chat(&address, None).await
                } else {
                    actions.unarchive_chat(&address, None).await
                }
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    })
    .await;
}

fn favorite_chat_ids(core: &Core) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
        let Some(chats) = core.checked(core.store.list_chats(filter)) else {
            continue;
        };
        for chat in chats {
            if chat.favorite && seen.insert(chat.id.clone()) {
                ids.push(chat.id.0);
            }
        }
    }
    ids
}

pub fn set_favorite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    favorite: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    core.set_chat_favorite(&chat, favorite);
    async move {
        let Some(client) = client else {
            return;
        };
        let ids = favorite_chat_ids(&core);
        let mut value = wa::SyncActionValue::default();
        let mut action = wa::sync_action_value::FavoritesAction::default();
        action.favorites = ids
            .into_iter()
            .map(|id| {
                let mut favorite = wa::sync_action_value::favorites_action::Favorite::default();
                favorite.id = Some(id);
                favorite
            })
            .collect();
        value.favorites_action = MessageField::some(action);
        value.timestamp = Some(now().saturating_mul(1000));
        if let Err(error) = client
            .send_app_state_action(&whatsapp_rust::schemas::FAVORITES, &[], &value)
            .await
        {
            core.error(
                Some(chat),
                format!("Could not sync favorites: {error}"),
            );
        }
    }
}

pub fn set_chat_locked(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    locked: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    core.set_chat_locked(&chat, locked);
    async move {
        let Some(client) = client else {
            return;
        };
        let result = run_remote(
            &core,
            Some(client),
            &chat,
            "sync the chat lock",
            |client| {
                let chat = chat.clone();
                async move {
                    let address = jid_of(chat.as_str())?;
                    let actions = client.chat_actions();
                    if locked {
                        actions.lock_chat(&address).await
                    } else {
                        actions.unlock_chat(&address).await
                    }
                    .map_err(|error| error.to_string())
                }
            },
        )
        .await;
        let _ = result;
    }
}

pub async fn load_labels(core: Arc<Core>, client: Option<Arc<Client>>) {
    core.emit_labels();
    let Some(client) = client else {
        return;
    };
    let view = match client.labels().view().await {
        Ok(view) => view,
        Err(error) => {
            tracing::debug!(%error, "could not read synced labels");
            return;
        }
    };
    if !view.is_synced() {
        return;
    }
    let labels: Vec<ChatLabel> = view
        .labels
        .iter()
        .filter(|label| label.is_custom())
        .enumerate()
        .map(|(index, label)| ChatLabel {
            id: label.id.clone(),
            name: label.name.clone(),
            color: label.color.unwrap_or(0),
            order_index: label.order_index.unwrap_or(index as i32),
        })
        .collect();
    let label_ids: HashSet<&str> = labels.iter().map(|label| label.id.as_str()).collect();
    let mut memberships: Vec<(ChatId, String)> = Vec::new();
    for membership in &view.memberships {
        if !label_ids.contains(membership.label_id.as_str()) {
            continue;
        }
        let chat = ChatId::new(core.canonical(&membership.chat_jid, None));
        let pair = (chat, membership.label_id.clone());
        if !memberships.contains(&pair) {
            memberships.push(pair);
        }
    }
    if core
        .checked(core.store.replace_labels_snapshot(&labels, &memberships))
        .is_some()
    {
        core.emit(BackendEvent::LabelsLoaded(labels));
        core.refresh_all_chats();
    }
}

static LABEL_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn new_label_id(existing: &[ChatLabel]) -> String {
    let base = now().saturating_mul(1000) as u64;
    loop {
        let candidate = base.saturating_add(LABEL_ID_COUNTER.fetch_add(1, Ordering::Relaxed));
        let id = candidate.to_string();
        if !existing.iter().any(|label| label.id == id) {
            return id;
        }
    }
}

pub async fn save_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: Option<String>,
    name: String,
    color: i32,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a label name");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not save the label: {NOT_CONNECTED}"),
        );
        return;
    };
    let labels = core.labels();
    let (id, existing) = match id {
        Some(id) => {
            let existing = labels.iter().find(|label| label.id == id).cloned();
            (id, existing)
        }
        None => (new_label_id(&labels), None),
    };
    let created = existing.is_none();
    let order_index = existing.map(|label| label.order_index).unwrap_or_else(|| {
        labels
            .iter()
            .map(|label| label.order_index)
            .max()
            .unwrap_or(-1)
            .saturating_add(1)
    });
    match client.labels().create_label(&id, &name, color).await {
        Ok(()) => {
            let label = ChatLabel {
                id,
                name,
                color,
                order_index,
            };
            if core.checked(core.store.upsert_label(&label)).is_some() {
                core.emit_labels();
                core.emit(BackendEvent::Toast {
                    message: if created {
                        "Label created".to_owned()
                    } else {
                        "Label updated".to_owned()
                    },
                    is_error: false,
                });
            }
        }
        Err(error) => core.error(None, format!("Could not save the label: {error}")),
    }
}

pub async fn delete_label(core: Arc<Core>, client: Option<Arc<Client>>, id: String) {
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not delete the label: {NOT_CONNECTED}"),
        );
        return;
    };
    match client.labels().delete_label(&id).await {
        Ok(()) => {
            if core.checked(core.store.delete_label(&id)).is_some() {
                core.emit_labels();
                core.refresh_all_chats();
                core.emit(BackendEvent::Toast {
                    message: "Label deleted".to_owned(),
                    is_error: false,
                });
            }
        }
        Err(error) => core.error(None, format!("Could not delete the label: {error}")),
    }
}

pub async fn set_chat_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    label_id: String,
    labeled: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(
            Some(chat),
            format!("Could not update the label: {NOT_CONNECTED}"),
        );
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Could not update the label: Invalid chat address");
        return;
    };
    let result = if labeled {
        client.labels().add_chat_label(&label_id, &address).await
    } else {
        client
            .labels()
            .remove_chat_label(&label_id, &address)
            .await
    };
    match result {
        Ok(()) => {
            if core
                .checked(core.store.set_chat_label(&chat, &label_id, labeled))
                .is_some()
            {
                core.refresh_chat(&chat);
            }
        }
        Err(error) => core.error(Some(chat), format!("Could not update the label: {error}")),
    }
}

pub fn delete_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let deleted = core.delete_chat(&chat);
    if deleted {
        core.emit(BackendEvent::ChatRemoved(chat.clone()));
    }
    async move {
        if !deleted {
            return;
        }
        let Some(client) = client else {
            return offline(&core, &chat, "delete the chat on your other devices");
        };
        run_remote(&core, Some(client), &chat, "delete the chat", |client| {
            let chat = chat.clone();
            async move {
                client
                    .chat_actions()
                    .delete_chat(&jid_of(chat.as_str())?, true, None)
                    .await
                    .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}

pub async fn set_typing(client: Arc<Client>, chat: ChatId, state: PresenceState) {
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let chatstate = client.chatstate();
    let result = match state {
        PresenceState::Composing => chatstate.send_composing(&address).await,
        PresenceState::Recording => chatstate.send_recording(&address).await,
        _ => chatstate.send_paused(&address).await,
    };
    if let Err(error) = result {
        tracing::debug!(%error, "chat state not sent");
    }
}

pub async fn set_online(client: Arc<Client>, online: bool) {
    let presence = client.presence();
    let result = if online {
        presence.set_available().await
    } else {
        presence.set_unavailable().await
    };
    if let Err(error) = result {
        tracing::debug!(%error, "presence not sent");
    }
}

pub async fn subscribe_presence(client: Arc<Client>, chat: ChatId) {
    if jid::kind_of(chat.as_str()) != ChatKind::Direct {
        return;
    }
    if let Ok(address) = jid_of(chat.as_str())
        && let Err(error) = client.presence().subscribe(address).await
    {
        tracing::debug!(%error, "presence subscription failed");
    }
}

fn downloadable(message: &wa::Message) -> Option<&dyn Downloadable> {
    let base = message.get_base_message();
    if let Some(m) = base.image_message.as_option() {
        Some(m)
    } else if let Some(m) = base
        .video_message
        .as_option()
        .or_else(|| base.ptv_message.as_option())
    {
        Some(m)
    } else if let Some(m) = base.audio_message.as_option() {
        Some(m)
    } else if let Some(m) = base.document_message.as_option() {
        Some(m)
    } else if let Some(m) = base.sticker_message.as_option() {
        Some(m)
    } else {
        None
    }
}

fn sticker_sound(message: &wa::Message) -> Option<&dyn Downloadable> {
    let sticker = message.get_base_message().sticker_message.as_option()?;
    match sticker.audio.as_ref()? {
        wa::message::sticker_message::Audio::AudioMessage(audio) => Some(audio.as_ref()),
        _ => None,
    }
}

fn extension_for(kind: &MessageKind) -> String {
    if let MessageKind::Document { file_name, .. } = kind
        && let Some((_, extension)) = file_name.rsplit_once('.')
    {
        return extension.to_owned();
    }
    let mime = kind.media().map_or("", |m| m.mime_type.as_str());
    let subtype = mime
        .split(';')
        .next()
        .and_then(|m| m.split('/').nth(1))
        .unwrap_or("");
    match subtype {
        "jpeg" => "jpg",
        "mpeg" => "mp3",
        "quicktime" => "mov",
        "plain" => "txt",
        "octet-stream" => "bin",
        other => other,
    }
    .to_owned()
}

fn media_status(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    status: MediaStatus,
    path: Option<&std::path::Path>,
) {
    if core.checked(core.store.update_media(chat, id, &status, path, None)) != Some(true) {
        return;
    }
    if let Some(media) = core
        .get_message(chat, id)
        .and_then(|m| m.kind.media().cloned())
    {
        core.emit(BackendEvent::MediaUpdated {
            chat: chat.clone(),
            message_id: id.clone(),
            media,
        });
    }
}

const AUTO_DOWNLOAD_MAX_BYTES: u64 = 32 * 1024 * 1024;
const DOWNLOAD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

struct ProgressWriter {
    inner: std::fs::File,
    core: Arc<Core>,
    chat: ChatId,
    id: MessageId,
    media: MediaMeta,
    total: u64,
    written: u64,
    last_emitted_at: Instant,
    last_emitted_pct: f32,
}

impl ProgressWriter {
    fn new(
        core: &Arc<Core>,
        chat: &ChatId,
        id: &MessageId,
        media: &MediaMeta,
        path: &std::path::Path,
    ) -> Result<Self, String> {
        let inner =
            std::fs::File::create(path.with_extension("part")).map_err(|e| e.to_string())?;
        let mut downloading = media.clone();
        downloading.status = MediaStatus::Downloading(0.0);
        Ok(Self {
            inner,
            core: core.clone(),
            chat: chat.clone(),
            id: id.clone(),
            total: media.size_bytes.unwrap_or(0),
            media: downloading,
            written: 0,
            last_emitted_at: Instant::now(),
            last_emitted_pct: 0.0,
        })
    }

    fn into_inner(self) -> std::fs::File {
        self.inner
    }
}

impl Write for ProgressWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        if self.total > 0 {
            let pct = (self.written as f32 / self.total as f32).clamp(0.0, 0.99);
            if pct - self.last_emitted_pct >= 0.02
                && self.last_emitted_at.elapsed() >= Duration::from_millis(60)
            {
                self.last_emitted_pct = pct;
                self.last_emitted_at = Instant::now();
                self.media.status = MediaStatus::Downloading(pct);
                self.core.emit(BackendEvent::MediaUpdated {
                    chat: self.chat.clone(),
                    message_id: self.id.clone(),
                    media: self.media.clone(),
                });
            }
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for ProgressWriter {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let position = self.inner.seek(pos)?;
        self.written = position;
        Ok(position)
    }
}

impl DownloadWriter for ProgressWriter {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.inner.set_len(len)?;
        self.written = self.written.min(len);
        Ok(())
    }
}

pub fn mark_downloading(core: &Core, chat: &ChatId, id: &MessageId, auto: bool) {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, id) else {
        return;
    };
    let Some(media) = message.kind.media() else {
        return;
    };
    if message.kind.files_present() {
        return;
    }
    if auto
        && media
            .size_bytes
            .is_some_and(|size| size > AUTO_DOWNLOAD_MAX_BYTES)
    {
        return;
    }
    if media.status == MediaStatus::Downloading(0.0) {
        return;
    }
    media_status(core, &chat, id, MediaStatus::Downloading(0.0), None);
}

fn patch_media_direct_path(message: &mut wa::Message, direct_path: &str) -> bool {
    if let Some(image) = message.image_message.as_option_mut() {
        image.direct_path = Some(direct_path.to_owned());
        image.url = None;
        image.static_url = None;
        return true;
    }
    if let Some(video) = message.video_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        return true;
    }
    if let Some(video) = message.ptv_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        return true;
    }
    if let Some(audio) = message.audio_message.as_option_mut() {
        audio.direct_path = Some(direct_path.to_owned());
        audio.url = None;
        return true;
    }
    if let Some(document) = message.document_message.as_option_mut() {
        document.direct_path = Some(direct_path.to_owned());
        document.url = None;
        return true;
    }
    if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.direct_path = Some(direct_path.to_owned());
        sticker.url = None;
        return true;
    }
    false
}

fn reupload_download_params(
    source: &dyn Downloadable,
    direct_path: String,
    media_key: &[u8; 32],
) -> Result<DownloadParams, String> {
    let file_sha256 = source.file_sha256().ok_or("The file hash is missing")?;
    let file_length = source.file_length().unwrap_or(0);
    DownloadParams::reupload(
        direct_path,
        media_key,
        file_sha256,
        file_length,
        source.app_info(),
    )
    .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn recover_media_once(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    message: &MessageItem,
    raw: &mut wa::Message,
    path: &std::path::Path,
    media: &MediaMeta,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let media_key = {
        let source = downloadable(raw).ok_or("The file is no longer available")?;
        let key = source.media_key().ok_or("The media key is missing")?;
        let key: [u8; 32] = key.try_into().map_err(|_| "The media key is invalid")?;
        key
    };
    let target = Target::of(core, message)?;
    let target = target.as_ref()?;
    let request = MediaReuploadRequest {
        target,
        media_key: &media_key,
    };
    let result = client
        .media_reupload()
        .request(&request)
        .await
        .map_err(|error| format!("Media reupload failed: {error}"))?;
    let direct_path = match result {
        MediaRetryResult::Success { direct_path, .. } => direct_path,
        MediaRetryResult::NotFound => return Err("Media is no longer available".to_owned()),
        MediaRetryResult::DecryptionError => {
            return Err("The re-uploaded media could not be decrypted".to_owned());
        }
        MediaRetryResult::GeneralError => {
            return Err("The phone could not re-upload the media".to_owned());
        }
    };
    if direct_path.is_empty() {
        return Err("The phone returned no media path".to_owned());
    }
    let params = {
        let source = downloadable(raw).ok_or("The file is no longer available")?;
        reupload_download_params(source, direct_path.clone(), &media_key)?
    };
    if !patch_media_direct_path(raw, &direct_path) {
        return Err("The message has no downloadable media".to_owned());
    }
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*raw);
    let _ = core.checked(core.store.set_raw_message(chat, &message.id, &encoded));
    let writer = ProgressWriter::new(core, chat, &message.id, media, path)?;
    fetch_to(client, &params, writer, path, cap, timeout).await
}

pub async fn download(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    auto: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let Some(media) = message.kind.media() else {
        return;
    };
    if message.kind.files_present() {
        return media_status(&core, &chat, &id, MediaStatus::Ready, None);
    }
    let cap = if auto {
        AUTO_DOWNLOAD_MAX_BYTES
    } else {
        DOWNLOAD_MAX_BYTES
    };
    if auto && media.size_bytes.is_some_and(|size| size > cap) {
        return;
    }
    media_status(&core, &chat, &id, MediaStatus::Downloading(0.0), None);
    let path = media
        .local_path
        .clone()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| core.media_path(&chat, &id, &extension_for(&message.kind)));
    let sound_path = match &message.kind {
        MessageKind::Sticker {
            sound: Some(sound), ..
        } => Some(sound.path_beside(&path)),
        _ => None,
    };
    let timeout = if auto {
        Duration::from_secs(90)
    } else {
        Duration::from_secs(600)
    };
    let result = async {
        let client = client.ok_or(NOT_CONNECTED)?;
        let mut raw = raw_message(&core, &chat, &id)
            .ok_or("The file is no longer available")?
            .into_base_message();
        tokio::fs::create_dir_all(&core.media_dir)
            .await
            .map_err(|e| e.to_string())?;
        if !path.is_file() {
            let source = downloadable(&raw).ok_or("The file is no longer available")?;
            let writer = ProgressWriter::new(&core, &chat, &id, media, &path)?;
            if let Err(error) = fetch_to(&client, source, writer, &path, cap, timeout).await {
                match recover_media_once(
                    &core, &client, &chat, &message, &mut raw, &path, media, cap, timeout,
                )
                .await
                {
                    Ok(()) => {}
                    Err(recovery) => {
                        tracing::debug!(%recovery, "media reupload recovery failed");
                        return Err(error);
                    }
                }
            }
        }
        if let Some(sound_path) = sound_path.as_ref().filter(|p| !p.is_file()) {
            let source = sticker_sound(&raw).ok_or("The sound is no longer available")?;
            let mut silent = media.clone();
            silent.size_bytes = None;
            let writer = ProgressWriter::new(&core, &chat, &id, &silent, sound_path)?;
            fetch_to(&client, source, writer, sound_path, cap, timeout).await?;
        }
        Ok::<(), String>(())
    };
    let outcome = result.await;
    let chat = core.resolve_merged(&chat);
    match outcome {
        Ok(()) => {
            media_status(&core, &chat, &id, MediaStatus::Ready, Some(&path));
            if matches!(message.kind, MessageKind::Sticker { .. })
                && let Ok(bytes) = tokio::fs::read(&path).await
            {
                let hash = crate::media::sticker_filehash(&bytes);
                let width = media.width;
                let height = media.height;
                core.update_sticker_catalog(|catalog| {
                    catalog.attach_path(&hash, &path, width, height)
                });
            }
        }
        Err(error) => media_status(&core, &chat, &id, MediaStatus::Failed(error), None),
    }
}

async fn fetch_to(
    client: &Client,
    source: &dyn Downloadable,
    writer: ProgressWriter,
    path: &std::path::Path,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let partial = path.with_extension("part");
    let download = tokio::time::timeout(
        timeout,
        client.download_to_writer(source, writer, DownloadLimits::new(cap + 64 * 1024, cap)),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.into_inner(),
        Ok(Err(error)) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error.to_string());
        }
        Err(_) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err("Download timed out".to_owned());
        }
    };
    if let Err(error) = file.sync_all() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error.to_string());
    }
    drop(file);
    if let Err(error) = tokio::fs::rename(&partial, path).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error.to_string());
    }
    Ok(())
}

fn group_info_from_metadata(
    core: &Core,
    chat: &ChatId,
    meta: &whatsapp_rust::GroupMetadata,
) -> GroupInfo {
    let own = core.own();
    let participants = meta
        .participants
        .iter()
        .map(|p| {
            if let Some(pn) = &p.phone_number {
                core.learn(&p.jid, pn);
            }
            if let Some(lid) = &p.lid {
                core.learn(&p.jid, lid);
            }
            let id = core.canonical(&p.jid, p.phone_number.as_ref());
            GroupParticipant {
                name: Some(if own.is(&id) {
                    "You".to_owned()
                } else {
                    core.name_of(&id)
                }),
                id: UserId::new(id),
                is_admin: p.is_admin(),
                is_super_admin: p.is_super_admin(),
                wire: Some(p.jid.to_non_ad_string()),
            }
        })
        .collect();
    GroupInfo {
        id: chat.clone(),
        subject: meta.subject.clone().unwrap_or_default(),
        description: meta.description.clone(),
        owner: meta
            .creator
            .as_ref()
            .map(|c| UserId::new(core.canonical(c, meta.creator_pn.as_ref()))),
        created_at: meta.creation_time.map(|t| t as i64),
        participants,
        admins_only: meta.is_announcement,
        ephemeral_expiration: meta
            .ephemeral
            .as_ref()
            .and_then(|ephemeral| ephemeral.expiration)
            .unwrap_or(0),
        locked: meta.is_locked,
        membership_approval: meta.membership_approval,
        member_add_mode_all: matches!(meta.member_add_mode, Some(MemberAddMode::AllMemberAdd)),
        invite_link: core.get_group(chat).and_then(|group| group.invite_link),
        is_community: meta.is_parent_group,
        is_announcement_group: meta.is_default_sub_group,
        linked_parent_id: meta
            .parent_group_jid
            .as_ref()
            .map(|parent| ChatId::new(core.canonical(parent, None))),
    }
}

fn update_group_cache(core: &Core, chat: &ChatId, change: impl FnOnce(&mut GroupInfo)) -> bool {
    let Some(mut group) = core.get_group(chat) else {
        return false;
    };
    change(&mut group);
    if core.checked(core.store.upsert_group(&group)).is_some() {
        core.emit(BackendEvent::GroupInfoLoaded(group));
        true
    } else {
        false
    }
}

fn participant_jids(users: &[UserId]) -> Result<Vec<Jid>, String> {
    let mut jids = Vec::with_capacity(users.len());
    for user in users {
        let parsed = jid::parse(user.as_str())
            .ok_or_else(|| format!("Invalid participant address: {}", user.as_str()))?;
        jids.push(parsed);
    }
    Ok(jids)
}

fn participant_errors(responses: &[whatsapp_rust::ParticipantChangeResponse]) -> Vec<String> {
    responses
        .iter()
        .filter_map(|response| {
            response
                .error
                .as_ref()
                .map(|error| format!("{} ({error})", response.jid))
        })
        .collect()
}

fn valid_invite_code(code: &str) -> Option<String> {
    let code = code.trim();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| code.to_owned())
}

fn invite_code_from_query(input: &str) -> Option<String> {
    let query = input.split('?').nth(1)?;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("code=") {
            let value = value.split('#').next().unwrap_or(value);
            if let Some(code) = valid_invite_code(value.trim_end_matches('/')) {
                return Some(code);
            }
        }
    }
    None
}

pub fn parse_group_invite_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(code) = invite_code_from_query(trimmed) {
        return Some(code);
    }
    let lower = trimmed.to_ascii_lowercase();
    const HOST_PREFIXES: [&str; 6] = [
        "https://chat.whatsapp.com/",
        "http://chat.whatsapp.com/",
        "https://www.chat.whatsapp.com/",
        "http://www.chat.whatsapp.com/",
        "chat.whatsapp.com/",
        "www.chat.whatsapp.com/",
    ];
    let path = HOST_PREFIXES
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &trimmed[prefix.len()..]));
    if let Some(path) = path {
        let path = if path
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("invite/"))
        {
            &path[7..]
        } else {
            path
        };
        let code = path
            .split(['?', '#'])
            .next()
            .unwrap_or(path)
            .trim_end_matches('/');
        return valid_invite_code(code);
    }
    if trimmed.contains("://") || trimmed.contains('?') || trimmed.contains('#') {
        return None;
    }
    if trimmed.contains('/') {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.contains('/') {
            return None;
        }
        return valid_invite_code(stripped);
    }
    valid_invite_code(trimmed)
}

pub async fn group_info(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    if let Some(cached) = core.get_group(&chat) {
        core.emit(BackendEvent::GroupInfoLoaded(cached));
    }
    let Some(client) = client else {
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let meta =
        match tokio::time::timeout(GROUP_INFO_TIMEOUT, client.groups().fetch_metadata(&address))
            .await
        {
            Ok(Ok(meta)) => meta,
            Ok(Err(error)) => {
                return core.error(Some(chat), format!("Could not load group info: {error}"));
            }
            Err(_) => {
                tracing::warn!(chat = %chat, "loading group info timed out");
                return core.error(Some(chat), "Loading group info timed out".to_owned());
            }
        };
    let group = group_info_from_metadata(&core, &chat, &meta);
    core.checked(core.store.upsert_group(&group));
    core.rename_chat(&chat, &group.subject);
    core.set_chat_ephemeral(&chat, group.ephemeral_expiration);
    core.emit(BackendEvent::GroupInfoLoaded(group));
    core.evaluate_group_reads(&chat);
}

pub async fn create_group(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    subject: String,
    participants: Vec<UserId>,
    avatar_path: Option<PathBuf>,
) {
    let subject = subject.trim().to_owned();
    if subject.is_empty() {
        core.error(None, "Enter a group name");
        return;
    }
    let subject = match GroupSubject::new(subject) {
        Ok(subject) => subject.into_string(),
        Err(error) => {
            core.error(None, format!("Could not create the group: {error}"));
            return;
        }
    };
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not create the group: {NOT_CONNECTED}"),
        );
        return;
    };
    let mut options = GroupCreateOptions::new(subject);
    let mut invalid = None;
    for user in &participants {
        let Ok(parsed) = jid_of(user.as_str()) else {
            invalid = Some(user.as_str().to_owned());
            break;
        };
        let mut participant = GroupParticipantOptions::new(parsed.clone());
        if parsed.is_lid()
            && let Some(phone) = core
                .swap_user(user.as_str())
                .and_then(|value| jid::parse(&value))
        {
            participant = participant.with_phone_number(phone);
        }
        options.participants.push(participant);
    }
    if let Some(address) = invalid {
        core.error(None, format!("Invalid participant address: {address}"));
        return;
    }
    let result = match client.groups().create_group(options).await {
        Ok(result) => result,
        Err(error) => {
            core.error(None, format!("Could not create the group: {error}"));
            return;
        }
    };
    let meta = result.metadata;
    let group_jid = meta.id.clone();
    let chat = ChatId::new(group_jid.to_non_ad_string());
    let group = group_info_from_metadata(&core, &chat, &meta);
    core.checked(core.store.upsert_group(&group));
    if core.lacks_chat(&chat) {
        core.add_joined_group(&chat, Some(group.subject.clone()), now());
    } else {
        core.rename_chat(&chat, &group.subject);
    }
    core.emit(BackendEvent::ChatStarted(chat.clone()));
    core.emit(BackendEvent::GroupInfoLoaded(group));
    if let Some(path) = avatar_path {
        match encode_group_avatar(&path) {
            Some(bytes) => match client.groups().set_profile_picture(group_jid, bytes).await {
                Ok(_) => {
                    fetch_avatar(core.clone(), client.clone(), chat, false).await;
                }
                Err(error) => core.error(
                    Some(chat),
                    format!("Could not set the group photo: {error}"),
                ),
            },
            None => core.error(Some(chat), "Could not read that photo"),
        }
    }
}

pub async fn set_subject(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    subject: String,
) {
    let subject = subject.trim().to_owned();
    if subject.is_empty() {
        core.error(Some(chat), "Group name cannot be empty");
        return;
    }
    let subject = match GroupSubject::new(subject) {
        Ok(subject) => subject,
        Err(error) => {
            core.error(Some(chat), format!("Could not change the group name: {error}"));
            return;
        }
    };
    let text = subject.as_str().to_owned();
    if update_group_cache(&core, &chat, |group| group.subject = text.clone()) {
        core.rename_chat(&chat, &text);
    }
    let Some(client) = client else {
        offline(&core, &chat, "change the group name");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    if let Err(error) = client.groups().set_subject(address, subject).await {
        core.error(Some(chat), format!("Could not change the group name: {error}"));
    }
}

pub async fn set_description(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    description: Option<String>,
) {
    let cleaned = trimmed_opt(description);
    let description = match cleaned
        .as_deref()
        .map(|text| GroupDescription::new(text.to_owned()))
        .transpose()
    {
        Ok(description) => description,
        Err(error) => {
            core.error(
                Some(chat),
                format!("Could not change the group description: {error}"),
            );
            return;
        }
    };
    update_group_cache(&core, &chat, |group| group.description = cleaned);
    let Some(client) = client else {
        offline(&core, &chat, "change the group description");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    if let Err(error) = client
        .groups()
        .set_description(address, description, PreviousDescription::Resolve)
        .await
    {
        let message = if matches!(&error, GroupError::DescriptionConflict) {
            "The group description changed on another device. Try again.".to_owned()
        } else {
            format!("Could not change the group description: {error}")
        };
        core.error(Some(chat), message);
    }
}

pub async fn set_group_avatar(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    path: Option<PathBuf>,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change the group photo");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match path {
        Some(path) => {
            let Some(bytes) = encode_group_avatar(&path) else {
                core.error(Some(chat), "Could not read that photo");
                return;
            };
            match client.groups().set_profile_picture(address, bytes).await {
                Ok(_) => {
                    core.emit(BackendEvent::Toast {
                        message: "Group photo updated".to_owned(),
                        is_error: false,
                    });
                    fetch_avatar(core.clone(), client.clone(), chat.clone(), false).await;
                }
                Err(error) => {
                    core.error(Some(chat), format!("Could not change the group photo: {error}"));
                }
            }
        }
        None => match client.groups().remove_profile_picture(address).await {
            Ok(_) => {
                core.set_avatar(&chat, None);
                core.emit(BackendEvent::Toast {
                    message: "Group photo removed".to_owned(),
                    is_error: false,
                });
            }
            Err(error) => {
                core.error(Some(chat), format!("Could not remove the group photo: {error}"));
            }
        },
    }
}

pub async fn update_group_participants(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    action: GroupParticipantAction,
    users: Vec<UserId>,
) {
    if users.is_empty() {
        return;
    }
    let what = match action {
        GroupParticipantAction::Add => "add participants",
        GroupParticipantAction::Remove => "remove participants",
        GroupParticipantAction::Promote => "promote participants",
        GroupParticipantAction::Demote => "demote participants",
    };
    let Some(client) = client else {
        offline(&core, &chat, what);
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let jids = match participant_jids(&users) {
        Ok(jids) => jids,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let result = match action {
        GroupParticipantAction::Add => {
            client.groups().add_participants(address, &jids).await
        }
        GroupParticipantAction::Remove => {
            client.groups().remove_participants(address, &jids).await
        }
        GroupParticipantAction::Promote => {
            client.groups().promote_participants(address, &jids).await
        }
        GroupParticipantAction::Demote => {
            client.groups().demote_participants(address, &jids).await
        }
    };
    match result {
        Ok(responses) => {
            update_group_cache(&core, &chat, |group| match action {
                GroupParticipantAction::Add => {
                    for user in &users {
                        if !group.participants.iter().any(|p| &p.id == user) {
                            group.participants.push(GroupParticipant {
                                name: Some(core.name_of(user.as_str())),
                                id: user.clone(),
                                is_admin: false,
                                is_super_admin: false,
                                wire: None,
                            });
                        }
                    }
                }
                GroupParticipantAction::Remove => {
                    group.participants.retain(|p| !users.contains(&p.id));
                }
                GroupParticipantAction::Promote => {
                    for participant in &mut group.participants {
                        if users.contains(&participant.id) {
                            participant.is_admin = true;
                        }
                    }
                }
                GroupParticipantAction::Demote => {
                    for participant in &mut group.participants {
                        if users.contains(&participant.id) {
                            participant.is_admin = false;
                            participant.is_super_admin = false;
                        }
                    }
                }
            });
            let failures = participant_errors(&responses);
            if !failures.is_empty() {
                core.error(
                    Some(chat),
                    format!("Could not {what} for {}", failures.join(", ")),
                );
            }
        }
        Err(error) => core.error(Some(chat), format!("Could not {what}: {error}")),
    }
}

pub async fn leave_group(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    let Some(client) = client else {
        offline(&core, &chat, "leave the group");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().leave(address).await {
        Ok(()) => {
            core.delete_chat(&chat);
            core.emit(BackendEvent::ChatRemoved(chat));
            core.emit(BackendEvent::Toast {
                message: "You left the group".to_owned(),
                is_error: false,
            });
        }
        Err(error) => core.error(Some(chat), format!("Could not leave the group: {error}")),
    }
}

pub async fn fetch_group_invite_link(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    reset: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "get the invite link");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().get_invite_link(address, reset).await {
        Ok(link) => {
            update_group_cache(&core, &chat, |group| group.invite_link = Some(link.clone()));
            core.emit(BackendEvent::GroupInviteLinkLoaded { chat, link });
        }
        Err(error) => core.error(Some(chat), format!("Could not get the invite link: {error}")),
    }
}

pub async fn join_group_by_link(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    code_or_url: String,
) {
    let Some(code) = parse_group_invite_code(&code_or_url) else {
        core.error(None, "Enter a valid WhatsApp group invite link or code");
        return;
    };
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not join the group: {NOT_CONNECTED}"),
        );
        return;
    };
    match client.groups().join_with_invite_code(&code).await {
        Ok(JoinGroupResult::Joined(jid)) => {
            let group_chat = ChatId::new(jid.to_non_ad_string());
            if core.lacks_chat(&group_chat) {
                core.add_joined_group(&group_chat, None, now());
            }
            core.emit(BackendEvent::ChatStarted(group_chat.clone()));
            group_info(core.clone(), Some(client), group_chat).await;
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Ok(JoinGroupResult::PendingApproval(_)) => core.emit(BackendEvent::Toast {
            message: "Join request sent".to_owned(),
            is_error: false,
        }),
        Err(error) => core.error(None, format!("Could not join the group: {error}")),
    }
}

pub async fn set_group_settings(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    announce: Option<bool>,
    locked: Option<bool>,
    approval: Option<bool>,
    member_add_all: Option<bool>,
) {
    if announce.is_none()
        && locked.is_none()
        && approval.is_none()
        && member_add_all.is_none()
    {
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "change group settings");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let mut error = None;
    if let Some(announce) = announce {
        match client.groups().set_announce(address.clone(), announce).await {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.admins_only = announce);
            }
            Err(e) => {
                error.get_or_insert_with(|| {
                    format!("Could not change who can send messages: {e}")
                });
            }
        }
    }
    if let Some(locked) = locked {
        match client.groups().set_locked(address.clone(), locked).await {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.locked = locked);
            }
            Err(e) => {
                error.get_or_insert_with(|| {
                    format!("Could not change who can edit group info: {e}")
                });
            }
        }
    }
    if let Some(approval) = approval {
        let mode = if approval {
            MembershipApprovalMode::On
        } else {
            MembershipApprovalMode::Off
        };
        match client
            .groups()
            .set_membership_approval(address.clone(), mode)
            .await
        {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.membership_approval = approval);
            }
            Err(e) => {
                error.get_or_insert_with(|| format!("Could not change member approval: {e}"));
            }
        }
    }
    if let Some(member_add_all) = member_add_all {
        let mode = if member_add_all {
            MemberAddMode::AllMemberAdd
        } else {
            MemberAddMode::AdminAdd
        };
        match client
            .groups()
            .set_member_add_mode(address.clone(), mode)
            .await
        {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| {
                    group.member_add_mode_all = member_add_all;
                });
            }
            Err(e) => {
                error.get_or_insert_with(|| {
                    format!("Could not change who can add members: {e}")
                });
            }
        }
    }
    if let Some(message) = error {
        core.error(Some(chat), message);
    }
}

pub async fn fetch_group_join_requests(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &chat, "load join requests");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().get_membership_requests(address).await {
        Ok(requests) => {
            let requests = requests
                .into_iter()
                .map(|request| {
                    let id = core.canonical(&request.jid, None);
                    let name = core
                        .contact(&id)
                        .and_then(|contact| contact.name.or(contact.push_name))
                        .or_else(|| jid::phone_of(&id).map(|phone| format!("+{phone}")));
                    GroupJoinRequest {
                        user_id: UserId::new(id),
                        name,
                        requested_at: request
                            .request_time
                            .unwrap_or(0)
                            .min(i64::MAX as u64) as i64,
                    }
                })
                .collect();
            core.emit(BackendEvent::GroupJoinRequestsLoaded { chat, requests });
        }
        Err(error) => core.error(Some(chat), format!("Could not load join requests: {error}")),
    }
}

pub async fn handle_group_join_request(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    user: UserId,
    approve: bool,
) {
    let action = if approve { "approve" } else { "reject" };
    let Some(client) = client else {
        offline(&core, &chat, if approve { "approve the join request" } else { "reject the join request" });
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let user_jid = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let participants = [user_jid];
    let result = if approve {
        client
            .groups()
            .approve_membership_requests(address, &participants)
            .await
    } else {
        client
            .groups()
            .reject_membership_requests(address, &participants)
            .await
    };
    match result {
        Ok(responses) => {
            let failures = participant_errors(&responses);
            if failures.is_empty() {
                if approve {
                    update_group_cache(&core, &chat, |group| {
                        if !group.participants.iter().any(|p| p.id == user) {
                            group.participants.push(GroupParticipant {
                                name: Some(core.name_of(user.as_str())),
                                id: user.clone(),
                                is_admin: false,
                                is_super_admin: false,
                                wire: None,
                            });
                        }
                    });
                }
                fetch_group_join_requests(core.clone(), Some(client), chat.clone()).await;
                core.emit(BackendEvent::Toast {
                    message: if approve {
                        "Join request approved".to_owned()
                    } else {
                        "Join request rejected".to_owned()
                    },
                    is_error: false,
                });
            } else {
                core.error(
                    Some(chat),
                    format!("Could not {action} the join request for {}", failures.join(", ")),
                );
            }
        }
        Err(error) => {
            core.error(
                Some(chat),
                format!("Could not {action} the join request: {error}"),
            );
        }
    }
}

pub async fn resolve_group_lids(core: Arc<Core>, client: Arc<Client>, chat: ChatId) -> bool {
    let Some(mut group) = core.get_group(&chat) else {
        return false;
    };
    let unresolved: Vec<_> = group
        .participants
        .iter()
        .map(|p| &p.id)
        .chain(group.owner.iter())
        .filter_map(|id| jid::parse(id.as_str()))
        .filter(|jid| jid.is_lid() && !core.knows_lid(&jid.to_non_ad_string()))
        .collect();
    let mut learned = false;
    for jid in &unresolved {
        super::worker::learn_lid(&core, &client, jid).await;
        learned |= core.knows_lid(&jid.to_non_ad_string());
    }
    if !learned {
        return false;
    }
    let own = core.own();
    for p in &mut group.participants {
        let id = core.canonical_str(p.id.as_str());
        if id != p.id.as_str() {
            p.name = Some(if own.is(&id) {
                "You".to_owned()
            } else {
                core.name_of(&id)
            });
            p.id = UserId::new(id);
        }
    }
    if let Some(owner) = &mut group.owner {
        *owner = UserId::new(core.canonical_str(owner.as_str()));
    }
    core.checked(core.store.upsert_group(&group));
    core.emit(BackendEvent::GroupInfoLoaded(group));
    true
}

pub async fn sync_groups(core: Arc<Core>, client: Arc<Client>) {
    let groups = match client.groups().list_participating().await {
        Ok(groups) => groups,
        Err(error) => {
            tracing::warn!(%error, "could not list joined groups");
            return;
        }
    };
    let mut chats = Vec::new();
    let mut announcements = Vec::new();
    for group in groups {
        let GroupHierarchy::Subgroup { parent, kind } = group.hierarchy else {
            continue;
        };
        let chat = ChatId::new(group.id.to_non_ad_string());
        if matches!(kind, SubgroupKind::Announcement) {
            announcements.push(chat.clone());
        }
        lock(&core.community_parents).insert(chat.clone(), parent);
        chats.push((chat, group.subject));
    }
    let added = core.add_joined_groups(chats);
    if added > 0 {
        tracing::info!(added, "added community chats without messages");
    }
    for chat in announcements {
        if core.current_avatar(&chat).is_none() {
            fetch_avatar(core.clone(), client.clone(), chat, false).await;
        }
    }
}

fn own_is(core: &Core, id: &str) -> bool {
    core.own().is(id)
}

fn group_info_is_admin(core: &Core, group: &GroupInfo) -> bool {
    if group
        .owner
        .as_ref()
        .is_some_and(|owner| own_is(core, owner.as_str()))
    {
        return true;
    }
    group
        .participants
        .iter()
        .any(|participant| {
            own_is(core, participant.id.as_str())
                && (participant.is_admin || participant.is_super_admin)
        })
}

fn metadata_is_admin(core: &Core, meta: &whatsapp_rust::GroupMetadata) -> bool {
    if let Some(creator) = &meta.creator {
        let id = core.canonical(creator, meta.creator_pn.as_ref());
        if own_is(core, &id) {
            return true;
        }
    }
    meta.participants.iter().any(|participant| {
        let id = core.canonical(&participant.jid, participant.phone_number.as_ref());
        own_is(core, &id) && (participant.is_admin() || participant.is_super_admin())
    })
}

fn local_group_snapshot(
    core: &Core,
) -> (
    HashMap<ChatId, GroupInfo>,
    HashMap<ChatId, ChatSummary>,
    HashMap<ChatId, ChatId>,
) {
    let mut groups = HashMap::new();
    let mut chats = HashMap::new();
    for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
        if let Some(list) = core.checked(core.store.list_chats(filter)) {
            for chat in list {
                if let Some(group) = core.get_group(&chat.id) {
                    groups.insert(chat.id.clone(), group);
                }
                chats.insert(chat.id.clone(), chat);
            }
        }
    }
    let links = lock(&core.community_parents)
        .iter()
        .map(|(chat, parent)| (chat.clone(), ChatId::new(core.canonical(parent, None))))
        .collect();
    (groups, chats, links)
}

fn push_unique_chat(list: &mut Vec<ChatId>, id: ChatId) {
    if !list.contains(&id) {
        list.push(id);
    }
}

fn sort_subgroups(subgroups: &mut [CommunitySubgroup]) {
    subgroups.sort_by(|a, b| {
        b.is_announcement
            .cmp(&a.is_announcement)
            .then_with(|| b.is_general.cmp(&a.is_general))
            .then_with(|| a.subject.to_lowercase().cmp(&b.subject.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn cached_subgroup_from_local(
    core: &Core,
    id: &ChatId,
    group: Option<&GroupInfo>,
    chat: Option<&ChatSummary>,
) -> CommunitySubgroup {
    let subject = group
        .map(|group| group.subject.trim().to_owned())
        .filter(|subject| !subject.is_empty())
        .or_else(|| {
            chat.map(|chat| chat.title.trim().to_owned())
                .filter(|title| !title.is_empty())
        })
        .unwrap_or_else(|| "Group".to_owned());
    let is_announcement = group.is_some_and(|group| group.is_announcement_group);
    let is_general = !is_announcement
        && subject
            .trim()
            .eq_ignore_ascii_case("general");
    let participant_count = group
        .map(|group| group.participants.len() as u32)
        .filter(|count| *count > 0);
    CommunitySubgroup {
        id: id.clone(),
        subject,
        description: group.and_then(|group| group.description.clone()),
        is_announcement,
        is_general,
        is_member: !core.lacks_chat(id),
        participant_count,
    }
}

fn cached_subgroups(core: &Core, community: &ChatId) -> Vec<CommunitySubgroup> {
    let (groups, chats, links) = local_group_snapshot(core);
    let parent = core.resolve_merged(community);
    let mut ids: Vec<ChatId> = Vec::new();
    for (id, group) in &groups {
        if group.linked_parent_id.as_ref() == Some(&parent) || links.get(id) == Some(&parent) {
            push_unique_chat(&mut ids, id.clone());
        }
    }
    for (chat, link) in &links {
        if link == &parent {
            push_unique_chat(&mut ids, chat.clone());
        }
    }
    let mut subgroups: Vec<CommunitySubgroup> = ids
        .into_iter()
        .filter_map(|id| {
            let group = groups
                .get(&id)
                .cloned()
                .or_else(|| core.get_group(&id));
            let chat = chats.get(&id);
            if group.is_none() && chat.is_none() {
                return None;
            }
            Some(cached_subgroup_from_local(
                core,
                &id,
                group.as_ref(),
                chat,
            ))
        })
        .collect();
    sort_subgroups(&mut subgroups);
    subgroups
}

fn cached_communities(core: &Core) -> Vec<CommunitySummary> {
    let (groups, chats, links) = local_group_snapshot(core);
    let mut parent_ids: Vec<ChatId> = Vec::new();
    for group in groups.values() {
        if group.is_community {
            push_unique_chat(&mut parent_ids, group.id.clone());
        }
        if let Some(parent) = &group.linked_parent_id {
            push_unique_chat(&mut parent_ids, parent.clone());
        }
    }
    for parent in links.values() {
        push_unique_chat(&mut parent_ids, parent.clone());
    }
    let mut communities: Vec<CommunitySummary> = parent_ids
        .into_iter()
        .map(|id| {
            let parent = core.resolve_merged(&id);
            let parent_group = groups
                .get(&parent)
                .cloned()
                .or_else(|| core.get_group(&parent));
            let parent_chat = chats.get(&parent);
            let subject = parent_group
                .as_ref()
                .map(|group| group.subject.trim().to_owned())
                .filter(|subject| !subject.is_empty())
                .or_else(|| {
                    parent_chat
                        .map(|chat| chat.title.trim().to_owned())
                        .filter(|title| !title.is_empty())
                })
                .unwrap_or_else(|| "Community".to_owned());
            let subgroups = cached_subgroups(core, &parent);
            let announcement_chat_id = subgroups
                .iter()
                .find(|subgroup| subgroup.is_announcement)
                .map(|subgroup| subgroup.id.clone());
            CommunitySummary {
                id: parent,
                subject,
                description: parent_group
                    .as_ref()
                    .and_then(|group| group.description.clone()),
                avatar_path: core.current_avatar(&id).or_else(|| {
                    parent_chat
                        .and_then(|chat| chat.avatar_path.clone())
                        .filter(|path| path.is_file())
                }),
                announcement_chat_id,
                is_admin: parent_group
                    .as_ref()
                    .is_some_and(|group| group_info_is_admin(core, group)),
                subgroups,
            }
        })
        .collect();
    communities.sort_by(|a, b| {
        a.subject
            .to_lowercase()
            .cmp(&b.subject.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    communities
}

fn wire_subgroup_to_domain(
    core: &Core,
    subgroup: &whatsapp_rust::CommunitySubgroup,
    count: Option<u32>,
) -> CommunitySubgroup {
    let id = ChatId::new(core.canonical(&subgroup.id, None));
    let cached = core.get_group(&id);
    let chat = core.get_chat(&id);
    let subject = if !subgroup.subject.trim().is_empty() {
        subgroup.subject.clone()
    } else {
        cached
            .as_ref()
            .map(|group| group.subject.trim().to_owned())
            .filter(|subject| !subject.is_empty())
            .or_else(|| {
                chat.as_ref()
                    .map(|chat| chat.title.trim().to_owned())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or_else(|| "Group".to_owned())
    };
    CommunitySubgroup {
        id: id.clone(),
        subject,
        description: cached.as_ref().and_then(|group| group.description.clone()),
        is_announcement: subgroup.is_default_sub_group,
        is_general: subgroup.is_general_chat,
        is_member: !core.lacks_chat(&id),
        participant_count: count.or(subgroup.participant_count),
    }
}

pub async fn load_communities(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = client else {
        core.emit(BackendEvent::CommunitiesLoaded(cached_communities(&core)));
        return;
    };
    let overviews = match client.community().list_participating().await {
        Ok(overviews) => overviews,
        Err(error) => {
            tracing::warn!(%error, "could not list communities");
            let cached = cached_communities(&core);
            if cached.is_empty() {
                core.error(None, format!("Could not load communities: {error}"));
            }
            core.emit(BackendEvent::CommunitiesLoaded(cached));
            return;
        }
    };
    let metadata = client
        .community()
        .fetch_participating_metadata()
        .await
        .unwrap_or_default();
    for (jid, meta) in &metadata {
        let chat = ChatId::new(core.canonical(jid, None));
        let group = group_info_from_metadata(&core, &chat, meta);
        core.checked(core.store.upsert_group(&group));
    }
    let mut parent_overviews = Vec::new();
    let mut subgroup_overviews: HashMap<ChatId, Vec<&whatsapp_rust::GroupOverview>> =
        HashMap::new();
    for overview in &overviews {
        match &overview.hierarchy {
            GroupHierarchy::Community => parent_overviews.push(overview),
            GroupHierarchy::Subgroup { parent, .. } => {
                let parent_id = ChatId::new(core.canonical(parent, None));
                subgroup_overviews.entry(parent_id).or_default().push(overview);
            }
            _ => {}
        }
    }
    let mut communities: Vec<CommunitySummary> = parent_overviews
        .into_iter()
        .map(|overview| {
            let id = ChatId::new(core.canonical(&overview.id, None));
            let local = core.get_group(&id);
            let meta = metadata.get(&overview.id);
            let subject = overview
                .subject
                .clone()
                .map(|subject| subject.trim().to_owned())
                .filter(|subject| !subject.is_empty())
                .or_else(|| {
                    local
                        .as_ref()
                        .map(|group| group.subject.trim().to_owned())
                        .filter(|subject| !subject.is_empty())
                })
                .or_else(|| core.get_chat(&id).map(|chat| chat.title))
                .unwrap_or_else(|| "Community".to_owned());
            let mut subgroups: Vec<CommunitySubgroup> = subgroup_overviews
                .get(&id)
                .map(|list| {
                    list.iter()
                        .filter_map(|overview| match &overview.hierarchy {
                            GroupHierarchy::Subgroup { kind, .. } => {
                                let sub_id = ChatId::new(core.canonical(&overview.id, None));
                                let cached = core.get_group(&sub_id);
                                let chat = core.get_chat(&sub_id);
                                let sub_subject = overview
                                    .subject
                                    .clone()
                                    .map(|subject| subject.trim().to_owned())
                                    .filter(|subject| !subject.is_empty())
                                    .or_else(|| {
                                        cached
                                            .as_ref()
                                            .map(|group| group.subject.trim().to_owned())
                                            .filter(|subject| !subject.is_empty())
                                    })
                                    .or_else(|| chat.as_ref().map(|chat| chat.title.clone()))
                                    .unwrap_or_else(|| "Group".to_owned());
                                Some(CommunitySubgroup {
                                    id: sub_id,
                                    subject: sub_subject,
                                    description: cached
                                        .as_ref()
                                        .and_then(|group| group.description.clone()),
                                    is_announcement: matches!(
                                        kind,
                                        SubgroupKind::Announcement
                                    ),
                                    is_general: matches!(kind, SubgroupKind::General),
                                    is_member: true,
                                    participant_count: overview.participant_count,
                                })
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            for cached in cached_subgroups(&core, &id) {
                if !subgroups.iter().any(|subgroup| subgroup.id == cached.id) {
                    subgroups.push(cached);
                }
            }
            sort_subgroups(&mut subgroups);
            let announcement_chat_id = subgroups
                .iter()
                .find(|subgroup| subgroup.is_announcement)
                .map(|subgroup| subgroup.id.clone());
            let is_admin = meta
                .is_some_and(|meta| metadata_is_admin(&core, meta))
                || local
                    .as_ref()
                    .is_some_and(|group| group_info_is_admin(&core, group));
            CommunitySummary {
                id: id.clone(),
                subject,
                description: meta
                    .and_then(|meta| meta.description.clone())
                    .or_else(|| local.and_then(|group| group.description)),
                avatar_path: core.current_avatar(&id),
                announcement_chat_id,
                is_admin,
                subgroups,
            }
        })
        .collect();
    communities.sort_by(|a, b| {
        a.subject
            .to_lowercase()
            .cmp(&b.subject.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    core.emit(BackendEvent::CommunitiesLoaded(communities));
}

pub async fn load_community_subgroups(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
) {
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let Some(client) = client else {
        let subgroups = cached_subgroups(&core, &community);
        core.emit(BackendEvent::CommunitySubgroupsLoaded {
            community,
            subgroups,
        });
        return;
    };
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community.clone()), error);
            let subgroups = cached_subgroups(&core, &community);
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            });
            return;
        }
    };
    let community_api = client.community();
    let (subgroups_result, counts_result) = tokio::join!(
        community_api.get_subgroups(&parent_jid),
        community_api.get_subgroup_participant_counts(&parent_jid)
    );
    let counts: HashMap<String, u32> = counts_result
        .unwrap_or_default()
        .into_iter()
        .map(|(jid, count)| (jid.to_non_ad_string(), count))
        .collect();
    match subgroups_result {
        Ok(wire) => {
            let mut subgroups: Vec<CommunitySubgroup> = wire
                .iter()
                .map(|subgroup| {
                    let count = counts
                        .get(&subgroup.id.to_non_ad_string())
                        .copied();
                    wire_subgroup_to_domain(&core, subgroup, count)
                })
                .collect();
            for cached in cached_subgroups(&core, &community) {
                if !subgroups.iter().any(|subgroup| subgroup.id == cached.id) {
                    subgroups.push(cached);
                }
            }
            sort_subgroups(&mut subgroups);
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            });
        }
        Err(error) => {
            let cached = cached_subgroups(&core, &community);
            if cached.is_empty() {
                core.error(Some(community.clone()), format!("Could not load groups: {error}"));
            }
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups: cached,
            });
        }
    }
}

pub async fn create_community(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    name: String,
    description: Option<String>,
    create_general_chat: bool,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a community name");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            format!("Could not create the community: {NOT_CONNECTED}"),
        );
        return;
    };
    let mut options = match CreateCommunityOptions::new(name) {
        Ok(options) => options,
        Err(error) => {
            core.error(None, format!("Could not create the community: {error}"));
            return;
        }
    };
    options.create_general_chat = create_general_chat;
    if let Some(description) = trimmed_opt(description) {
        let description = match GroupDescription::new(description) {
            Ok(description) => description,
            Err(error) => {
                core.error(None, format!("Could not create the community: {error}"));
                return;
            }
        };
        options = options.with_description(description);
    }
    match client.community().create(options).await {
        Ok(result) => {
            let meta = result.metadata;
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            group.is_community = true;
            core.checked(core.store.upsert_group(&group));
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Community created".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            let partial = matches!(&error, CommunityError::ConfigurationFailed { .. });
            if partial {
                load_communities(core.clone(), Some(client)).await;
            }
            core.error(None, format!("Could not create the community: {error}"));
        }
    }
}

pub async fn deactivate_community(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "deactivate the community");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let address = match jid_of(community.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client.community().deactivate(address).await {
        Ok(()) => {
            if let Some(mut group) = core.get_group(&community) {
                group.is_community = false;
                core.checked(core.store.upsert_group(&group));
            }
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Community deactivated".to_owned(),
                is_error: false,
            });
        }
        Err(error) => core.error(
            Some(community),
            format!("Could not deactivate the community: {error}"),
        ),
    }
}

pub async fn create_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    name: String,
    participants: Vec<UserId>,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(Some(community), "Enter a group name");
        return;
    }
    let Some(client) = client else {
        offline(&core, &community, "create the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let participant_jids = match participant_jids(&participants) {
        Ok(jids) => jids,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let options = CreateSubgroupOptions::new(name, &participant_jids, parent_jid);
    match client.community().create_subgroup_with_options(options).await {
        Ok(result) => {
            let meta = result.metadata;
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            if group.linked_parent_id.is_none() {
                group.linked_parent_id = Some(community.clone());
            }
            core.checked(core.store.upsert_group(&group));
            if core.lacks_chat(&chat) {
                core.add_joined_group(&chat, Some(group.subject.clone()), now());
            } else {
                core.rename_chat(&chat, &group.subject);
            }
            core.emit(BackendEvent::GroupInfoLoaded(group));
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group created".to_owned(),
                is_error: false,
            });
        }
        Err(error) => core.error(
            Some(community),
            format!("Could not create the group: {error}"),
        ),
    }
}

pub async fn link_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "link the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .community()
        .link_subgroups(parent_jid.clone(), std::slice::from_ref(&subgroup_jid))
        .await
    {
        Ok(result) => {
            if let Some(failure) = result.failed_groups.first() {
                core.error(
                    Some(community),
                    format!("Could not link the group (code {})", failure.code),
                );
                return;
            }
            if let Some(mut group) = core.get_group(&subgroup) {
                group.linked_parent_id = Some(community.clone());
                core.checked(core.store.upsert_group(&group));
                core.emit(BackendEvent::GroupInfoLoaded(group));
            }
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group linked".to_owned(),
                is_error: false,
            });
        }
        Err(error) => core.error(
            Some(community),
            format!("Could not link the group: {error}"),
        ),
    }
}

pub async fn unlink_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "unlink the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .community()
        .unlink_subgroups(
            parent_jid.clone(),
            std::slice::from_ref(&subgroup_jid),
            false,
        )
        .await
    {
        Ok(result) => {
            if let Some(failure) = result.failed_groups.first() {
                core.error(
                    Some(community),
                    format!("Could not unlink the group (code {})", failure.code),
                );
                return;
            }
            if let Some(mut group) = core.get_group(&subgroup) {
                if group.linked_parent_id.as_ref() == Some(&community) {
                    group.linked_parent_id = None;
                }
                core.checked(core.store.upsert_group(&group));
                core.emit(BackendEvent::GroupInfoLoaded(group));
            }
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group unlinked".to_owned(),
                is_error: false,
            });
        }
        Err(error) => core.error(
            Some(community),
            format!("Could not unlink the group: {error}"),
        ),
    }
}

pub async fn join_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "join the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .community()
        .join_subgroup(parent_jid.clone(), subgroup_jid.clone())
        .await
    {
        Ok(meta) => {
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            if group.linked_parent_id.is_none() {
                group.linked_parent_id = Some(community.clone());
            }
            core.checked(core.store.upsert_group(&group));
            if core.lacks_chat(&chat) {
                core.add_joined_group(&chat, Some(group.subject.clone()), now());
            } else {
                core.rename_chat(&chat, &group.subject);
            }
            core.emit(BackendEvent::GroupInfoLoaded(group));
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::ChatStarted(chat));
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Err(CommunityError::MembershipApprovalRequired(_)) => core.emit(BackendEvent::Toast {
            message: "Join request sent — waiting for admin approval".to_owned(),
            is_error: false,
        }),
        Err(error) => core.error(
            Some(community),
            format!("Could not join the group: {error}"),
        ),
    }
}

pub fn load_message_comments(core: &Core, chat: ChatId, parent_message_id: MessageId) {
    let chat = core.resolve_merged(&chat);
    let comments = core.comments(&chat, &parent_message_id);
    core.emit(BackendEvent::MessageCommentsLoaded {
        chat,
        parent_message_id,
        comments,
    });
}

pub fn load_comment_counts(core: &Core, chat: ChatId) {
    let chat = core.resolve_merged(&chat);
    let counts = core.comment_counts(&chat);
    core.emit(BackendEvent::CommentCountsUpdated { chat, counts });
}

pub async fn send_message_comment(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    parent_message_id: MessageId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(Some(chat), format!("Could not comment: {NOT_CONNECTED}"));
        return;
    };
    let Some(parent) = core.get_message(&chat, &parent_message_id) else {
        core.error(Some(chat), "That post is no longer available");
        return;
    };
    let chat_jid = match jid_of(chat.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    if !chat_jid.is_group() {
        core.error(
            Some(chat),
            "Comments are only available on community announcement posts",
        );
        return;
    }
    let parent_id = match whatsapp_rust::MessageId::new(parent_message_id.as_str()) {
        Ok(id) => id,
        Err(error) => {
            core.error(Some(chat), error.to_string());
            return;
        }
    };
    let sender = if parent.outgoing {
        None
    } else {
        jid::parse(&core.wire_sender(&parent))
    };
    let parent_ref = match MessageRef::new(&chat_jid, parent_id, sender.as_ref(), parent.outgoing) {
        Ok(parent_ref) => parent_ref,
        Err(error) => {
            core.error(Some(chat), format!("Could not comment: {error}"));
            return;
        }
    };
    let comments = client.comments();
    match comments.send_text(&parent_ref, &text).await {
        Ok(result) => {
            let comment = CommentItem {
                id: MessageId::new(result.message_id.as_str()),
                chat_id: chat.clone(),
                parent_message_id: parent_message_id.clone(),
                sender_id: UserId::new(core.own().id()),
                sender_name: "You".to_owned(),
                outgoing: true,
                timestamp: now(),
                text,
            };
            core.upsert_comment(comment);
            load_message_comments(&core, chat.clone(), parent_message_id);
            load_comment_counts(&core, chat);
        }
        Err(error) => {
            let detail = error.to_string();
            let lower = detail.to_ascii_lowercase();
            let message = if lower.contains("messagesecret")
                || lower.contains("message secret")
            {
                "This post can't be commented on because its key is missing".to_owned()
            } else if lower.contains("not logged in") || lower.contains("not connected") {
                format!("Could not comment: {NOT_CONNECTED}")
            } else {
                format!("Could not comment: {detail}")
            };
            core.error(Some(chat), message);
        }
    }
}

pub async fn joined_group(core: Arc<Core>, client: Arc<Client>, chat: ChatId, joined_at: i64) {
    if !core.lacks_chat(&chat) {
        return;
    }
    group_info(core.clone(), Some(client), chat.clone()).await;
    core.add_joined_group(&chat, None, joined_at);
}

pub async fn contact_info(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let mut contact = core.contact(user.as_str()).unwrap_or_else(|| ContactInfo {
        id: user.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(user.as_str()),
        about: None,
        avatar_path: None,
    });
    core.emit(BackendEvent::ContactInfoLoaded(contact.clone()));
    let (Some(client), Ok(address)) = (client, jid_of(user.as_str())) else {
        return;
    };
    match client
        .contacts()
        .get_user_info(std::slice::from_ref(&address))
        .await
    {
        Ok(found) => {
            let Some(info) = found.into_values().next() else {
                return;
            };
            contact.about = info.status.or(contact.about);
            core.checked(core.store.upsert_contact(&contact));
            core.emit(BackendEvent::ContactInfoLoaded(contact));
        }
        Err(error) => core.error(None, format!("Could not load contact info: {error}")),
    }
}

async fn lookup_picture(
    client: &Client,
    chat: &ChatId,
    target: ProfilePictureTarget<'_>,
    full: bool,
) -> Option<ProfilePictureLookup> {
    let kind = if full {
        ProfilePictureType::Full
    } else {
        ProfilePictureType::Preview
    };
    match client
        .pictures()
        .lookup(ProfilePictureRequest::new(target, kind))
        .await
    {
        Ok(outcome) => Some(outcome),
        Err(error) => {
            tracing::debug!(%error, chat = %chat, "profile picture lookup failed");
            None
        }
    }
}

const GROUP_INFO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
const MAX_AVATAR_BYTES: usize = 5 * 1024 * 1024;
static AVATAR_PART_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub async fn fetch_avatar(core: Arc<Core>, client: Arc<Client>, chat: ChatId, full: bool) -> bool {
    let raw = chat.as_str();
    if raw.is_empty() || raw.ends_with("@broadcast") || raw.ends_with("@newsletter") {
        return true;
    }
    let Ok(address) = jid_of(raw) else {
        return true;
    };
    let target = if address.is_group() {
        ProfilePictureTarget::Group(&address)
    } else {
        ProfilePictureTarget::Contact(&address)
    };
    let Some(mut lookup) = lookup_picture(&client, &chat, target, full).await else {
        return false;
    };
    let parent = lock(&core.community_parents).get(&chat).cloned();
    if let Some(parent) = parent.filter(|_| !matches!(lookup, ProfilePictureLookup::Found(_))) {
        let target = ProfilePictureTarget::Community(&parent);
        let Some(found) = lookup_picture(&client, &chat, target, full).await else {
            return false;
        };
        lookup = found;
    }
    match lookup {
        ProfilePictureLookup::Found(pic) => {
            let preview = core.avatar_path(&chat, &pic.id);
            let path = if full {
                full_avatar_path(&core.current_avatar(&chat).unwrap_or(preview))
            } else {
                preview
            };
            let finish = |path: std::path::PathBuf| {
                if full {
                    core.full_avatar_ready(&chat, path);
                } else {
                    core.set_avatar(&chat, Some(path));
                }
            };
            if path.is_file() {
                finish(path);
                return true;
            }
            let response = match client
                .http_client()
                .execute(HttpRequest::get(pic.url))
                .await
            {
                Ok(resp) => resp,
                Err(error) => {
                    tracing::debug!(%error, chat = %chat, "profile picture download failed");
                    return false;
                }
            };
            if !(200..300).contains(&response.status_code)
                || response.body.is_empty()
                || response.body.len() > MAX_AVATAR_BYTES
            {
                tracing::debug!(
                    status = response.status_code,
                    bytes = response.body.len(),
                    chat = %chat,
                    "ignoring unexpected profile picture response"
                );
                return false;
            }
            if let Some(parent) = path.parent()
                && let Err(error) = tokio::fs::create_dir_all(parent).await
            {
                tracing::warn!(%error, "could not create avatar cache directory");
                return false;
            }
            let seq = AVATAR_PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let partial = path.with_extension(format!("{seq}.part"));
            if let Err(error) = tokio::fs::write(&partial, &response.body).await {
                let _ = tokio::fs::remove_file(&partial).await;
                tracing::warn!(%error, "could not write avatar cache file");
                return false;
            }
            if let Err(error) = tokio::fs::rename(&partial, &path).await {
                let _ = tokio::fs::remove_file(&partial).await;
                if path.is_file() {
                    finish(path);
                    return true;
                }
                tracing::warn!(%error, "could not finalize avatar cache file");
                return false;
            }
            finish(path);
            true
        }
        ProfilePictureLookup::NotFound => {
            core.set_avatar(&chat, None);
            true
        }
        ProfilePictureLookup::Unchanged => core
            .current_avatar(&chat)
            .is_some_and(|p| !full || full_avatar_path(&p).is_file()),
        ProfilePictureLookup::NotAuthorized | _ => true,
    }
}

fn own_contact(core: &Core, id: &UserId) -> ContactInfo {
    core.contact(id.as_str()).unwrap_or_else(|| ContactInfo {
        id: id.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(id.as_str()),
        about: None,
        avatar_path: None,
    })
}

fn own_user_id(core: &Core, client: Option<&Client>) -> Option<UserId> {
    let id = core.own().id();
    if !id.is_empty() {
        return Some(UserId::new(id));
    }
    let client = client?;
    client
        .pn()
        .map(|jid| jid.to_non_ad_string())
        .or_else(|| client.lid().map(|jid| jid.to_non_ad_string()))
        .filter(|id| !id.is_empty())
        .map(UserId::new)
}

fn own_profile_from_state(core: &Core, client: Option<&Client>) -> OwnProfile {
    let user_id = own_user_id(core, client);
    let id = user_id.as_ref().map(|user| user.as_str().to_owned());
    let contact = id.as_deref().and_then(|id| core.contact(id));
    let meta = core.own_status_meta();
    let expired = meta.expires_at.is_some_and(|expires| expires <= now());
    let about_emoji = if expired { None } else { meta.emoji };
    let about_expires_at = if expired { None } else { meta.expires_at };
    let about = if expired {
        None
    } else {
        contact
            .as_ref()
            .and_then(|contact| contact.about.clone())
            .filter(|text| !text.is_empty())
    };
    let client_name = client
        .map(Client::push_name)
        .filter(|name| !name.trim().is_empty());
    let push_name = client_name
        .or_else(|| {
            contact
                .as_ref()
                .and_then(|contact| contact.push_name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .or_else(|| {
            contact
                .as_ref()
                .and_then(|contact| contact.name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_default();
    let phone = contact
        .as_ref()
        .and_then(|contact| contact.phone.clone())
        .or_else(|| id.as_deref().and_then(jid::phone_of));
    let avatar_path = contact
        .as_ref()
        .and_then(|contact| contact.avatar_path.clone())
        .or_else(|| {
            id.as_ref()
                .and_then(|id| core.current_avatar(&ChatId::new(id.clone())))
        });
    OwnProfile {
        user_id,
        push_name,
        about,
        about_emoji,
        about_expires_at,
        username: core.own_username(),
        phone,
        avatar_path,
    }
}

fn emit_own_profile(core: &Core, client: Option<&Client>) {
    core.emit(BackendEvent::OwnProfileLoaded(own_profile_from_state(
        core, client,
    )));
}

fn online_client(core: &Core, client: Option<Arc<Client>>, what: &str) -> Option<Arc<Client>> {
    match client {
        Some(client) if client.is_socket_connected() => Some(client),
        _ => {
            core.error(None, format!("Could not {what}: {NOT_CONNECTED}"));
            None
        }
    }
}

fn apply_own_push_name(core: &Core, id: &UserId, name: &str) {
    let mut contact = own_contact(core, id);
    if contact.push_name.as_deref() == Some(name) && contact.phone.is_some() {
        return;
    }
    contact.push_name = Some(name.to_owned());
    if contact.phone.is_none() {
        contact.phone = jid::phone_of(id.as_str());
    }
    if core.checked(core.store.upsert_contact(&contact)).is_some() {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
}

fn apply_own_about(core: &Core, id: &UserId, about: Option<&str>) {
    let next = about
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let existing = core.contact(id.as_str());
    if existing.is_none() && next.is_none() {
        return;
    }
    let mut contact = existing.unwrap_or_else(|| own_contact(core, id));
    if contact.about == next {
        return;
    }
    contact.about = next;
    if core.checked(core.store.upsert_contact(&contact)).is_some() {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
}

fn save_own_avatar(core: &Core, id: &UserId, bytes: &[u8]) -> Option<PathBuf> {
    let path = core.avatar_path(&ChatId::new(id.0.clone()), "own-profile");
    let parent = path.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

pub async fn load_own_profile(core: Arc<Core>, client: Option<Arc<Client>>) {
    if let Some(client) = client.as_ref().filter(|client| client.is_socket_connected()) {
        match client.mex().get_username().await {
            Ok(found) => core.set_own_username(found.and_then(|username| username.username)),
            Err(error) => tracing::debug!(%error, "could not load own username"),
        }
    }
    emit_own_profile(&core, client.as_deref());
}

pub async fn set_own_push_name(core: Arc<Core>, client: Option<Arc<Client>>, name: String) {
    let trimmed = name.trim().to_owned();
    if trimmed.is_empty() {
        core.error(None, "Enter a display name");
        return;
    }
    let Some(client) = online_client(&core, client, "change your display name") else {
        return;
    };
    match client.profile().set_push_name(&trimmed).await {
        Ok(PushNameOutcome::Synced) => core.emit(BackendEvent::Toast {
            message: "Display name updated".to_owned(),
            is_error: false,
        }),
        Ok(PushNameOutcome::SyncPending { .. }) => core.emit(BackendEvent::Toast {
            message: "Display name updated; sync with your other devices is pending".to_owned(),
            is_error: false,
        }),
        Ok(_) => {}
        Err(error) => {
            core.error(None, format!("Could not change your display name: {error}"));
            return;
        }
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_push_name(&core, &id, &trimmed);
    }
    emit_own_profile(&core, Some(&client));
}

pub async fn set_own_text_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    text: String,
    emoji: Option<String>,
    duration_secs: Option<u64>,
) {
    let trimmed = text.trim().to_owned();
    let emoji = emoji
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if trimmed.is_empty() && emoji.is_none() {
        core.error(None, "Add some text or an emoji for your status");
        return;
    }
    let expiry = match duration_secs {
        None => TextStatusExpiry::Never,
        Some(0) => {
            core.error(None, "Status duration must be at least one second");
            return;
        }
        Some(secs) => TextStatusExpiry::After(Duration::from_secs(secs)),
    };
    let Some(client) = online_client(&core, client, "update your status") else {
        return;
    };
    if let Err(error) = client
        .profile()
        .set_text_status(&trimmed, emoji.as_deref(), expiry)
        .await
    {
        core.error(None, format!("Could not update your status: {error}"));
        return;
    }
    let about = if trimmed.is_empty() {
        emoji.clone().unwrap_or_default()
    } else {
        trimmed
    };
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_about(&core, &id, Some(&about));
    }
    let expires_at = duration_secs.map(|secs| {
        now().saturating_add(i64::try_from(secs).unwrap_or(i64::MAX))
    });
    core.set_own_status_meta(OwnStatusMeta {
        emoji,
        expires_at,
    });
    core.emit(BackendEvent::Toast {
        message: "Status updated".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn clear_own_text_status(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "clear your status") else {
        return;
    };
    if let Err(error) = client.profile().clear_text_status().await {
        core.error(None, format!("Could not clear your status: {error}"));
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_about(&core, &id, None);
    }
    core.set_own_status_meta(OwnStatusMeta::default());
    core.emit(BackendEvent::Toast {
        message: "Status cleared".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn set_own_profile_picture(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    path: PathBuf,
) {
    let Some(client) = online_client(&core, client, "change your profile photo") else {
        return;
    };
    let Some(bytes) = encode_group_avatar(&path) else {
        core.error(None, "Could not read that photo");
        return;
    };
    if let Err(error) = client
        .profile()
        .set_profile_picture(bytes.clone())
        .await
    {
        core.error(None, format!("Could not change your profile photo: {error}"));
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        match save_own_avatar(&core, &id, &bytes) {
            Some(saved) => core.set_avatar(&ChatId::new(id.0), Some(saved)),
            None => core.error(None, "Could not save the profile photo locally"),
        }
    }
    core.emit(BackendEvent::Toast {
        message: "Profile photo updated".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn remove_own_profile_picture(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "remove your profile photo") else {
        return;
    };
    if let Err(error) = client.profile().remove_profile_picture().await {
        core.error(None, format!("Could not remove your profile photo: {error}"));
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        if let Some(old) = core
            .contact(id.as_str())
            .and_then(|contact| contact.avatar_path)
            && old.starts_with(core.media_dir.join("avatars"))
        {
            let _ = std::fs::remove_file(old);
        }
        core.set_avatar(&ChatId::new(id.0), None);
    }
    core.emit(BackendEvent::Toast {
        message: "Profile photo removed".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

fn status_toast(core: &Core, message: impl Into<String>, is_error: bool) {
    core.emit(BackendEvent::Toast {
        message: message.into(),
        is_error,
    });
}

fn status_group_rank(group: &StatusAuthorGroup) -> u8 {
    if group.is_own {
        0
    } else if group.muted {
        3
    } else if group.unviewed_count > 0 {
        1
    } else {
        2
    }
}

pub fn load_statuses(core: &Core) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let Some(items) = core.checked(core.store.list_active_statuses(since)) else {
        return;
    };
    let muted: HashSet<UserId> = core
        .checked(core.store.list_muted_status_users())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let own = core.own();
    let own_id = own.id();
    let own_user = (!own_id.is_empty()).then(|| UserId::new(core.canonical_str(&own_id)));
    let mut grouped: Vec<StatusAuthorGroup> = Vec::new();
    for mut item in items {
        let raw_author = item.author.0.clone();
        let author = if item.outgoing || own.is(&raw_author) {
            own_user
                .as_ref()
                .map(|user| user.0.clone())
                .unwrap_or_else(|| core.canonical_str(&raw_author))
        } else {
            core.canonical_str(&raw_author)
        };
        item.author = UserId::new(author.clone());
        if let Some(group) = grouped.iter_mut().find(|group| group.author.0 == author) {
            group.items.push(item);
        } else {
            grouped.push(StatusAuthorGroup {
                author: UserId::new(author),
                author_name: String::new(),
                avatar_path: None,
                is_own: false,
                muted: false,
                items: vec![item],
                latest_timestamp: 0,
                unviewed_count: 0,
            });
        }
    }
    for group in &mut grouped {
        group.items.sort_by(|a, b| {
            a.timestamp
                .cmp(&b.timestamp)
                .then_with(|| a.id.cmp(&b.id))
        });
        group.latest_timestamp = group
            .items
            .iter()
            .map(|item| item.timestamp)
            .max()
            .unwrap_or(0);
        group.is_own = own_user.as_ref() == Some(&group.author)
            || own.is(group.author.as_str())
            || group.items.iter().any(|item| item.outgoing);
        group.muted = !group.is_own && muted.contains(&group.author);
        group.unviewed_count = if group.is_own {
            0
        } else {
            group.items.iter().filter(|item| !item.viewed).count()
        };
        let contact = core.contact(group.author.as_str());
        group.avatar_path = contact.as_ref().and_then(|c| c.avatar_path.clone());
        let contact_name = contact
            .as_ref()
            .map(ContactInfo::display_name)
            .filter(|name| !name.trim().is_empty());
        group.author_name = match contact_name {
            Some(name) => name,
            None if group.is_own => "You".to_owned(),
            None => group
                .items
                .last()
                .map(|item| item.author_name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| core.name_of(group.author.as_str())),
        };
    }
    grouped.sort_by(|a, b| {
        status_group_rank(a)
            .cmp(&status_group_rank(b))
            .then_with(|| b.latest_timestamp.cmp(&a.latest_timestamp))
            .then_with(|| a.author.cmp(&b.author))
    });
    core.emit(BackendEvent::StatusesLoaded(grouped));
}

pub fn status_recipients(
    own_jid: Option<&str>,
    contacts: &[String],
    audience: Option<&wa::sync_action_value::StatusPrivacyAction>,
    canonical: &dyn Fn(&str) -> String,
) -> (StatusPrivacySetting, Vec<String>) {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let normalize = |raw: &str| -> Option<String> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        let bare = parsed.to_non_ad_string();
        Some(canonical(&bare))
    };
    let listed = |action: &wa::sync_action_value::StatusPrivacyAction| -> HashSet<String> {
        let mut set = HashSet::new();
        for raw in &action.user_jid {
            if let Some(value) = normalize(raw) {
                set.insert(value);
            }
        }
        for list in &action.custom_lists {
            if list.is_selected.unwrap_or(false) {
                for raw in &list.user_jid {
                    if let Some(value) = normalize(raw) {
                        set.insert(value);
                    }
                }
            }
        }
        set
    };
    let mut privacy = StatusPrivacySetting::Contacts;
    let mut filter: Option<(bool, HashSet<String>)> = None;
    if let Some(action) = audience {
        let mode = action.mode.and_then(|value| value.as_known());
        match mode {
            Some(Mode::CONTACTS) => privacy = StatusPrivacySetting::Contacts,
            Some(Mode::ALLOW_LIST) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            Some(Mode::DENY_LIST) => {
                privacy = StatusPrivacySetting::DenyList;
                filter = Some((false, listed(action)));
            }
            Some(Mode::CLOSE_FRIENDS) | Some(Mode::CUSTOM_LIST) | Some(_) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            None => {
                if action.mode.is_some() {
                    privacy = StatusPrivacySetting::AllowList;
                    filter = Some((true, listed(action)));
                }
            }
        }
    }
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    if let Some(own) = own_jid.and_then(normalize) {
        seen.insert(own.clone());
        recipients.push(own);
    }
    for raw in contacts {
        let Some(value) = normalize(raw) else {
            continue;
        };
        let allowed = match &filter {
            Some((allow, set)) => {
                if *allow {
                    set.contains(&value)
                } else {
                    !set.contains(&value)
                }
            }
            None => true,
        };
        if allowed && seen.insert(value.clone()) {
            recipients.push(value);
        }
    }
    (privacy, recipients)
}

fn status_send_audience(core: &Core, client: &Client) -> (StatusPrivacySetting, Vec<Jid>) {
    let contacts: Vec<String> = core
        .checked(core.store.list_contacts())
        .unwrap_or_default()
        .into_iter()
        .map(|contact| contact.id.0)
        .collect();
    let own = core.own();
    let own_jid = own.pn.clone().or_else(|| {
        let id = own.id();
        (!id.is_empty()).then_some(id)
    });
    let audience = client.status().audience();
    let canonical = |raw: &str| core.canonical_str(raw);
    let (privacy, strings) =
        status_recipients(own_jid.as_deref(), &contacts, audience.as_deref(), &canonical);
    let mut recipients = Vec::new();
    for raw in strings {
        if let Some(parsed) = jid::parse(&raw)
            && !recipients.contains(&parsed)
        {
            recipients.push(parsed);
        }
    }
    (privacy, recipients)
}

fn own_status_author(core: &Core) -> (String, String) {
    let own = core.own();
    let id = core.canonical_str(&own.id());
    let wire = own
        .pn
        .clone()
        .or_else(|| own.lid.clone())
        .unwrap_or_else(|| id.clone());
    (id, wire)
}

pub async fn post_text_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    text: String,
    background_argb: u32,
    font: i32,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        status_toast(&core, "Write something for your status", true);
        return;
    }
    let Some(client) = client else {
        status_toast(&core, format!("Could not post status: {NOT_CONNECTED}"), true);
        return;
    };
    let (author, wire_author) = own_status_author(&core);
    if author.is_empty() {
        status_toast(&core, format!("Could not post status: {NOT_CONNECTED}"), true);
        return;
    }
    let (privacy, recipients) = status_send_audience(&core, &client);
    if recipients.is_empty() {
        status_toast(
            &core,
            "No recipients are available for your status. Check your status privacy settings.",
            true,
        );
        return;
    }
    let font_type = wa::message::extended_text_message::FontType::from_i32(font)
        .unwrap_or(wa::message::extended_text_message::FontType::SYSTEM);
    let options = StatusSendOptions::default().with_privacy(privacy);
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        client
            .status()
            .send_text(&text, background_argb, font_type, &recipients, options),
    )
    .await;
    let result = match result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            status_toast(&core, format!("Could not post status: {error}"), true);
            return;
        }
        Err(_) => {
            status_toast(&core, "Could not post status: timed out", true);
            return;
        }
    };
    let id = if result.message_id.as_str().is_empty() {
        super::core::new_message_id()
    } else {
        MessageId::new(result.message_id.as_str())
    };
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*result.message);
    let item = StatusItem {
        id,
        author: UserId::new(author),
        author_name: "You".to_owned(),
        wire_author: Some(wire_author),
        outgoing: true,
        timestamp: now(),
        content: StatusContent::Text {
            text,
            background_argb,
            font,
        },
        viewed: true,
        raw_proto: Some(raw.clone()),
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw)))
        .is_some()
    {
        load_statuses(&core);
        status_toast(&core, "Status posted", false);
    }
}

fn status_extension(mime: &str) -> &'static str {
    let subtype = mime
        .split(';')
        .next()
        .and_then(|value| value.split('/').nth(1))
        .unwrap_or("");
    match subtype.trim() {
        "jpeg" | "jpg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "mp4" => "mp4",
        "quicktime" => "mov",
        "3gpp" => "3gp",
        "webm" => "webm",
        _ => "bin",
    }
}

pub async fn post_media_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    path: PathBuf,
    caption: Option<String>,
) {
    let caption = caption
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let kind = crate::media::infer_outgoing_kind(&path);
    if !matches!(kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video) {
        status_toast(&core, "Choose a photo or video for your status", true);
        return;
    }
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_file() && meta.len() > 0 => meta,
        _ => {
            status_toast(&core, "Could not read that file", true);
            return;
        }
    };
    if metadata.len() > 2 * 1024 * 1024 * 1024 {
        status_toast(&core, "Status media must be smaller than 2 GB", true);
        return;
    }
    let Some(client) = client else {
        status_toast(&core, format!("Could not post status: {NOT_CONNECTED}"), true);
        return;
    };
    let (author, wire_author) = own_status_author(&core);
    if author.is_empty() {
        status_toast(&core, format!("Could not post status: {NOT_CONNECTED}"), true);
        return;
    }
    let (privacy, recipients) = status_send_audience(&core, &client);
    if recipients.is_empty() {
        status_toast(
            &core,
            "No recipients are available for your status. Check your status privacy settings.",
            true,
        );
        return;
    }
    let local_id = super::core::new_message_id();
    let is_image = kind == OutgoingMediaKind::Image;
    let (bytes, mime, width, height, thumbnail, extension) = if is_image {
        let Some(prepared) = super::outgoing::process_outgoing_image(&path, false) else {
            status_toast(&core, "Could not read that photo", true);
            return;
        };
        let (bytes, mime, extension) = if prepared.encoded.is_some() {
            (
                prepared.encoded.clone().unwrap_or_default(),
                "image/jpeg".to_owned(),
                "jpg".to_owned(),
            )
        } else {
            let bytes = match tokio::fs::read(&path).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    status_toast(&core, "Could not read that photo", true);
                    return;
                }
            };
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|ext| !ext.is_empty())
                .unwrap_or_else(|| "jpg".to_owned());
            (
                bytes,
                super::outgoing::mime_for(&path, kind).to_owned(),
                extension,
            )
        };
        (
            bytes,
            mime,
            Some(prepared.width),
            Some(prepared.height),
            Some(prepared.thumbnail),
            extension,
        )
    } else {
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(_) => {
                status_toast(&core, "Could not read that video", true);
                return;
            }
        };
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|ext| !ext.is_empty())
            .unwrap_or_else(|| "mp4".to_owned());
        let thumbnail = super::outgoing::generate_jpeg_thumbnail(
            &path,
            super::outgoing::THUMBNAIL_MAX_SIDE,
        );
        (
            bytes,
            super::outgoing::mime_for(&path, kind).to_owned(),
            None,
            None,
            thumbnail,
            extension,
        )
    };
    let cached = core.status_media_path(&local_id, &extension);
    let cached = if tokio::fs::create_dir_all(&core.media_dir).await.is_ok()
        && tokio::fs::write(&cached, &bytes).await.is_ok()
    {
        Some(cached)
    } else {
        None
    };
    let mut thumbnail_path = None;
    if let (Some(cached), Some(thumb_bytes)) = (cached.as_ref(), thumbnail.as_ref())
        && !thumb_bytes.is_empty()
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        if tokio::fs::write(&thumb_path, thumb_bytes).await.is_ok() {
            thumbnail_path = Some(thumb_path);
        }
    }
    let upload_type = if is_image {
        MediaType::Image
    } else {
        MediaType::Video
    };
    let uploaded = tokio::time::timeout(
        Duration::from_secs(180),
        client.upload(bytes.clone(), upload_type, UploadOptions::new()),
    )
    .await;
    let upload = match uploaded {
        Ok(Ok(upload)) => upload,
        Ok(Err(error)) => {
            status_toast(&core, format!("Could not upload status media: {error}"), true);
            return;
        }
        Err(_) => {
            status_toast(&core, "Could not upload status media: timed out", true);
            return;
        }
    };
    let wa_id = match whatsapp_rust::MessageId::new(local_id.as_str()) {
        Ok(id) => id,
        Err(error) => {
            status_toast(&core, format!("Could not post status: {error}"), true);
            return;
        }
    };
    let options = StatusSendOptions::default()
        .with_privacy(privacy)
        .with_message_id(wa_id);
    let thumb_bytes = thumbnail.clone().unwrap_or_default();
    let sent = if is_image {
        tokio::time::timeout(
            Duration::from_secs(90),
            client.status().send_image(
                upload,
                thumb_bytes,
                caption.as_deref(),
                &recipients,
                options,
            ),
        )
        .await
    } else {
        tokio::time::timeout(
            Duration::from_secs(90),
            client.status().send_video(
                upload,
                thumb_bytes,
                0,
                caption.as_deref(),
                &recipients,
                options,
            ),
        )
        .await
    };
    let result = match sent {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            status_toast(&core, format!("Could not post status: {error}"), true);
            return;
        }
        Err(_) => {
            status_toast(&core, "Could not post status: timed out", true);
            return;
        }
    };
    let final_id = if result.message_id.as_str().is_empty() {
        local_id
    } else {
        MessageId::new(result.message_id.as_str())
    };
    let media = MediaMeta {
        mime_type: mime,
        size_bytes: Some(bytes.len() as u64),
        width,
        height,
        local_path: cached,
        thumbnail_path,
        status: MediaStatus::Ready,
        remote_ref: None,
    };
    let content = if is_image {
        StatusContent::Image {
            media,
            caption: caption.clone(),
        }
    } else {
        StatusContent::Video {
            media,
            caption: caption.clone(),
            duration_secs: None,
        }
    };
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*result.message);
    let item = StatusItem {
        id: final_id,
        author: UserId::new(author),
        author_name: "You".to_owned(),
        wire_author: Some(wire_author),
        outgoing: true,
        timestamp: now(),
        content,
        viewed: true,
        raw_proto: Some(raw.clone()),
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw)))
        .is_some()
    {
        load_statuses(&core);
        status_toast(&core, "Status posted", false);
    }
}

fn status_media_ended(core: &Core, id: &MessageId, error: String) {
    let _ = core.checked(core.store.update_status_media(
        id,
        MediaStatus::Failed(error),
        None,
    ));
    load_statuses(core);
}

struct StatusFileWriter {
    inner: std::fs::File,
}

impl Write for StatusFileWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for StatusFileWriter {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl DownloadWriter for StatusFileWriter {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.inner.set_len(len)
    }
}

const STATUS_DOWNLOAD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

async fn fetch_status_file(
    client: &Client,
    source: &dyn Downloadable,
    path: &Path,
) -> Result<(), String> {
    let partial = path.with_extension("part");
    let file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
    let writer = StatusFileWriter { inner: file };
    let cap = STATUS_DOWNLOAD_MAX_BYTES;
    let download = tokio::time::timeout(
        Duration::from_secs(180),
        client.download_to_writer(
            source,
            writer,
            DownloadLimits::new(cap + 64 * 1024, cap),
        ),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.inner,
        Ok(Err(error)) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error.to_string());
        }
        Err(_) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err("Download timed out".to_owned());
        }
    };
    if let Err(error) = file.sync_all() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error.to_string());
    }
    drop(file);
    tokio::fs::rename(&partial, path)
        .await
        .map_err(|error| error.to_string())
}

pub async fn download_status_media(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let Some(items) = core.checked(core.store.list_active_statuses(since)) else {
        return;
    };
    let Some(item) = items.into_iter().find(|item| item.id == id) else {
        load_statuses(&core);
        return;
    };
    let Some(media) = item.content.media().cloned() else {
        return;
    };
    if media.status == MediaStatus::Ready
        && media
            .local_path
            .as_ref()
            .is_some_and(|path| path.is_file())
    {
        load_statuses(&core);
        return;
    }
    let path = media
        .local_path
        .clone()
        .filter(|path| path.is_file())
        .unwrap_or_else(|| core.status_media_path(&id, status_extension(&media.mime_type)));
    if core.checked(core.store.update_status_media(
        &id,
        MediaStatus::Downloading(0.0),
        None,
    )) != Some(true)
    {
        return;
    }
    load_statuses(&core);
    let Some(client) = client else {
        status_media_ended(&core, &id, NOT_CONNECTED.to_owned());
        return;
    };
    let Some(raw_bytes) = core.checked(core.store.get_status_raw_proto(&id)).flatten() else {
        status_media_ended(
            &core,
            &id,
            "The status media is no longer available".to_owned(),
        );
        return;
    };
    let raw = match whatsapp_rust::waproto::codec::message_decode(&raw_bytes) {
        Ok(message) => message,
        Err(_) => {
            status_media_ended(
                &core,
                &id,
                "The status media is no longer available".to_owned(),
            );
            return;
        }
    };
    let Some(source) = downloadable(&raw) else {
        status_media_ended(
            &core,
            &id,
            "The status media is no longer available".to_owned(),
        );
        return;
    };
    if let Err(error) = tokio::fs::create_dir_all(&core.media_dir).await {
        status_media_ended(&core, &id, error.to_string());
        return;
    }
    match fetch_status_file(&client, source, &path).await {
        Ok(()) => {
            let _ = core.checked(core.store.update_status_media(
                &id,
                MediaStatus::Ready,
                Some(&path),
            ));
            load_statuses(&core);
        }
        Err(error) => status_media_ended(&core, &id, error),
    }
}

pub async fn mark_status_viewed(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        load_statuses(&core);
        return;
    };
    let changed = core.checked(core.store.mark_status_viewed(&id)) == Some(true);
    if changed {
        load_statuses(&core);
    }
    if item.outgoing || item.viewed {
        return;
    }
    let Some(client) = client else {
        return;
    };
    let sender = item
        .wire_author
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(author.as_str()));
    let status_jid = Jid::status_broadcast();
    if let Err(error) = client
        .mark_as_read(&status_jid, sender.as_ref(), &[id.as_str()])
        .await
    {
        tracing::debug!(%error, "could not send status read receipt");
    }
}

pub async fn set_status_muted(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    muted: bool,
) {
    let canonical = core.canonical_str(user.as_str());
    let user = UserId::new(canonical);
    if core
        .checked(core.store.set_status_muted(&user, muted))
        .is_some()
    {
        load_statuses(&core);
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not update status mute: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let Ok(address) = jid_of(user.as_str()) else {
        status_toast(&core, "Invalid contact address", true);
        return;
    };
    match client
        .chat_actions()
        .set_user_status_mute(&address, muted)
        .await
    {
        Ok(()) => status_toast(
            &core,
            if muted {
                "Status muted"
            } else {
                "Status unmuted"
            },
            false,
        ),
        Err(error) => status_toast(&core, format!("Could not update status mute: {error}"), true),
    }
}

pub async fn react_to_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
    emoji: String,
) {
    let emoji = emoji.trim().to_owned();
    if emoji.is_empty() {
        status_toast(&core, "Choose a reaction", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not react to status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    let Some(sender) = item
        .wire_author
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(author.as_str()))
    else {
        status_toast(
            &core,
            "Could not react to status: the author is unavailable",
            true,
        );
        return;
    };
    let Ok(wa_id) = whatsapp_rust::MessageId::new(id.as_str()) else {
        status_toast(&core, "Could not react to status: invalid status id", true);
        return;
    };
    let status_jid = Jid::status_broadcast();
    let reference = match MessageRef::new(&status_jid, wa_id, Some(&sender), item.outgoing) {
        Ok(reference) => reference,
        Err(error) => {
            status_toast(
                &core,
                format!("Could not react to status: {error}"),
                true,
            );
            return;
        }
    };
    match tokio::time::timeout(
        Duration::from_secs(30),
        client.send_reaction(&reference, &emoji),
    )
    .await
    {
        Ok(Ok(_)) => status_toast(&core, format!("Reacted {emoji}"), false),
        Ok(Err(error)) => status_toast(&core, format!("Could not react to status: {error}"), true),
        Err(_) => status_toast(&core, "Could not react to status: timed out", true),
    }
}

pub async fn reply_to_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        status_toast(&core, "Write a reply first", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not reply to status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    let Some(delivery) = super::outgoing::status_reply(&core, &author, &item, text) else {
        status_toast(&core, "Could not reply to status", true);
        return;
    };
    let chat = delivery.chat.clone();
    let message_id = delivery.id.clone();
    super::outgoing::deliver(core.clone(), Some(client), delivery).await;
    if core
        .get_message(&chat, &message_id)
        .is_some_and(|message| message.receipt != ReceiptState::Failed)
    {
        status_toast(&core, "Reply sent", false);
    }
}

pub async fn delete_own_status(core: Arc<Core>, client: Option<Arc<Client>>, id: MessageId) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    if !item.outgoing {
        status_toast(&core, "You can only delete your own status", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not delete status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let (privacy, recipients) = status_send_audience(&core, &client);
    if recipients.is_empty() {
        status_toast(
            &core,
            "No recipients are available to revoke this status",
            true,
        );
        return;
    }
    let Ok(wa_id) = whatsapp_rust::MessageId::new(id.as_str()) else {
        status_toast(&core, "Could not delete status: invalid status id", true);
        return;
    };
    let options = StatusSendOptions::default().with_privacy(privacy);
    match tokio::time::timeout(
        Duration::from_secs(60),
        client.status().revoke(wa_id, &recipients, options),
    )
    .await
    {
        Ok(Ok(_)) => {
            if core.checked(core.store.delete_status(&id)) == Some(true) {
                load_statuses(&core);
                status_toast(&core, "Status deleted", false);
            }
        }
        Ok(Err(error)) => status_toast(&core, format!("Could not delete status: {error}"), true),
        Err(_) => status_toast(&core, "Could not delete status: timed out", true),
    }
}

pub fn parse_channel_invite_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const HOST_PREFIXES: [&str; 9] = [
        "https://whatsapp.com/channel/",
        "http://whatsapp.com/channel/",
        "https://www.whatsapp.com/channel/",
        "http://www.whatsapp.com/channel/",
        "https://web.whatsapp.com/channel/",
        "http://web.whatsapp.com/channel/",
        "whatsapp.com/channel/",
        "www.whatsapp.com/channel/",
        "web.whatsapp.com/channel/",
    ];
    if let Some(path) = HOST_PREFIXES
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &trimmed[prefix.len()..]))
    {
        let code = path
            .split(['?', '#'])
            .next()
            .unwrap_or(path)
            .trim_end_matches('/');
        if code.is_empty() {
            return channel_code_from_query(trimmed);
        }
        if code.contains('/') {
            return None;
        }
        return valid_channel_invite_code(code);
    }
    const HOST_ONLY: [&str; 10] = [
        "https://whatsapp.com/channel",
        "http://whatsapp.com/channel",
        "https://www.whatsapp.com/channel",
        "http://www.whatsapp.com/channel",
        "https://web.whatsapp.com/channel",
        "http://web.whatsapp.com/channel",
        "whatsapp.com/channel",
        "www.whatsapp.com/channel",
        "web.whatsapp.com/channel",
        "whatsapp://channel",
    ];
    if HOST_ONLY
        .iter()
        .any(|host| lower == *host || lower.starts_with(&format!("{host}?")))
    {
        return channel_code_from_query(trimmed);
    }
    if trimmed.contains("://") || trimmed.contains('?') || trimmed.contains('#') {
        return None;
    }
    if trimmed.contains('/') {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.contains('/') {
            return None;
        }
        return valid_channel_invite_code(stripped);
    }
    valid_channel_invite_code(trimmed)
}

fn channel_code_from_query(input: &str) -> Option<String> {
    let query = input.split('?').nth(1)?;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("code=") {
            let value = value.split('#').next().unwrap_or(value);
            if let Some(code) = valid_channel_invite_code(value.trim_end_matches('/')) {
                return Some(code);
            }
        }
    }
    None
}

fn valid_channel_invite_code(code: &str) -> Option<String> {
    let code = code.trim();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| code.to_owned())
}

fn channel_jid(channel: &ChatId) -> Result<Jid, String> {
    let jid = jid_of(channel.as_str())?;
    if !jid.is_newsletter() {
        return Err("Invalid channel address".to_owned());
    }
    Ok(jid.to_non_ad())
}

fn channel_role(role: Option<&NewsletterRole>) -> ChannelRole {
    match role {
        Some(NewsletterRole::Owner) => ChannelRole::Owner,
        Some(NewsletterRole::Admin) => ChannelRole::Admin,
        Some(NewsletterRole::Guest) => ChannelRole::Guest,
        _ => ChannelRole::Subscriber,
    }
}

pub fn map_channel_summary(metadata: &NewsletterMetadata) -> ChannelSummary {
    ChannelSummary {
        id: ChatId::new(metadata.jid.to_non_ad_string()),
        name: metadata.name.clone(),
        description: metadata.description.clone(),
        invite_code: metadata.invite_code.clone(),
        subscriber_count: metadata.subscriber_count,
        verified: matches!(&metadata.verification, NewsletterVerification::Verified),
        muted: metadata.muted.unwrap_or(false),
        role: channel_role(metadata.role.as_ref()),
        avatar_path: None,
        preview_text: None,
        last_post_at: None,
    }
}

fn media_type_name(media_type: Option<&NewsletterMediaType>, fallback: &str) -> String {
    match media_type {
        Some(NewsletterMediaType::OnePSticker) => "1p_sticker".to_owned(),
        Some(NewsletterMediaType::Audio) => "audio".to_owned(),
        Some(NewsletterMediaType::AvatarSticker) => "avatar_sticker".to_owned(),
        Some(NewsletterMediaType::CatalogLink) => "cataloglink".to_owned(),
        Some(NewsletterMediaType::Collection) => "collection".to_owned(),
        Some(NewsletterMediaType::Document) => "document".to_owned(),
        Some(NewsletterMediaType::GenAiSticker) => "genai_sticker".to_owned(),
        Some(NewsletterMediaType::Gif) => "gif".to_owned(),
        Some(NewsletterMediaType::Image) => "image".to_owned(),
        Some(NewsletterMediaType::MotionPhoto) => "motion_photo".to_owned(),
        Some(NewsletterMediaType::MotionVideo) => "motion_video".to_owned(),
        Some(NewsletterMediaType::ProductLink) => "productlink".to_owned(),
        Some(NewsletterMediaType::Ptt) => "ptt".to_owned(),
        Some(NewsletterMediaType::Ptv) => "ptv".to_owned(),
        Some(NewsletterMediaType::Sticker) => "sticker".to_owned(),
        Some(NewsletterMediaType::StickerPack) => "sticker_pack".to_owned(),
        Some(NewsletterMediaType::Url) => "url".to_owned(),
        Some(NewsletterMediaType::UserCreatedSticker) => "user_created_sticker".to_owned(),
        Some(NewsletterMediaType::Vcard) => "vcard".to_owned(),
        Some(NewsletterMediaType::Video) => "video".to_owned(),
        Some(NewsletterMediaType::Other(value)) => value.clone(),
        _ => fallback.to_owned(),
    }
}

fn poll_post_kind(
    message: &wa::Message,
    votes: &[whatsapp_rust::NewsletterPollVote],
    addon: Option<&NewsletterMyAddOns>,
) -> Option<ChannelPostKind> {
    let MessageKind::Poll {
        question, options, ..
    } = super::convert::kind_of(message)?
    else {
        return None;
    };
    let names: Vec<String> = options.into_iter().map(|option| option.name).collect();
    let my_hashes: Vec<[u8; 32]> = addon
        .and_then(|addon| addon.poll_vote.as_ref())
        .map(|vote| vote.option_hashes.clone())
        .unwrap_or_default();
    let my_votes: Vec<String> = names
        .iter()
        .filter(|name| {
            let hash = compute_option_hash(name.as_str());
            my_hashes.contains(&hash)
        })
        .cloned()
        .collect();
    let options = names
        .iter()
        .map(|name| {
            let hash = compute_option_hash(name.as_str());
            let vote_count = votes
                .iter()
                .find(|vote| vote.option_hash == hash)
                .map_or(0, |vote| vote.count);
            ChannelPollOption {
                name: name.clone(),
                vote_count,
            }
        })
        .collect();
    Some(ChannelPostKind::Poll {
        question,
        options,
        my_votes,
    })
}

fn channel_post_kind(
    message: &NewsletterMessage,
    revoked: bool,
    addon: Option<&NewsletterMyAddOns>,
) -> ChannelPostKind {
    if revoked {
        return ChannelPostKind::Revoked;
    }
    if message.message_type == NewsletterMessageType::Poll
        && let Some(message_body) = message.message.as_ref()
        && let Some(kind) = poll_post_kind(message_body, &message.votes, addon)
    {
        return kind;
    }
    let Some(body) = message.message.as_ref() else {
        if message.media_type.is_some() {
            return ChannelPostKind::Media {
                media_type: media_type_name(message.media_type.as_ref(), "media"),
                caption: None,
            };
        }
        return ChannelPostKind::Text(String::new());
    };
    match super::convert::kind_of(body) {
        Some(MessageKind::Poll { .. }) => {
            poll_post_kind(body, &message.votes, addon).unwrap_or(ChannelPostKind::Revoked)
        }
        Some(MessageKind::Image { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "image"),
            caption,
        },
        Some(MessageKind::Video { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "video"),
            caption,
        },
        Some(MessageKind::Document { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "document"),
            caption,
        },
        Some(MessageKind::Audio { .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "audio"),
            caption: None,
        },
        Some(MessageKind::Sticker { .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "sticker"),
            caption: None,
        },
        Some(MessageKind::Text(text)) => ChannelPostKind::Text(text),
        Some(other) if message.media_type.is_some() => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "media"),
            caption: other.searchable_text(),
        },
        Some(other) => ChannelPostKind::Text(other.preview()),
        None => ChannelPostKind::Text(String::new()),
    }
}

pub fn map_channel_post(
    message: &NewsletterMessage,
    addon: Option<&NewsletterMyAddOns>,
) -> ChannelPost {
    let revoked = matches!(
        &message.edit,
        EditAttribute::AdminRevoke | EditAttribute::SenderRevoke
    );
    let reactions = message
        .reactions
        .iter()
        .map(|reaction| ChannelReactionCount {
            emoji: reaction.code.clone(),
            count: reaction.count,
        })
        .collect();
    let my_reaction = addon
        .and_then(|addon| addon.reaction.as_ref())
        .map(|reaction| reaction.code.clone())
        .filter(|code| !code.is_empty());
    let timestamp = i64::try_from(message.original_timestamp.unwrap_or(message.timestamp))
        .unwrap_or(i64::MAX);
    ChannelPost {
        server_id: message.server_id,
        message_id: message
            .message_id
            .as_ref()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default(),
        timestamp,
        views_count: message.views_count.unwrap_or(0),
        kind: channel_post_kind(message, revoked, addon),
        reactions,
        my_reaction,
        edited: matches!(&message.edit, EditAttribute::AdminEdit),
    }
}

pub fn map_channel_posts(
    messages: &[NewsletterMessage],
    addons: &[NewsletterMyAddOns],
) -> Vec<ChannelPost> {
    let mut posts: Vec<ChannelPost> = messages
        .iter()
        .map(|message| {
            let addon = addons
                .iter()
                .find(|addon| addon.server_id == message.server_id);
            map_channel_post(message, addon)
        })
        .collect();
    posts.sort_by_key(|post| (post.timestamp, post.server_id));
    posts
}

fn option_hash_hex(hash: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in hash {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn channel_live_placeholder(
    update: &whatsapp_rust::types::events::NewsletterLiveUpdateMessage,
) -> ChannelPost {
    let reactions = update
        .reactions
        .iter()
        .map(|reaction| ChannelReactionCount {
            emoji: reaction.code.clone(),
            count: reaction.count,
        })
        .collect();
    let kind = if update.votes.is_empty() {
        ChannelPostKind::Text(String::new())
    } else {
        ChannelPostKind::Poll {
            question: String::new(),
            options: update
                .votes
                .iter()
                .map(|vote| ChannelPollOption {
                    name: option_hash_hex(&vote.option_hash),
                    vote_count: vote.count,
                })
                .collect(),
            my_votes: Vec::new(),
        }
    };
    ChannelPost {
        server_id: update.server_id,
        message_id: String::new(),
        timestamp: 0,
        views_count: 0,
        kind,
        reactions,
        my_reaction: None,
        edited: false,
    }
}

pub fn apply_channel_live_update(
    cached: &mut [ChannelPost],
    messages: &[whatsapp_rust::types::events::NewsletterLiveUpdateMessage],
) -> Vec<ChannelPost> {
    let mut updated = Vec::new();
    for update in messages {
        let Some(post) = cached
            .iter_mut()
            .find(|post| post.server_id == update.server_id)
        else {
            updated.push(channel_live_placeholder(update));
            continue;
        };
        post.reactions = update
            .reactions
            .iter()
            .map(|reaction| ChannelReactionCount {
                emoji: reaction.code.clone(),
                count: reaction.count,
            })
            .collect();
        if let ChannelPostKind::Poll {
            question,
            options,
            my_votes,
        } = &post.kind
        {
            let next_options = options
                .iter()
                .map(|option| {
                    let hash = compute_option_hash(&option.name);
                    let vote_count = update
                        .votes
                        .iter()
                        .find(|vote| vote.option_hash == hash)
                        .map_or(0, |vote| vote.count);
                    ChannelPollOption {
                        name: option.name.clone(),
                        vote_count,
                    }
                })
                .collect();
            post.kind = ChannelPostKind::Poll {
                question: question.clone(),
                options: next_options,
                my_votes: my_votes.clone(),
            };
        }
        updated.push(post.clone());
    }
    updated
}

async fn fetch_channel_posts(
    client: &Client,
    jid: &Jid,
    count: u32,
    before: Option<u64>,
) -> Result<Vec<ChannelPost>, String> {
    let messages = client
        .newsletter()
        .get_messages(jid, count, before)
        .await
        .map_err(|error| error.to_string())?;
    let addons = match client.newsletter().get_my_addons(jid, count.max(100)).await {
        Ok(addons) => addons,
        Err(error) => {
            tracing::debug!(%error, "could not load channel add-ons");
            Vec::new()
        }
    };
    Ok(map_channel_posts(&messages, &addons))
}

async fn reload_channel_posts(
    core: &Core,
    client: &Client,
    channel: &ChatId,
    jid: &Jid,
) {
    match fetch_channel_posts(client, jid, CHANNEL_PAGE_SIZE as u32, None).await {
        Ok(posts) => {
            core.set_channel_posts(channel, posts.clone());
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel: channel.clone(),
                posts,
                append_older: false,
            });
        }
        Err(error) => tracing::warn!(%error, "could not reload channel posts"),
    }
}

async fn refresh_channel_live(core: &Core, client: &Client, channel: &ChatId, jid: &Jid) {
    match fetch_channel_posts(client, jid, CHANNEL_PAGE_SIZE as u32, None).await {
        Ok(posts) => {
            core.merge_channel_posts(channel, posts.clone());
            core.emit(BackendEvent::ChannelLiveUpdated {
                channel: channel.clone(),
                posts,
            });
        }
        Err(error) => tracing::debug!(%error, "could not refresh channel counters"),
    }
}

pub async fn load_channels(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "load channels") else {
        let cached = core.channels();
        core.emit(BackendEvent::ChannelsLoaded(cached));
        return;
    };
    match client.newsletter().list_subscribed().await {
        Ok(metadata) => {
            let channels: Vec<ChannelSummary> =
                metadata.iter().map(map_channel_summary).collect();
            core.set_channels(channels.clone());
            core.emit(BackendEvent::ChannelsLoaded(channels));
        }
        Err(error) => {
            core.error(None, format!("Could not load channels: {error}"));
            let cached = core.channels();
            core.emit(BackendEvent::ChannelsLoaded(cached));
        }
    }
}

pub async fn load_channel_posts(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    before_server_id: Option<u64>,
) {
    let append_older = before_server_id.is_some();
    let Some(client) = online_client(&core, client, "load channel posts") else {
        core.emit(BackendEvent::ChannelPostsLoaded {
            channel,
            posts: Vec::new(),
            append_older,
        });
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel.clone()), error);
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts: Vec::new(),
                append_older,
            });
            return;
        }
    };
    match fetch_channel_posts(&client, &jid, CHANNEL_PAGE_SIZE as u32, before_server_id).await {
        Ok(posts) => {
            if append_older {
                core.merge_channel_posts(&channel, posts.clone());
            } else {
                core.set_channel_posts(&channel, posts.clone());
            }
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts,
                append_older,
            });
        }
        Err(error) => {
            core.error(
                Some(channel.clone()),
                format!("Could not load channel posts: {error}"),
            );
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts: Vec::new(),
                append_older,
            });
        }
    }
}

pub async fn subscribe_channel_live(
    _core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
) {
    let Some(client) = client.filter(|client| client.is_socket_connected()) else {
        tracing::debug!(%channel, "skipping channel live subscription while offline");
        return;
    };
    let Ok(jid) = channel_jid(&channel) else {
        return;
    };
    match client.newsletter().subscribe_live_updates(&jid).await {
        Ok(duration) => {
            tracing::debug!(%channel, duration, "subscribed to channel live updates");
        }
        Err(error) => {
            tracing::debug!(%channel, %error, "could not subscribe to channel live updates");
        }
    }
}

pub async fn join_channel_by_invite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    invite: String,
) {
    let Some(code) = parse_channel_invite_code(&invite) else {
        core.error(None, "Enter a valid WhatsApp channel invite link or code");
        return;
    };
    let Some(client) = online_client(&core, client, "follow the channel") else {
        return;
    };
    let metadata = match client.newsletter().get_metadata_by_invite(&code).await {
        Ok(metadata) => metadata,
        Err(error) => {
            core.error(None, format!("Could not follow the channel: {error}"));
            return;
        }
    };
    match client.newsletter().join(&metadata.jid).await {
        Ok(joined) => {
            let name = joined.name.trim();
            core.emit(BackendEvent::Toast {
                message: if name.is_empty() {
                    "Following channel".to_owned()
                } else {
                    format!("Following {name}")
                },
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(None, format!("Could not follow the channel: {error}")),
    }
}

pub async fn leave_channel(core: Arc<Core>, client: Option<Arc<Client>>, channel: ChatId) {
    let Some(client) = online_client(&core, client, "unfollow the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().leave(&jid).await {
        Ok(()) => {
            core.remove_channel_posts(&channel);
            core.emit(BackendEvent::Toast {
                message: "Unfollowed channel".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not unfollow the channel: {error}"),
        ),
    }
}

pub async fn set_channel_muted(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    muted: bool,
) {
    let Some(client) = online_client(&core, client, "update channel mute") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().set_admin_mute(&jid, muted).await {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: if muted {
                    "Channel muted".to_owned()
                } else {
                    "Channel unmuted".to_owned()
                },
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not update channel mute: {error}"),
        ),
    }
}

pub async fn react_to_channel_post(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
    emoji: String,
) {
    let Some(client) = online_client(&core, client, "react to the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    if let Err(error) = client
        .newsletter()
        .send_reaction_raw(&jid, server_id, &emoji)
        .await
    {
        core.error(
            Some(channel),
            format!("Could not react to the post: {error}"),
        );
        return;
    }
    refresh_channel_live(&core, &client, &channel, &jid).await;
}

pub async fn vote_channel_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
    option_names: Vec<String>,
) {
    let Some(client) = online_client(&core, client, "vote in the poll") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let mut seen = HashSet::new();
    let mut hashes = Vec::new();
    for name in option_names {
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        hashes.push(compute_option_hash(&name));
    }
    if let Err(error) = client
        .newsletter()
        .send_poll_vote_raw(&jid, server_id, &hashes)
        .await
    {
        core.error(Some(channel), format!("Could not vote in the poll: {error}"));
        return;
    }
    refresh_channel_live(&core, &client, &channel, &jid).await;
}

pub async fn create_channel(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    name: String,
    description: Option<String>,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a channel name");
        return;
    }
    let Some(client) = online_client(&core, client, "create the channel") else {
        return;
    };
    let description = description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match client.newsletter().create(&name, description).await {
        Ok(metadata) => {
            core.emit(BackendEvent::Toast {
                message: format!("Created channel {}", metadata.name.trim()),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(None, format!("Could not create the channel: {error}")),
    }
}

pub async fn update_channel(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    name: Option<String>,
    description: Option<String>,
) {
    let Some(client) = online_client(&core, client, "update the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let name = name.map(|name| name.trim().to_owned());
    if let Some(name) = &name
        && name.is_empty()
    {
        core.error(Some(channel), "Enter a channel name");
        return;
    }
    let description = description.map(|description| description.trim().to_owned());
    match client
        .newsletter()
        .update(&jid, name.as_deref(), description.as_deref())
        .await
    {
        Ok(_) => {
            core.emit(BackendEvent::Toast {
                message: "Channel updated".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not update the channel: {error}"),
        ),
    }
}

pub async fn delete_channel(core: Arc<Core>, client: Option<Arc<Client>>, channel: ChatId) {
    let Some(client) = online_client(&core, client, "delete the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().delete(&jid).await {
        Ok(()) => {
            core.remove_channel_posts(&channel);
            core.emit(BackendEvent::Toast {
                message: "Channel deleted".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not delete the channel: {error}"),
        ),
    }
}

pub async fn send_channel_text(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        core.error(Some(channel), "Write a post first");
        return;
    }
    let Some(client) = online_client(&core, client, "publish the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    if let Err(error) = client.send_message(&jid, wa::Message::text(text)).await {
        core.error(
            Some(channel),
            format!("Could not publish the post: {error}"),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post published".to_owned(),
        is_error: false,
    });
}

pub async fn send_channel_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    question: String,
    options: Vec<String>,
    max_selections: u32,
) {
    let question = question.trim().to_owned();
    if question.is_empty() {
        core.error(Some(channel), "Enter a question for the poll");
        return;
    }
    let options: Vec<String> = options
        .into_iter()
        .map(|option| option.trim().to_owned())
        .filter(|option| !option.is_empty())
        .collect();
    if options.len() < 2 {
        core.error(Some(channel), "Add at least two options");
        return;
    }
    if options.len() > 12 {
        core.error(Some(channel), "Add at most 12 options");
        return;
    }
    let Some(client) = online_client(&core, client, "publish the poll") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let selectable_count = if max_selections == 1 { 1 } else { 0 };
    if let Err(error) = client
        .newsletter()
        .send_poll(&jid, &question, &options, selectable_count)
        .await
    {
        core.error(
            Some(channel),
            format!("Could not publish the poll: {error}"),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Poll published".to_owned(),
        is_error: false,
    });
}

pub async fn revoke_channel_post(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
) {
    let Some(client) = online_client(&core, client, "delete the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let mut message_id = core
        .channel_posts(&channel)
        .into_iter()
        .find(|post| post.server_id == server_id)
        .map(|post| post.message_id)
        .filter(|id| !id.is_empty());
    if message_id.is_none() {
        match client
            .newsletter()
            .get_messages(&jid, CHANNEL_PAGE_SIZE as u32, None)
            .await
        {
            Ok(messages) => {
                message_id = messages
                    .into_iter()
                    .find(|message| message.server_id == server_id)
                    .and_then(|message| message.message_id)
                    .map(|id| id.as_str().to_owned())
                    .filter(|id| !id.is_empty());
            }
            Err(error) => {
                core.error(
                    Some(channel),
                    format!("Could not delete the post: {error}"),
                );
                return;
            }
        }
    }
    let Some(message_id) = message_id else {
        core.error(Some(channel), "Could not find that post");
        return;
    };
    if let Err(error) = client
        .newsletter()
        .revoke_message_raw(&jid, message_id)
        .await
    {
        core.error(
            Some(channel),
            format!("Could not delete the post: {error}"),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post deleted".to_owned(),
        is_error: false,
    });
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::storage::{ChatStore, SqliteChatStore};

    fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = crate::bridge::channel(None);
        let core = Arc::new(Core::new(
            store.clone(),
            worker.sink(),
            std::env::temp_dir().join("whatsapp-rune-profile-tests"),
        ));
        core.set_own(jid::parse("15550000000@s.whatsapp.net").as_ref(), None);
        (core, store, app)
    }

    #[tokio::test]
    async fn load_own_profile_offline_uses_local_contact_and_own_id() {
        let (core, store, app) = core_with_store();
        let id = UserId::new("15550000000@s.whatsapp.net");
        let avatar = PathBuf::from("/tmp/profile.jpg");
        store
            .upsert_contact(&ContactInfo {
                id: id.clone(),
                name: Some("Local Name".into()),
                push_name: Some("Push Name".into()),
                phone: Some("15550000000".into()),
                about: Some("Local about".into()),
                avatar_path: Some(avatar.clone()),
            })
            .unwrap();
        core.set_own_status_meta(OwnStatusMeta {
            emoji: Some("✨".into()),
            expires_at: Some(now() + 600),
        });
        load_own_profile(core.clone(), None).await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        let profile = events
            .iter()
            .find_map(|event| match event {
                BackendEvent::OwnProfileLoaded(profile) => Some(profile.clone()),
                _ => None,
            })
            .expect("profile loaded");
        assert_eq!(profile.user_id, Some(id));
        assert_eq!(profile.push_name, "Push Name");
        assert_eq!(profile.about.as_deref(), Some("Local about"));
        assert_eq!(profile.about_emoji.as_deref(), Some("✨"));
        assert!(profile.about_expires_at.is_some());
        assert_eq!(profile.username, None);
        assert_eq!(profile.phone.as_deref(), Some("15550000000"));
        assert_eq!(profile.avatar_path, Some(avatar));
    }

    #[test]
    fn own_contact_updates_persist_push_name_and_about() {
        let (core, store, app) = core_with_store();
        let id = UserId::new("15550000000@s.whatsapp.net");
        apply_own_push_name(&core, &id, "Alex Rivera");
        apply_own_about(&core, &id, Some("Building calm software"));
        let contact = store.get_contact(&id).unwrap().unwrap();
        assert_eq!(contact.push_name.as_deref(), Some("Alex Rivera"));
        assert_eq!(contact.about.as_deref(), Some("Building calm software"));
        assert_eq!(contact.phone.as_deref(), Some("15550000000"));
        apply_own_about(&core, &id, None);
        let cleared = store.get_contact(&id).unwrap().unwrap();
        assert_eq!(cleared.about, None);
        assert_eq!(cleared.push_name.as_deref(), Some("Alex Rivera"));
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, BackendEvent::ContactInfoLoaded(_)))
                .count(),
            3
        );
        let profile = own_profile_from_state(&core, None);
        assert_eq!(profile.push_name, "Alex Rivera");
        assert_eq!(profile.about, None);
    }

    #[tokio::test]
    async fn own_profile_mutations_guard_offline_and_validate_inputs() {
        let (core, store, app) = core_with_store();
        let path = std::env::temp_dir().join("wa-profile-offline.png");
        set_own_push_name(core.clone(), None, "New Name".into()).await;
        set_own_text_status(core.clone(), None, "Status".into(), Some("✨".into()), Some(86_400)).await;
        clear_own_text_status(core.clone(), None).await;
        set_own_profile_picture(core.clone(), None, path).await;
        remove_own_profile_picture(core.clone(), None).await;
        set_own_push_name(core.clone(), None, "   ".into()).await;
        set_own_text_status(core.clone(), None, "  ".into(), Some("  ".into()), None).await;
        set_own_text_status(core.clone(), None, "Hi".into(), None, Some(0)).await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        let errors: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                BackendEvent::Error { message, .. } => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 8);
        assert!(
            errors[0].contains("Could not change your display name")
                && errors[0].contains("Not connected")
        );
        assert!(
            errors[1].contains("Could not update your status")
                && errors[1].contains("Not connected")
        );
        assert!(
            errors[2].contains("Could not clear your status")
                && errors[2].contains("Not connected")
        );
        assert!(
            errors[3].contains("Could not change your profile photo")
                && errors[3].contains("Not connected")
        );
        assert!(
            errors[4].contains("Could not remove your profile photo")
                && errors[4].contains("Not connected")
        );
        assert!(errors[5].contains("Enter a display name"));
        assert!(errors[6].contains("Add some text or an emoji"));
        assert!(errors[7].contains("Status duration must be at least one second"));
        assert!(events
            .iter()
            .all(|event| !matches!(event, BackendEvent::Toast { .. })));
        assert!(events
            .iter()
            .all(|event| !matches!(event, BackendEvent::OwnProfileLoaded(_))));
        assert!(store.list_contacts().unwrap().is_empty());
    }
}

#[cfg(test)]
mod progress_tests {
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::bridge;
    use crate::storage::SqliteChatStore;

    #[test]
    fn progress_writer_persists_bytes_and_emits_throttled_monotonic_progress() {
        let (app, worker) = bridge::channel(None);
        let core = Arc::new(Core::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            worker.sink(),
            std::env::temp_dir(),
        ));
        let path = std::env::temp_dir().join(format!("wr-progress-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let chat = ChatId::new("c");
        let id = MessageId::new("m");
        let mut writer = ProgressWriter {
            inner: std::fs::File::create(&path).unwrap(),
            core,
            chat: chat.clone(),
            id: id.clone(),
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                size_bytes: Some(10_000),
                status: MediaStatus::Downloading(0.0),
                ..MediaMeta::default()
            },
            total: 10_000,
            written: 0,
            last_emitted_at: Instant::now() - Duration::from_millis(100),
            last_emitted_pct: 0.0,
        };
        let chunks = [
            vec![1u8; 300],
            vec![2u8; 100],
            vec![3u8; 200],
            vec![4u8; 100],
        ];
        writer.write_all(&chunks[0]).unwrap();
        writer.write_all(&chunks[1]).unwrap();
        std::thread::sleep(Duration::from_millis(70));
        writer.write_all(&chunks[2]).unwrap();
        writer.write_all(&chunks[3]).unwrap();
        writer.flush().unwrap();
        let contents = std::fs::read(&path).unwrap();
        let expected: Vec<u8> = chunks.concat();
        assert_eq!(contents, expected);
        writer.truncate(0).unwrap();
        let position = writer.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(position, 0);
        drop(writer);
        std::fs::remove_file(&path).unwrap();

        let mut events = Vec::new();
        app.drain_events(&mut events);
        let progress: Vec<f32> = events
            .iter()
            .filter_map(|event| match event {
                BackendEvent::MediaUpdated {
                    chat: event_chat,
                    message_id,
                    media,
                } if event_chat == &chat && message_id == &id => match &media.status {
                    MediaStatus::Downloading(pct) => Some(*pct),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(progress.len(), 2);
        assert!((progress[0] - 0.03).abs() < 1e-6);
        assert!((progress[1] - 0.06).abs() < 1e-6);
        assert!(progress.windows(2).all(|pair| pair[1] > pair[0]));
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use whatsapp_rust::waproto::protobuf::MessageField;

    #[test]
    fn patch_media_direct_path_updates_every_downloadable_message_kind() {
        let mut image = wa::message::ImageMessage::default();
        image.direct_path = Some("/old".into());
        image.url = Some("https://old".into());
        image.static_url = Some("https://static".into());
        image.media_key = Some(vec![7; 32]);
        image.file_sha256 = Some(vec![3; 32]);
        image.file_length = Some(42);
        let mut message = wa::Message::default();
        message.image_message = MessageField::some(image);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let image = message.image_message.as_option().unwrap();
        assert_eq!(image.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(image.url, None);
        assert_eq!(image.static_url, None);
        assert_eq!(image.media_key.as_deref(), Some(&[7u8; 32][..]));
        assert_eq!(image.file_length, Some(42));

        let mut video = wa::message::VideoMessage::default();
        video.direct_path = Some("/old".into());
        video.url = Some("https://old".into());
        video.static_url = Some("https://static".into());
        let mut message = wa::Message::default();
        message.video_message = MessageField::some(video);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let video = message.video_message.as_option().unwrap();
        assert_eq!(video.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(video.url, None);
        assert_eq!(video.static_url, None);

        let mut ptv = wa::message::VideoMessage::default();
        ptv.direct_path = Some("/old".into());
        ptv.url = Some("https://old".into());
        ptv.static_url = Some("https://static".into());
        let mut message = wa::Message::default();
        message.ptv_message = MessageField::some(ptv);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let ptv = message.ptv_message.as_option().unwrap();
        assert_eq!(ptv.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(ptv.url, None);
        assert_eq!(ptv.static_url, None);

        let mut audio = wa::message::AudioMessage::default();
        audio.direct_path = Some("/old".into());
        audio.url = Some("https://old".into());
        let mut message = wa::Message::default();
        message.audio_message = MessageField::some(audio);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let audio = message.audio_message.as_option().unwrap();
        assert_eq!(audio.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(audio.url, None);

        let mut document = wa::message::DocumentMessage::default();
        document.direct_path = Some("/old".into());
        document.url = Some("https://old".into());
        let mut message = wa::Message::default();
        message.document_message = MessageField::some(document);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let document = message.document_message.as_option().unwrap();
        assert_eq!(document.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(document.url, None);

        let mut sticker = wa::message::StickerMessage::default();
        sticker.direct_path = Some("/old".into());
        sticker.url = Some("https://old".into());
        let mut message = wa::Message::default();
        message.sticker_message = MessageField::some(sticker);
        assert!(patch_media_direct_path(&mut message, "/fresh"));
        let sticker = message.sticker_message.as_option().unwrap();
        assert_eq!(sticker.direct_path.as_deref(), Some("/fresh"));
        assert_eq!(sticker.url, None);

        let mut text = wa::Message::text("no media");
        assert!(!patch_media_direct_path(&mut text, "/fresh"));
    }

    #[test]
    fn reupload_params_skip_stale_ciphertext_hash_and_keep_plaintext_integrity() {
        let mut image = wa::message::ImageMessage::default();
        image.direct_path = Some("/old".into());
        image.media_key = Some(vec![9; 32]);
        image.file_sha256 = Some(vec![4; 32]);
        image.file_enc_sha256 = Some(vec![8; 32]);
        image.file_length = Some(123);
        let mut message = wa::Message::default();
        message.image_message = MessageField::some(image);
        let source = downloadable(&message).unwrap();
        let params =
            reupload_download_params(source, "/fresh".into(), &[9; 32]).unwrap();
        assert_eq!(params.direct_path(), Some("/fresh"));
        assert_eq!(params.media_key(), Some(&[9u8; 32][..]));
        assert_eq!(params.file_sha256(), Some(&[4u8; 32][..]));
        assert_eq!(params.file_length(), Some(123));
        assert!(!params.requires_encrypted_hash());

        let mut incomplete = wa::message::ImageMessage::default();
        incomplete.media_key = Some(vec![9; 32]);
        incomplete.file_length = Some(123);
        let mut message = wa::Message::default();
        message.image_message = MessageField::some(incomplete);
        let source = downloadable(&message).unwrap();
        assert!(reupload_download_params(source, "/fresh".into(), &[9; 32]).is_err());
    }

    fn placeholder(chat: &ChatId, id: &str) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: chat.clone(),
            sender_id: UserId::new("15551230001@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_123,
            kind: MessageKind::Unavailable,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Pending,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    #[test]
    fn placeholder_info_preserves_route_sender_and_timestamp() {
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            worker.sink(),
            std::env::temp_dir(),
        );
        let group = ChatId::new("120363000000000001@g.us");
        let wire = "203040904720543@lid";
        let id = MessageId::new("placeholder-1");
        let message = placeholder(&group, "placeholder-1");
        core.remember_wire_sender(&group, &id, &jid::parse(wire).unwrap());

        let info = placeholder_message_info(&core, &group, &message).unwrap();
        assert_eq!(info.id.as_str(), "placeholder-1");
        assert_eq!(info.source.chat.to_non_ad_string(), group.as_str());
        assert_eq!(info.source.sender.to_non_ad_string(), wire);
        assert!(info.source.is_group);
        assert!(!info.source.is_from_me);
        assert_eq!(info.timestamp.as_secs(), 1_700_000_123);
        assert_eq!(info.push_name.as_str(), "Ana");

        let direct_chat = ChatId::new("15550001111@s.whatsapp.net");
        let mut direct_message = placeholder(&direct_chat, "placeholder-2");
        direct_message.outgoing = true;
        let info = placeholder_message_info(&core, &direct_chat, &direct_message).unwrap();
        assert!(!info.source.is_group);
        assert!(info.source.is_from_me);
        assert_eq!(
            info.source.chat.to_non_ad_string(),
            "15550001111@s.whatsapp.net"
        );
    }

    #[tokio::test]
    async fn retry_placeholder_reports_offline_only_for_placeholders() {
        let (app, worker) = bridge::channel(None);
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let core = Arc::new(Core::new(
            store.clone(),
            worker.sink(),
            std::env::temp_dir(),
        ));
        let chat = ChatId::new("15551230001@s.whatsapp.net");
        store.upsert_chat(&core.blank_chat(&chat)).unwrap();
        let mut text_message = placeholder(&chat, "text-1");
        text_message.kind = MessageKind::Text("hi".into());
        store
            .upsert_messages(&[
                placeholder(&chat, "placeholder-1"),
                text_message,
            ])
            .unwrap();

        retry_placeholder(
            core.clone(),
            None,
            chat.clone(),
            MessageId::new("placeholder-1"),
        )
        .await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not request this message again")
                    && message.contains("Not connected to WhatsApp")
        )));

        retry_placeholder(
            core.clone(),
            None,
            chat.clone(),
            MessageId::new("text-1"),
        )
        .await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.is_empty());
    }

    #[test]
    fn admin_revoke_target_uses_original_wire_sender_and_not_from_me() {
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            worker.sink(),
            std::env::temp_dir(),
        );
        let group = ChatId::new("120363000000000001@g.us");
        let id = MessageId::new("m1");
        let wire = "203040904720543:4@lid";
        let incoming = placeholder(&group, "m1");
        core.remember_wire_sender(&group, &id, &jid::parse(wire).unwrap());
        let target = Target::of(&core, &incoming).unwrap();
        assert!(!target.from_me);
        assert_eq!(target.chat.to_non_ad_string(), group.as_str());
        assert_eq!(
            target.sender.as_ref().map(|sender| sender.to_non_ad_string()),
            Some("203040904720543@lid".to_owned())
        );
        let reference = target.as_ref().unwrap();
        assert!(!reference.from_me());
        assert!(reference.chat().is_group());
        assert_eq!(
            reference
                .sender()
                .map(|sender| sender.to_non_ad_string()),
            Some("203040904720543@lid".to_owned())
        );
        assert_eq!(reference.id().as_str(), "m1");

        let mut outgoing = placeholder(&group, "m2");
        outgoing.outgoing = true;
        let target = Target::of(&core, &outgoing).unwrap();
        assert!(target.from_me);
        assert!(target.sender.is_none());
        let reference = target.as_ref().unwrap();
        assert!(reference.from_me());
        assert!(reference.sender().is_none());
    }
}

#[cfg(test)]
mod moderation_tests {
    use super::*;
    use crate::bridge;
    use crate::domain::{ChatKind, ChatSummary, ReceiptState};
    use crate::storage::{ChatStore, SqliteChatStore};

    fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = bridge::channel(None);
        let core = Arc::new(Core::new(
            store.clone(),
            worker.sink(),
            std::env::temp_dir().join("whatsapp-rune-moderation-tests"),
        ));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        (core, store, app)
    }

    fn summary(id: &str, kind: ChatKind, title: &str) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind,
            title: title.into(),
            avatar_path: None,
            initials: "T".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    fn item(chat: &str, id: &str, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            sender_id: UserId::new("15550001111@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_123,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    #[test]
    fn block_identity_resolution_resolves_both_namespaces_and_flags_missing() {
        let (core, _store, _app) = core_with_store();
        let pn = UserId::new("15550001111@s.whatsapp.net");
        let lid = jid::parse("123456789@lid").unwrap();
        let known = known_block_identities(&core, &pn).unwrap();
        assert_eq!(known.pn.as_deref(), Some(pn.as_str()));
        assert_eq!(known.lid, None);
        let bare = jid_of(pn.as_str()).unwrap().to_non_ad();
        assert!(missing_block_mapping(&known, &bare, true));
        assert!(missing_block_mapping(&known, &bare, false));

        core.learn(jid::parse(pn.as_str()).as_ref().unwrap(), &lid);
        let mapped = known_block_identities(&core, &pn).unwrap();
        assert_eq!(mapped.pn.as_deref(), Some(pn.as_str()));
        assert_eq!(mapped.lid.as_deref(), Some("123456789@lid"));
        assert!(!missing_block_mapping(&mapped, &bare, true));
        assert!(!missing_block_mapping(&mapped, &bare, false));

        let lid_user = UserId::new("123456789@lid");
        let mapped_from_lid = known_block_identities(&core, &lid_user).unwrap();
        assert_eq!(mapped_from_lid.pn.as_deref(), Some(pn.as_str()));
        assert_eq!(mapped_from_lid.lid.as_deref(), Some("123456789@lid"));

        let unknown_lid = jid_of("987654321@lid").unwrap().to_non_ad();
        let only_lid = known_block_identities(&core, &UserId::new("987654321@lid")).unwrap();
        assert!(only_lid.lid.is_some() && only_lid.pn.is_none());
        assert!(missing_block_mapping(&only_lid, &unknown_lid, true));
        assert!(!missing_block_mapping(&only_lid, &unknown_lid, false));
    }

    #[test]
    fn spam_report_builds_direct_and_group_requests_with_raw_message() {
        let (core, store, _app) = core_with_store();
        let direct = ChatId::new("15550001111@s.whatsapp.net");
        store
            .upsert_chat(&summary(direct.as_str(), ChatKind::Direct, "Ana"))
            .unwrap();
        let mut photo = item(
            direct.as_str(),
            "M1",
            MessageKind::Image {
                media: MediaMeta::default(),
                caption: Some("caption".into()),
            },
        );
        photo.timestamp = 1_700_000_222;
        store.upsert_message(&photo).unwrap();
        store.set_raw_message(&direct, &photo.id, &[1, 2, 3]).unwrap();
        let request = build_spam_report(&core, &direct, Some(&photo.id)).unwrap();
        assert_eq!(request.spam_flow, SpamFlow::MessageMenu);
        assert_eq!(request.message_id, "M1");
        assert_eq!(request.message_timestamp, 1_700_000_222);
        assert_eq!(request.from_jid.as_ref().map(|j| j.to_non_ad_string()), Some(direct.0.clone()));
        assert_eq!(request.raw_message.as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(request.media_type.as_deref(), Some("image"));
        assert_eq!(request.local_message_type.as_deref(), Some("image"));
        assert!(request.group_jid.is_none());

        let contact_request = build_spam_report(&core, &direct, None).unwrap();
        assert_eq!(contact_request.spam_flow, SpamFlow::ContactInfo);
        assert!(contact_request.message_id.is_empty());
        assert_eq!(
            contact_request.from_jid.as_ref().map(|j| j.to_non_ad_string()),
            Some(direct.0.clone())
        );
        assert!(contact_request.raw_message.is_none());

        let group = ChatId::new("120363000001@g.us");
        store
            .upsert_chat(&summary(group.as_str(), ChatKind::Group, "Team"))
            .unwrap();
        let mut doc = item(
            group.as_str(),
            "G1",
            MessageKind::Document {
                media: MediaMeta::default(),
                file_name: "a.pdf".into(),
                caption: None,
            },
        );
        doc.sender_id = UserId::new("15550002222@s.whatsapp.net");
        store.upsert_message(&doc).unwrap();
        let group_request = build_spam_report(&core, &group, Some(&doc.id)).unwrap();
        assert_eq!(group_request.spam_flow, SpamFlow::MessageMenu);
        assert_eq!(
            group_request.group_jid.as_ref().map(|j| j.to_non_ad_string()),
            Some(group.0.clone())
        );
        assert_eq!(group_request.group_subject.as_deref(), Some("Team"));
        assert_eq!(
            group_request
                .participant_jid
                .as_ref()
                .map(|j| j.to_non_ad_string()),
            Some("15550002222@s.whatsapp.net".to_owned())
        );
        assert_eq!(group_request.media_type.as_deref(), Some("document"));
        assert!(build_spam_report(&core, &group, Some(&MessageId::new("missing"))).is_err());
    }

    #[tokio::test]
    async fn offline_moderation_actions_emit_clear_errors_and_empty_blocklist() {
        let (core, _store, app) = core_with_store();
        let user = UserId::new("15550001111@s.whatsapp.net");
        let chat = ChatId::new(user.0.clone());

        load_blocklist(core.clone(), None).await;
        set_blocked(core.clone(), None, user.clone(), true).await;
        report_spam(core.clone(), None, chat.clone(), None, true).await;
        fetch_security_code(core.clone(), None, user.clone()).await;

        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::BlocklistLoaded(users) if users.is_empty()
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not block this contact")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not report to WhatsApp")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not load security code")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::SecurityCodeLoaded { user: event_user, digits, qr_data }
                if event_user == &user && digits.is_empty() && qr_data.is_none()
        )));
    }

    #[test]
    fn gallery_and_common_group_actions_emit_loaded_events() {
        let (core, store, app) = core_with_store();
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        store
            .upsert_chat(&summary(chat.as_str(), ChatKind::Direct, "Ana"))
            .unwrap();
        let photo = item(
            chat.as_str(),
            "M1",
            MessageKind::Image {
                media: MediaMeta::default(),
                caption: None,
            },
        );
        store.upsert_message(&photo).unwrap();
        load_gallery(&core, chat.clone(), 200);
        let mut gallery_events = Vec::new();
        app.drain_events(&mut gallery_events);
        assert!(gallery_events.iter().any(|event| matches!(
            event,
            BackendEvent::ChatGalleryLoaded { chat: event_chat, messages }
                if event_chat == &chat && messages.len() == 1
        )));

        let user = UserId::new(chat.as_str());
        let group = GroupInfo {
            id: ChatId::new("120363000001@g.us"),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![GroupParticipant {
                id: user.clone(),
                name: None,
                is_admin: false,
                is_super_admin: false,
                wire: None,
            }],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        };
        store.upsert_group(&group).unwrap();
        load_common_groups(&core, user.clone());
        let mut group_events = Vec::new();
        app.drain_events(&mut group_events);
        assert!(group_events.iter().any(|event| matches!(
            event,
            BackendEvent::CommonGroupsLoaded { user: event_user, groups }
                if event_user == &user && groups.len() == 1 && groups[0].subject == "Team"
        )));
    }
}

#[cfg(test)]
mod group_admin_tests {
    use super::*;
    use crate::storage::SqliteChatStore;
    use whatsapp_rust::{GroupMetadata, MemberAddMode, ParticipantType};

    fn core() -> (Arc<Core>, AppBridgeForTest) {
        let (app, worker) = crate::bridge::channel(None);
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let core = Arc::new(Core::new(
            store,
            worker.sink(),
            std::env::temp_dir(),
        ));
        (core, app)
    }

    type AppBridgeForTest = crate::bridge::AppBridge;

    #[test]
    fn invite_codes_parse_from_links_queries_and_raw_codes() {
        for (input, expected) in [
            ("https://chat.whatsapp.com/AbCdEfGh", "AbCdEfGh"),
            ("http://chat.whatsapp.com/AbCdEfGh", "AbCdEfGh"),
            ("chat.whatsapp.com/AbCdEfGh?mode=join", "AbCdEfGh"),
            ("https://chat.whatsapp.com/AbCdEfGh?mode=...&utm_source=x", "AbCdEfGh"),
            ("https://chat.whatsapp.com/AbCdEfGh/", "AbCdEfGh"),
            ("https://chat.whatsapp.com/invite/AbCdEfGh", "AbCdEfGh"),
            ("https://www.chat.whatsapp.com/invite/AbCdEfGh?x=1", "AbCdEfGh"),
            ("https://web.whatsapp.com/accept?code=AbCdEfGh&other=1", "AbCdEfGh"),
            ("whatsapp://chat/?code=AbCdEfGh", "AbCdEfGh"),
            ("whatsapp://chat?code=AbCdEfGh&extra=y", "AbCdEfGh"),
            ("  AbCdEfGh  ", "AbCdEfGh"),
            ("AbCdEfGh/", "AbCdEfGh"),
            ("AbCd1234", "AbCd1234"),
        ] {
            assert_eq!(
                parse_group_invite_code(input).as_deref(),
                Some(expected),
                "{input}"
            );
        }
        for input in [
            "",
            "   ",
            "https://chat.whatsapp.com/",
            "https://chat.whatsapp.com/invite/",
            "https://www.chat.whatsapp.com/",
            "https://example.com/AbCdEfGh",
            "https://web.whatsapp.com/accept?code=",
            "whatsapp://chat/?code=&other=1",
            "not a code",
            "AbCd-EfGh",
            "AbCd/EfGh",
            "AbCd?mode=x",
        ] {
            assert_eq!(parse_group_invite_code(input), None, "{input}");
        }
    }

    #[test]
    fn metadata_projects_admin_flags_canonical_lids_and_preserves_invite_link() {
        let (core, _app) = core();
        let chat = ChatId::new("1203630001@g.us");
        let group_jid = jid_of(chat.as_str()).unwrap();
        let lid: Jid = "999000111@lid".parse().unwrap();
        let phone: Jid = "15551234567@s.whatsapp.net".parse().unwrap();
        let mut metadata = GroupMetadata::new(group_jid.clone());
        metadata.subject = Some("Design Team".into());
        metadata.description = Some("Planning".into());
        metadata.is_locked = true;
        metadata.is_announcement = true;
        metadata.membership_approval = true;
        metadata.member_add_mode = Some(MemberAddMode::AllMemberAdd);
        metadata.creator = Some(lid.clone());
        metadata.creator_pn = Some(phone.clone());
        metadata.creation_time = Some(1_700_000_000);
        let mut member = whatsapp_rust::GroupParticipant::new(lid);
        member.phone_number = Some(phone);
        member.participant_type = ParticipantType::Admin;
        metadata.participants = vec![member];
        core.store
            .upsert_group(&GroupInfo {
                id: chat.clone(),
                subject: "Old".into(),
                description: None,
                owner: None,
                created_at: None,
                participants: Vec::new(),
                admins_only: false,
                ephemeral_expiration: 0,
                locked: false,
                membership_approval: false,
                member_add_mode_all: false,
                invite_link: Some("https://chat.whatsapp.com/AbCdEfGh".into()),
                is_community: false,
                is_announcement_group: false,
                linked_parent_id: None,
            })
            .unwrap();

        let group = group_info_from_metadata(&core, &chat, &metadata);
        assert_eq!(group.subject, "Design Team");
        assert_eq!(group.description.as_deref(), Some("Planning"));
        assert!(group.locked);
        assert!(group.membership_approval);
        assert!(group.member_add_mode_all);
        assert!(group.admins_only);
        assert_eq!(
            group.invite_link.as_deref(),
            Some("https://chat.whatsapp.com/AbCdEfGh")
        );
        assert_eq!(
            group.owner.as_ref().map(UserId::as_str),
            Some("15551234567@s.whatsapp.net")
        );
        assert_eq!(group.participants.len(), 1);
        assert_eq!(
            group.participants[0].id.as_str(),
            "15551234567@s.whatsapp.net"
        );
        assert!(group.participants[0].is_admin);
        assert_eq!(group.participants[0].wire.as_deref(), Some("999000111@lid"));
        assert_eq!(group.created_at, Some(1_700_000_000));
    }
}

#[cfg(test)]
mod privacy_tests {
    use super::*;
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use whatsapp_rust::privacy_settings::{
        PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
    };

    fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = bridge::channel(None);
        let core = Arc::new(Core::new(
            store.clone(),
            worker.sink(),
            std::env::temp_dir().join("whatsapp-rune-privacy-tests"),
        ));
        (core, store, app)
    }

    #[test]
    fn map_privacy_settings_preserves_local_timer_and_ignores_unknown_categories() {
        let mut base = PrivacySettings {
            default_disappearing_secs: 86_400,
            ..PrivacySettings::default()
        };
        base.set_scope(PrivacySettingKind::About, Some(PrivacyScope::Contacts));
        let response = PrivacySettingsResponse {
            settings: vec![
                PrivacySetting {
                    category: PrivacyCategory::Last,
                    value: PrivacyValue::All,
                },
                PrivacySetting {
                    category: PrivacyCategory::Online,
                    value: PrivacyValue::MatchLastSeen,
                },
                PrivacySetting {
                    category: PrivacyCategory::Profile,
                    value: PrivacyValue::ContactBlacklist,
                },
                PrivacySetting {
                    category: PrivacyCategory::Status,
                    value: PrivacyValue::None,
                },
                PrivacySetting {
                    category: PrivacyCategory::GroupAdd,
                    value: PrivacyValue::Contacts,
                },
                PrivacySetting {
                    category: PrivacyCategory::ReadReceipts,
                    value: PrivacyValue::None,
                },
                PrivacySetting {
                    category: PrivacyCategory::CallAdd,
                    value: PrivacyValue::Known,
                },
                PrivacySetting {
                    category: PrivacyCategory::Messages,
                    value: PrivacyValue::Contacts,
                },
                PrivacySetting {
                    category: PrivacyCategory::DefenseMode,
                    value: PrivacyValue::OnStandard,
                },
                PrivacySetting {
                    category: PrivacyCategory::Other("future".into()),
                    value: PrivacyValue::Other("future_value".into()),
                },
            ],
        };
        let mapped = map_privacy_settings(response, &base);
        assert!(mapped.loaded);
        assert_eq!(mapped.default_disappearing_secs, 86_400);
        assert_eq!(
            mapped.scope(PrivacySettingKind::LastSeen),
            Some(&PrivacyScope::Everyone)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::Online),
            Some(&PrivacyScope::MatchLastSeen)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::ProfilePhoto),
            Some(&PrivacyScope::ContactsExcept)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::About),
            Some(&PrivacyScope::Nobody)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::GroupAdd),
            Some(&PrivacyScope::Contacts)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::ReadReceipts),
            Some(&PrivacyScope::Nobody)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::CallAdd),
            Some(&PrivacyScope::Known)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::Messages),
            Some(&PrivacyScope::Contacts)
        );
        assert_eq!(
            mapped.scope(PrivacySettingKind::DefenseMode),
            Some(&PrivacyScope::OnStandard)
        );
        assert!(mapped.has_contacts_except());

        let unknown = response_with_unknown();
        let mapped = map_privacy_settings(unknown, &base);
        assert_eq!(
            mapped.scope(PrivacySettingKind::LastSeen),
            Some(&PrivacyScope::Unknown("brand_new".into()))
        );
    }

    fn response_with_unknown() -> PrivacySettingsResponse {
        PrivacySettingsResponse {
            settings: vec![PrivacySetting {
                category: PrivacyCategory::Last,
                value: PrivacyValue::Other("brand_new".into()),
            }],
        }
    }

    #[test]
    fn privacy_scope_validation_matches_server_rules() {
        assert!(privacy_scope_valid(
            PrivacySettingKind::LastSeen,
            &PrivacyScope::Everyone
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::LastSeen,
            &PrivacyScope::ContactsExcept
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::LastSeen,
            &PrivacyScope::MatchLastSeen
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::Online,
            &PrivacyScope::MatchLastSeen
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::Online,
            &PrivacyScope::Nobody
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::ReadReceipts,
            &PrivacyScope::Nobody
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::ReadReceipts,
            &PrivacyScope::Contacts
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::CallAdd,
            &PrivacyScope::Known
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::CallAdd,
            &PrivacyScope::Nobody
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::Messages,
            &PrivacyScope::Contacts
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::Messages,
            &PrivacyScope::Nobody
        ));
        assert!(privacy_scope_valid(
            PrivacySettingKind::DefenseMode,
            &PrivacyScope::OnStandard
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::DefenseMode,
            &PrivacyScope::Everyone
        ));
        assert!(!privacy_scope_valid(
            PrivacySettingKind::DefenseMode,
            &PrivacyScope::Unknown("future".into())
        ));
    }

    #[tokio::test]
    async fn offline_privacy_actions_emit_errors_and_cached_settings() {
        let (core, _store, app) = core_with_store();
        let mut cached = core.privacy_settings();
        cached.set_scope(PrivacySettingKind::LastSeen, Some(PrivacyScope::Everyone));
        cached.default_disappearing_secs = 604_800;
        core.set_privacy_settings(cached.clone());

        load_privacy_settings(core.clone(), None).await;
        set_privacy_setting(
            core.clone(),
            None,
            PrivacySettingKind::LastSeen,
            PrivacyScope::Nobody,
        )
        .await;
        set_privacy_setting(
            core.clone(),
            None,
            PrivacySettingKind::ReadReceipts,
            PrivacyScope::Contacts,
        )
        .await;
        set_default_disappearing_timer(core.clone(), None, 86_400).await;

        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not load privacy settings")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not update privacy settings")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("Could not change default disappearing messages")
                    && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Toast { message, is_error }
                if *is_error && message.contains("Read receipts")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::PrivacySettingsLoaded(settings)
                if settings.default_disappearing_secs == 604_800
                    && settings.scope(PrivacySettingKind::LastSeen)
                        == Some(&PrivacyScope::Everyone)
        )));
    }

    #[tokio::test]
    async fn set_keep_chats_archived_persists_locally_and_emits_settings() {
        let (core, store, app) = core_with_store();
        set_keep_chats_archived(core.clone(), None, false).await;
        assert!(!core.settings().keep_chats_archived);
        assert!(!store.load_settings().unwrap().keep_chats_archived);
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::SettingsLoaded(settings) if !settings.keep_chats_archived
        )));
        assert!(!core.privacy_settings().loaded);
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use whatsapp_rust::waproto::protobuf::EnumValue;

    type PrivacyAction = wa::sync_action_value::StatusPrivacyAction;
    type Mode = wa::sync_action_value::status_privacy_action::StatusDistributionMode;

    fn privacy_action(mode: Option<Mode>, listed: &[&str]) -> PrivacyAction {
        let mut action = PrivacyAction::default();
        action.mode = mode.map(EnumValue::from);
        action.user_jid = listed.iter().map(|jid| (*jid).to_owned()).collect();
        action
    }

    #[test]
    fn status_recipients_filter_allow_deny_and_canonical_aliases() {
        let contacts = vec![
            "15550001111@s.whatsapp.net".to_owned(),
            "15550002222@s.whatsapp.net".to_owned(),
            "999@lid".to_owned(),
            "status@broadcast".to_owned(),
        ];
        let own = Some("15559999999@s.whatsapp.net");
        let canonical = |raw: &str| match raw {
            "999@lid" => "15550009999@s.whatsapp.net".to_owned(),
            other => other.to_owned(),
        };
        let (privacy, recipients) = status_recipients(own, &contacts, None, &canonical);
        assert_eq!(privacy, StatusPrivacySetting::Contacts);
        assert_eq!(
            recipients,
            vec![
                "15559999999@s.whatsapp.net".to_owned(),
                "15550001111@s.whatsapp.net".to_owned(),
                "15550002222@s.whatsapp.net".to_owned(),
                "15550009999@s.whatsapp.net".to_owned(),
            ]
        );

        let allow = privacy_action(
            Some(Mode::ALLOW_LIST),
            &["15550001111@s.whatsapp.net", "999@lid"],
        );
        let (privacy, recipients) = status_recipients(own, &contacts, Some(&allow), &canonical);
        assert_eq!(privacy, StatusPrivacySetting::AllowList);
        assert_eq!(
            recipients,
            vec![
                "15559999999@s.whatsapp.net".to_owned(),
                "15550001111@s.whatsapp.net".to_owned(),
                "15550009999@s.whatsapp.net".to_owned(),
            ]
        );

        let deny = privacy_action(Some(Mode::DENY_LIST), &["15550002222@s.whatsapp.net"]);
        let (privacy, recipients) = status_recipients(own, &contacts, Some(&deny), &canonical);
        assert_eq!(privacy, StatusPrivacySetting::DenyList);
        assert!(recipients.contains(&"15550001111@s.whatsapp.net".to_owned()));
        assert!(recipients.contains(&"15550009999@s.whatsapp.net".to_owned()));
        assert!(!recipients.contains(&"15550002222@s.whatsapp.net".to_owned()));

        let close_friends = privacy_action(
            Some(Mode::CLOSE_FRIENDS),
            &["15550002222@s.whatsapp.net"],
        );
        let (privacy, recipients) =
            status_recipients(own, &contacts, Some(&close_friends), &canonical);
        assert_eq!(privacy, StatusPrivacySetting::AllowList);
        assert_eq!(
            recipients,
            vec![
                "15559999999@s.whatsapp.net".to_owned(),
                "15550002222@s.whatsapp.net".to_owned(),
            ]
        );

        let mut unknown = privacy_action(None, &["15550001111@s.whatsapp.net"]);
        unknown.mode = Some(EnumValue::from(99));
        let (privacy, recipients) = status_recipients(own, &contacts, Some(&unknown), &canonical);
        assert_eq!(privacy, StatusPrivacySetting::AllowList);
        assert_eq!(
            recipients,
            vec![
                "15559999999@s.whatsapp.net".to_owned(),
                "15550001111@s.whatsapp.net".to_owned(),
            ]
        );
    }

    fn status_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = bridge::channel(None);
        let core = Arc::new(Core::new(
            store.clone(),
            worker.sink(),
            std::env::temp_dir().join("whatsapp-rune-status-tests"),
        ));
        core.set_own(
            jid::parse("15559999999@s.whatsapp.net").as_ref(),
            None,
        );
        (core, store, app)
    }

    fn item(
        id: &str,
        author: &str,
        timestamp: i64,
        outgoing: bool,
        viewed: bool,
    ) -> StatusItem {
        StatusItem {
            id: MessageId::new(id),
            author: UserId::new(author),
            author_name: "Item".into(),
            wire_author: Some(author.to_owned()),
            outgoing,
            timestamp,
            content: StatusContent::Text {
                text: format!("status {id}"),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
            viewed,
            raw_proto: None,
        }
    }

    #[tokio::test]
    async fn load_statuses_groups_orders_prunes_and_resolves_contacts() {
        let (core, store, app) = status_core();
        let own = "15559999999@s.whatsapp.net";
        let ana = "15550001111@s.whatsapp.net";
        let bob = "15550002222@s.whatsapp.net";
        let mia = "15550003333@s.whatsapp.net";
        let dave = "15550004444@s.whatsapp.net";
        let avatar = PathBuf::from("/tmp/ana-avatar.jpg");
        store
            .upsert_contact(&ContactInfo {
                id: UserId::new(ana),
                name: Some("Ana Lovelace".into()),
                push_name: Some("Ana".into()),
                phone: Some("15550001111".into()),
                about: None,
                avatar_path: Some(avatar.clone()),
            })
            .unwrap();
        store
            .upsert_contact(&ContactInfo {
                id: UserId::new(bob),
                name: None,
                push_name: Some("Bobby".into()),
                phone: Some("15550002222".into()),
                about: None,
                avatar_path: None,
            })
            .unwrap();
        let now = now();
        store
            .upsert_status(
                &item("own-1", own, now - 500, true, true),
                Some(&[1]),
            )
            .unwrap();
        store
            .upsert_status(&item("ana-2", ana, now - 100, false, false), None)
            .unwrap();
        store
            .upsert_status(&item("ana-1", ana, now - 300, false, false), None)
            .unwrap();
        store
            .upsert_status(&item("bob-1", bob, now - 200, false, true), None)
            .unwrap();
        store
            .upsert_status(&item("mia-1", mia, now - 900, false, false), None)
            .unwrap();
        store
            .upsert_status(&item("dave-old", dave, now - STATUS_TTL_SECS - 10, false, false), None)
            .unwrap();
        store
            .set_status_muted(&UserId::new(mia), true)
            .unwrap();
        load_statuses(&core);
        let mut events = Vec::new();
        app.drain_events(&mut events);
        let groups = events
            .into_iter()
            .find_map(|event| match event {
                BackendEvent::StatusesLoaded(groups) => Some(groups),
                _ => None,
            })
            .expect("statuses loaded");
        assert_eq!(
            groups
                .iter()
                .map(|group| group.author.as_str())
                .collect::<Vec<_>>(),
            [own, ana, bob, mia]
        );
        assert!(groups[0].is_own);
        assert_eq!(groups[0].unviewed_count, 0);
        let ana_group = &groups[1];
        assert_eq!(ana_group.author_name, "Ana Lovelace");
        assert_eq!(ana_group.avatar_path.as_deref(), Some(avatar.as_path()));
        assert_eq!(ana_group.unviewed_count, 2);
        assert_eq!(
            ana_group
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["ana-1", "ana-2"]
        );
        assert_eq!(ana_group.latest_timestamp, now - 100);
        assert_eq!(groups[2].author_name, "Bobby");
        assert_eq!(groups[2].unviewed_count, 0);
        assert!(groups[3].muted);
        assert_eq!(groups[3].unviewed_count, 1);
        assert!(store
            .list_active_statuses(0)
            .unwrap()
            .iter()
            .all(|item| item.id.as_str() != "dave-old"));

        let first_ana = ana_group.items[0].clone();
        mark_status_viewed(
            core,
            None,
            first_ana.id.clone(),
            first_ana.author.clone(),
        )
        .await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        let updated = events
            .into_iter()
            .rev()
            .find_map(|event| match event {
                BackendEvent::StatusesLoaded(groups) => Some(groups),
                _ => None,
            })
            .expect("statuses reloaded");
        let ana = updated
            .iter()
            .find(|group| group.author.as_str() == ana)
            .unwrap();
        assert_eq!(ana.unviewed_count, 1);
        assert!(ana.items[0].viewed);
    }

    #[tokio::test]
    async fn download_status_media_offline_marks_media_failed_and_emits_statuses() {
        let (core, store, app) = status_core();
        let author = "15550001111@s.whatsapp.net";
        let status = StatusItem {
            id: MessageId::new("img-1"),
            author: UserId::new(author),
            author_name: "Ana".into(),
            wire_author: Some(author.into()),
            outgoing: false,
            timestamp: now(),
            content: StatusContent::Image {
                media: MediaMeta {
                    mime_type: "image/jpeg".into(),
                    ..MediaMeta::default()
                },
                caption: Some("Photo".into()),
            },
            viewed: false,
            raw_proto: None,
        };
        store.upsert_status(&status, Some(&[1, 2, 3])).unwrap();
        app.drain_events(&mut Vec::new());
        download_status_media(core, None, status.id.clone()).await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        let failed = events
            .into_iter()
            .rev()
            .find_map(|event| match event {
                BackendEvent::StatusesLoaded(groups) => groups
                    .into_iter()
                    .flat_map(|group| group.items)
                    .find(|item| item.id == status.id)
                    .and_then(|item| item.content.media().map(|media| media.status.clone())),
                _ => None,
            })
            .expect("status media updated");
        assert_eq!(failed, MediaStatus::Failed(NOT_CONNECTED.to_owned()));
        let stored = store.list_active_statuses(0).unwrap();
        assert_eq!(
            stored[0].content.media().unwrap().status,
            MediaStatus::Failed(NOT_CONNECTED.to_owned())
        );
    }

    #[test]
    fn status_reply_quotes_status_in_a_direct_chat() {
        let (core, store, _app) = status_core();
        let ana = "15550001111@s.whatsapp.net";
        let status = StatusItem {
            id: MessageId::new("status-1"),
            author: UserId::new(ana),
            author_name: "Ana Lovelace".into(),
            wire_author: Some("999@lid".into()),
            outgoing: false,
            timestamp: now(),
            content: StatusContent::Text {
                text: "Hello status".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
            viewed: false,
            raw_proto: None,
        };
        let delivery = super::super::outgoing::status_reply(
            &core,
            &UserId::new(ana),
            &status,
            "Looks great".into(),
        )
        .expect("reply delivery");
        let context = delivery.message.context_info().unwrap();
        assert_eq!(context.remote_jid.as_deref(), Some("status@broadcast"));
        assert_eq!(context.stanza_id.as_deref(), Some("status-1"));
        assert_eq!(context.participant.as_deref(), Some("999@lid"));
        assert!(context.quoted_message.as_option().is_some());
        let chat = ChatId::new(ana);
        let stored = store
            .get_message(&chat, &delivery.id)
            .unwrap()
            .expect("stored reply");
        assert_eq!(stored.chat_id, chat);
        assert!(stored.outgoing);
        assert_eq!(stored.receipt, ReceiptState::Pending);
        let quoted = stored.reply_to.unwrap();
        assert_eq!(quoted.message_id, MessageId::new("status-1"));
        assert_eq!(quoted.sender_name, "Ana Lovelace");
        assert_eq!(quoted.preview, "Hello status");
        assert_eq!(quoted.remote_jid, Some(ChatId::new("status@broadcast")));
    }
}

#[cfg(test)]
mod channel_tests {
    use super::*;
    use crate::storage::SqliteChatStore;
    use whatsapp_rust::types::events::{
        NewsletterLiveUpdateMessage, NewsletterLiveUpdatePollVote, NewsletterLiveUpdateReaction,
    };
    use whatsapp_rust::waproto::protobuf::MessageField;
    use whatsapp_rust::{
        NewsletterMyPollVote, NewsletterMyReaction, NewsletterPollVote, NewsletterReactionCount,
        NewsletterState,
    };

    fn core() -> (Arc<Core>, crate::bridge::AppBridge) {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = crate::bridge::channel(None);
        let core = Arc::new(Core::new(store, worker.sink(), std::env::temp_dir()));
        (core, app)
    }

    fn channel_metadata() -> NewsletterMetadata {
        NewsletterMetadata::builder()
            .jid("120363000000000123@newsletter".parse().unwrap())
            .name("Design Weekly".to_owned())
            .maybe_description(Some("Product updates".to_owned()))
            .subscriber_count(42)
            .verification(NewsletterVerification::Verified)
            .state(NewsletterState::Active)
            .maybe_role(Some(NewsletterRole::Owner))
            .maybe_muted(Some(true))
            .maybe_invite_code(Some("AbCd1234".to_owned()))
            .build()
    }

    fn poll_message() -> wa::Message {
        let mut yes = wa::message::poll_creation_message::Option::default();
        yes.option_name = Some("Yes".to_owned());
        let mut no = wa::message::poll_creation_message::Option::default();
        no.option_name = Some("No".to_owned());
        let mut poll = wa::message::PollCreationMessage::default();
        poll.name = Some("Lunch?".to_owned());
        poll.options = vec![yes, no];
        poll.selectable_options_count = Some(1);
        let mut message = wa::Message::default();
        message.poll_creation_message_v3 = MessageField::some(poll);
        message
    }

    fn newsletter_poll_message() -> NewsletterMessage {
        NewsletterMessage::builder()
            .maybe_message_id(Some(whatsapp_rust::MessageId::new("POST1").unwrap()))
            .server_id(77)
            .timestamp(1_700_000_000)
            .message_type(NewsletterMessageType::Poll)
            .edit(EditAttribute::Empty)
            .is_sender(false)
            .is_wamo_sub(false)
            .maybe_message(Some(poll_message()))
            .reactions(vec![
                NewsletterReactionCount::builder()
                    .code("👍".to_owned())
                    .count(2)
                    .build(),
            ])
            .votes(vec![
                NewsletterPollVote::builder()
                    .option_hash(compute_option_hash("Yes"))
                    .count(4)
                    .build(),
            ])
            .maybe_views_count(Some(23))
            .build()
    }

    #[test]
    fn channel_invite_codes_parse_from_links_queries_and_raw_codes() {
        for (input, expected) in [
            ("https://whatsapp.com/channel/AbCd1234", "AbCd1234"),
            ("http://whatsapp.com/channel/AbCd1234", "AbCd1234"),
            ("whatsapp.com/channel/AbCd1234", "AbCd1234"),
            ("https://www.whatsapp.com/channel/AbCd1234?mode=follow", "AbCd1234"),
            ("https://web.whatsapp.com/channel/AbCd1234/?utm_source=x", "AbCd1234"),
            ("https://whatsapp.com/channel/AbCd1234#top", "AbCd1234"),
            ("https://whatsapp.com/channel?code=AbCd1234&other=1", "AbCd1234"),
            ("https://whatsapp.com/channel/?code=AbCd1234", "AbCd1234"),
            ("whatsapp://channel?code=AbCd1234", "AbCd1234"),
            ("  AbCd1234  ", "AbCd1234"),
            ("AbCd1234/", "AbCd1234"),
        ] {
            assert_eq!(
                parse_channel_invite_code(input).as_deref(),
                Some(expected),
                "{input}"
            );
        }
        for input in [
            "",
            "   ",
            "https://whatsapp.com/channel/",
            "https://whatsapp.com/channel",
            "https://example.com/channel/AbCd1234",
            "https://whatsapp.com/channel/AbCd-1234",
            "not a code",
            "AbCd/1234",
            "AbCd?mode=x",
        ] {
            assert_eq!(parse_channel_invite_code(input), None, "{input}");
        }
    }

    #[test]
    fn channel_metadata_maps_role_verification_mute_and_invite() {
        let summary = map_channel_summary(&channel_metadata());
        assert_eq!(summary.id, ChatId::new("120363000000000123@newsletter"));
        assert_eq!(summary.name, "Design Weekly");
        assert_eq!(summary.description.as_deref(), Some("Product updates"));
        assert_eq!(summary.invite_code.as_deref(), Some("AbCd1234"));
        assert_eq!(summary.subscriber_count, 42);
        assert!(summary.verified);
        assert!(summary.muted);
        assert_eq!(summary.role, ChannelRole::Owner);
        assert_eq!(
            summary.invite_link().as_deref(),
            Some("https://whatsapp.com/channel/AbCd1234")
        );
    }

    #[test]
    fn newsletter_messages_map_to_channel_posts_with_votes_and_reactions() {
        let addon = NewsletterMyAddOns::builder()
            .server_id(77)
            .maybe_reaction(Some(
                NewsletterMyReaction::builder()
                    .code("❤️".to_owned())
                    .timestamp(1_700_000_010)
                    .build(),
            ))
            .maybe_poll_vote(Some(
                NewsletterMyPollVote::builder()
                    .timestamp(1_700_000_020)
                    .option_hashes(vec![compute_option_hash("Yes")])
                    .build(),
            ))
            .build();
        let posts = map_channel_posts(&[newsletter_poll_message()], &[addon]);
        assert_eq!(posts.len(), 1);
        let post = &posts[0];
        assert_eq!(post.server_id, 77);
        assert_eq!(post.message_id, "POST1");
        assert_eq!(post.timestamp, 1_700_000_000);
        assert_eq!(post.views_count, 23);
        assert_eq!(post.my_reaction.as_deref(), Some("❤️"));
        assert_eq!(
            post.reactions,
            [ChannelReactionCount {
                emoji: "👍".to_owned(),
                count: 2,
            }]
        );
        assert_eq!(
            post.kind,
            ChannelPostKind::Poll {
                question: "Lunch?".to_owned(),
                options: vec![
                    ChannelPollOption {
                        name: "Yes".to_owned(),
                        vote_count: 4,
                    },
                    ChannelPollOption {
                        name: "No".to_owned(),
                        vote_count: 0,
                    },
                ],
                my_votes: vec!["Yes".to_owned()],
            }
        );
    }

    #[test]
    fn revoked_messages_map_to_revoked_posts() {
        let message = NewsletterMessage::builder()
            .server_id(78)
            .timestamp(1_700_000_100)
            .message_type(NewsletterMessageType::Text)
            .edit(EditAttribute::AdminRevoke)
            .is_sender(false)
            .is_wamo_sub(false)
            .build();
        let posts = map_channel_posts(&[message], &[]);
        assert_eq!(posts[0].kind, ChannelPostKind::Revoked);
    }

    #[test]
    fn channel_live_updates_replace_reactions_and_poll_tallies() {
        let mut cached = vec![
            ChannelPost {
                server_id: 77,
                message_id: "POST1".to_owned(),
                timestamp: 1_700_000_000,
                views_count: 23,
                kind: ChannelPostKind::Poll {
                    question: "Lunch?".to_owned(),
                    options: vec![
                        ChannelPollOption {
                            name: "Yes".to_owned(),
                            vote_count: 4,
                        },
                        ChannelPollOption {
                            name: "No".to_owned(),
                            vote_count: 1,
                        },
                    ],
                    my_votes: vec!["Yes".to_owned()],
                },
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
            },
            ChannelPost {
                server_id: 78,
                message_id: "POST2".to_owned(),
                timestamp: 1_700_000_100,
                views_count: 0,
                kind: ChannelPostKind::Text("Hello".to_owned()),
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
            },
        ];
        let update = NewsletterLiveUpdateMessage::builder()
            .server_id(77)
            .reactions(vec![
                NewsletterLiveUpdateReaction::builder()
                    .code("🔥".to_owned())
                    .count(5)
                    .build(),
            ])
            .votes(vec![
                NewsletterLiveUpdatePollVote::builder()
                    .option_hash(compute_option_hash("Yes"))
                    .count(9)
                    .build(),
                NewsletterLiveUpdatePollVote::builder()
                    .option_hash(compute_option_hash("No"))
                    .count(2)
                    .build(),
            ])
            .build();
        let updated = apply_channel_live_update(&mut cached, &[update]);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].server_id, 77);
        assert_eq!(
            updated[0].reactions,
            [ChannelReactionCount {
                emoji: "🔥".to_owned(),
                count: 5,
            }]
        );
        assert_eq!(
            updated[0].kind,
            ChannelPostKind::Poll {
                question: "Lunch?".to_owned(),
                options: vec![
                    ChannelPollOption {
                        name: "Yes".to_owned(),
                        vote_count: 9,
                    },
                    ChannelPollOption {
                        name: "No".to_owned(),
                        vote_count: 2,
                    },
                ],
                my_votes: vec!["Yes".to_owned()],
            }
        );
    }

    #[tokio::test]
    async fn offline_channel_actions_emit_errors_and_events() {
        let (core, app) = core();
        let channel = ChatId::new("120363000000000123@newsletter");
        load_channels(core.clone(), None).await;
        load_channel_posts(core.clone(), None, channel.clone(), None).await;
        join_channel_by_invite(
            core.clone(),
            None,
            "https://whatsapp.com/channel/AbCd1234".to_owned(),
        )
        .await;
        react_to_channel_post(core.clone(), None, channel.clone(), 77, "👍".to_owned()).await;
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("load channels") && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ChannelsLoaded(channels) if channels.is_empty()
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("load channel posts") && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ChannelPostsLoaded { channel: loaded, posts, append_older: false }
                if loaded == &channel && posts.is_empty()
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("follow the channel") && message.contains("Not connected")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("react to the post") && message.contains("Not connected")
        )));
    }
}
