//! Applies protocol events to the store, in the order the library delivered them.

use whatsapp_rust::Jid;
use whatsapp_rust::prelude::{MessageExt, wa};
use whatsapp_rust::types::events::{Event, GroupUpdate, InboundMessage, Receipt};
use whatsapp_rust::types::message::EditAttribute;
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;

use super::convert::{self, Content};
use super::core::{ChatFlags, Core, now, set_last};
use super::jid;
use crate::bridge::BackendEvent;
use crate::domain::{
    AuthPrompt, ChatId, ChatKind, ConnectionState, GroupParticipant, MessageId, MessageItem,
    MessageKind, NotificationPayload, PresenceState, QuotedMessage, Reaction, ReceiptState, UserId,
};

/// What the worker has to do about an event beyond what was already applied here.
#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Connected,
    LoggedOut,
    /// The library gave up on this session: the next `Connect` needs a fresh client.
    Ended,
    Syncing {
        done: bool,
    },
    AutoDownload(ChatId, MessageId),
    RefreshAvatar {
        chat: ChatId,
        removed: bool,
    },
    RefreshAvatars,
}

fn state(core: &Core, state: ConnectionState) {
    core.emit(BackendEvent::ConnectionChanged(state));
}

fn auth(core: &Core, prompt: AuthPrompt) {
    core.emit(BackendEvent::Auth(prompt));
}

fn ended(core: &Core, reason: impl Into<String>) -> Vec<Signal> {
    state(
        core,
        ConnectionState::Disconnected {
            reason: reason.into(),
        },
    );
    vec![Signal::Ended]
}

pub fn handle(core: &Core, event: &Event) -> Vec<Signal> {
    if let Some(signals) = handle_connection_event(core, event) {
        return signals;
    }
    match event {
        Event::Messages(batch) => {
            let live = matches!(
                batch.origin,
                whatsapp_rust::types::events::BatchOrigin::Live
            );
            return batch
                .iter()
                .filter_map(|inbound| message(core, inbound, live))
                .collect();
        }
        Event::HistorySync(sync) => {
            let progress = sync.progress().map(|p| (p.min(100) as f32) / 100.0);
            state(core, ConnectionState::Syncing { progress });
            match sync.get() {
                Some(data) => history(core, data),
                None => core.error(None, "Could not read part of the chat history"),
            }
            return vec![Signal::Syncing {
                done: sync.progress().is_some_and(|p| p >= 100),
            }];
        }
        Event::OfflineSyncCompleted(_) => {
            state(core, ConnectionState::Connected);
            return vec![Signal::RefreshAvatars];
        }
        Event::PictureUpdate(update) => {
            return vec![Signal::RefreshAvatar {
                chat: chat_id(core, &update.jid),
                removed: update.removed,
            }];
        }
        Event::Receipt(update) => receipt(core, update),
        Event::ServerAck(ack) => server_ack(core, ack),
        Event::ChatPresence(update) => chat_presence(core, update),
        Event::Presence(update) => user_presence(core, update),
        _ => handle_app_state_event(core, event),
    }
    Vec::new()
}

fn handle_connection_event(core: &Core, event: &Event) -> Option<Vec<Signal>> {
    match event {
        Event::PairingQrCode(qr) => {
            state(core, ConnectionState::Linking);
            core.show_qr(qr.code.clone(), now() + qr.timeout.as_secs() as i64);
        }
        Event::PairingCode(pairing) => {
            state(core, ConnectionState::Linking);
            auth(
                core,
                AuthPrompt::PairingCode {
                    code: pairing.code.clone(),
                },
            );
        }
        Event::PairingCodeError(failure) => {
            core.link_by_code(false);
            auth(
                core,
                AuthPrompt::Error(format!("Pairing code failed: {}", failure.error)),
            );
        }
        Event::PairingQrCodesExhausted(_) => {
            auth(
                core,
                AuthPrompt::Error("The QR code expired. Try linking again.".into()),
            );
            state(core, ConnectionState::Unlinked);
            return Some(vec![Signal::Ended]);
        }
        Event::QrScannedWithoutMultidevice(_) => auth(
            core,
            AuthPrompt::Error("Update WhatsApp on your phone to link this device.".into()),
        ),
        Event::PairPasskeyRequest(_) => auth(
            core,
            AuthPrompt::Error("Passkey verification is not supported yet.".into()),
        ),
        Event::PairSuccess(paired) => {
            core.set_own(Some(&paired.id), Some(&paired.lid));
            core.reset_linking();
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connecting);
        }
        Event::PairError(failure) => auth(
            core,
            AuthPrompt::Error(format!("Linking failed: {}", failure.error)),
        ),
        Event::Connected(_) => {
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connected);
            return Some(vec![Signal::Connected]);
        }
        Event::Disconnected(disconnected) => state(
            core,
            ConnectionState::Disconnected {
                reason: disconnected.reason.to_string(),
            },
        ),
        Event::LoggedOut(_) => return Some(vec![Signal::LoggedOut]),
        Event::StreamReplaced(_) => return Some(ended(core, "WhatsApp was opened somewhere else")),
        Event::ConnectFailure(failure) => {
            let reason = format!("Connection refused ({:?})", failure.reason);
            if failure.reason.should_reconnect() {
                state(core, ConnectionState::Disconnected { reason });
            } else {
                return Some(ended(core, reason));
            }
        }
        Event::TemporaryBan(ban) => {
            return Some(ended(
                core,
                format!(
                    "Account temporarily banned for {} hours ({})",
                    ban.expire.as_secs().div_ceil(3600),
                    ban.code
                ),
            ));
        }
        Event::ClientOutdated(_) => {
            return Some(ended(core, "This app is out of date. Update it to connect."));
        }
        _ => return None,
    }
    Some(Vec::new())
}

fn server_ack(core: &Core, ack: &whatsapp_rust::types::events::ServerAck) {
    if ack.class.as_deref().is_some_and(|class| class != "message") {
        return;
    }
    let chat = super::core::lock(&core.sending)
        .remove(&ack.id)
        .or_else(|| ack.from.as_ref().map(|from| chat_id(core, from)));
    if let Some(chat) = chat {
        let next = if ack.error.is_some() {
            ReceiptState::Failed
        } else {
            ReceiptState::Sent
        };
        core.receipts(&chat, &[MessageId::new(ack.id.as_str())], next);
    }
}

fn chat_presence(core: &Core, update: &whatsapp_rust::types::events::ChatPresenceUpdate) {
    let source = &update.source;
    if source.is_from_me {
        return;
    }
    let chat = if source.is_group {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, source.sender_alt.as_ref())
    };
    let user = core.canonical(&source.sender, source.sender_alt.as_ref());
    let presence = match update.state {
        ChatActivity::Typing => PresenceState::Composing,
        ChatActivity::RecordingAudio => PresenceState::Recording,
        _ => PresenceState::Available,
    };
    core.set_presence(&ChatId::new(chat), &UserId::new(user), presence);
}

fn user_presence(core: &Core, update: &whatsapp_rust::types::events::PresenceUpdate) {
    let user = core.canonical(&update.from, None);
    let presence = match (&update.status, update.last_seen) {
        (PresenceStatus::Available, _) => PresenceState::Available,
        (_, Some(seen)) => PresenceState::LastSeen(seen.as_secs()),
        _ => PresenceState::Unavailable,
    };
    core.set_presence(&ChatId::new(user.as_str()), &UserId::new(user.as_str()), presence);
}

fn handle_app_state_event(core: &Core, event: &Event) {
    match event {
        Event::PinUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::pinned(update.action.pinned.unwrap_or(false)),
        ),
        Event::MuteUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::muted(convert::muted_until(
                update.action.muted,
                update.action.mute_end_timestamp,
            )),
        ),
        Event::ArchiveUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::archived(update.action.archived.unwrap_or(false)),
        ),
        Event::MarkChatAsReadUpdate(update) => {
            let read = update.action.read.unwrap_or(true);
            core.update_chat(&chat_id(core, &update.jid), |chat| {
                chat.unread_count = if read { 0 } else { chat.unread_count.max(1) };
                true
            });
        }
        Event::StarUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            let id = MessageId::new(update.message_id.as_str());
            let starred = update.action.starred.unwrap_or(false);
            if core.checked(core.store.set_starred(&chat, &id, starred)) == Some(true) {
                core.emit_message(&chat, &id);
            }
        }
        Event::DeleteMessageForMeUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            remove_message(core, &chat, &MessageId::new(update.message_id.as_str()));
        }
        Event::DeleteChatUpdate(update) => {
            let at = update.action_timestamp.unwrap_or(update.timestamp);
            remove_chat(core, &chat_id(core, &update.jid), at.as_secs(), false);
        }
        Event::ClearChatUpdate(update) => {
            let at = update.action_timestamp.unwrap_or(update.timestamp);
            remove_chat(core, &chat_id(core, &update.jid), at.as_secs(), true);
        }
        Event::ContactUpdate(update) => {
            let alias = |value: &Option<String>| value.as_deref().and_then(jid::parse);
            for other in [alias(&update.action.lid_jid), alias(&update.action.pn_jid)]
                .into_iter()
                .flatten()
            {
                core.learn(&update.jid, &other);
            }
            let user = core.canonical(&update.jid, alias(&update.action.pn_jid).as_ref());
            let name = update
                .action
                .full_name
                .as_deref()
                .or(update.action.first_name.as_deref());
            core.update_contact(&user, name, None);
        }
        Event::GroupUpdate(update) => group_update(core, update),
        _ => {}
    }
}

fn chat_id(core: &Core, jid: &Jid) -> ChatId {
    ChatId::new(core.canonical(jid, None))
}

pub fn remove_message(core: &Core, chat: &ChatId, id: &MessageId) {
    if core.checked(core.store.delete_message(chat, id)) == Some(true) {
        core.emit(BackendEvent::MessageRemoved {
            chat: chat.clone(),
            message_id: id.clone(),
        });
        core.refresh_preview(chat);
    }
}

/// A delete or clear synced from another device. Replayed old actions must not destroy newer
/// messages.
fn remove_chat(core: &Core, chat: &ChatId, at: i64, keep_row: bool) {
    let Some(summary) = core.get_chat(chat) else {
        return;
    };
    if summary.last_message_ts > at {
        return;
    }
    if core.checked(core.store.delete_chat(chat)).is_none() {
        return;
    }
    if keep_row {
        core.upsert_chat(chat, |new| {
            *new = summary;
            new.last_message_preview.clear();
            new.last_receipt = None;
            new.unread_count = 0;
        });
    } else {
        core.emit(BackendEvent::ChatRemoved(chat.clone()));
    }
}

fn group_update(core: &Core, update: &GroupUpdate) {
    use GroupNotificationAction as Action;
    let chat = ChatId::new(update.group_jid.to_non_ad_string());
    if let Action::Subject { subject, .. } = &*update.action {
        core.rename_chat(&chat, subject);
    }
    let Some(mut group) = core.get_group(&chat) else {
        return;
    };
    let ids =
        |list: &[whatsapp_rust::wacore::stanza::groups::GroupParticipantInfo]| -> Vec<UserId> {
            list.iter()
                .map(|p| UserId::new(core.canonical(&p.jid, p.phone_number.as_ref())))
                .collect()
        };
    let set_admin = |group: &mut crate::domain::GroupInfo, who: Vec<UserId>, admin: bool| {
        for participant in &mut group.participants {
            if who.contains(&participant.id) {
                participant.is_admin = admin;
                participant.is_super_admin &= admin;
            }
        }
    };
    match &*update.action {
        Action::Subject { subject, .. } => group.subject = subject.clone(),
        Action::Description { description, .. } => group.description = description.clone(),
        Action::Announce => group.admins_only = true,
        Action::NotAnnounce => group.admins_only = false,
        Action::Add { participants, .. } => {
            for id in ids(participants) {
                if !group.participants.iter().any(|p| p.id == id) {
                    group.participants.push(GroupParticipant {
                        name: Some(core.name_of(id.as_str())),
                        id,
                        is_admin: false,
                        is_super_admin: false,
                    });
                }
            }
        }
        Action::Remove { participants, .. } => {
            let gone = ids(participants);
            group.participants.retain(|p| !gone.contains(&p.id));
        }
        Action::Promote { participants, .. } => set_admin(&mut group, ids(participants), true),
        Action::Demote { participants, .. } => set_admin(&mut group, ids(participants), false),
        _ => return,
    }
    if core.checked(core.store.upsert_group(&group)).is_some() {
        core.emit(BackendEvent::GroupInfoLoaded(group));
    }
}

fn receipt(core: &Core, update: &Receipt) {
    let source = &update.source;
    let alt = if source.is_from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    let chat = ChatId::new(if source.chat.is_group() {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, alt)
    });
    let ids: Vec<MessageId> = update
        .message_ids
        .iter()
        .map(|id| MessageId::new(id.as_str()))
        .collect();
    match update.r#type {
        ReceiptType::ReadSelf => read_elsewhere(core, &chat, &ids),
        ReceiptType::Read | ReceiptType::Played if source.is_from_me => {
            read_elsewhere(core, &chat, &ids);
        }
        // Our own other devices acknowledging delivery says nothing about the recipient.
        ReceiptType::Delivered if !source.is_from_me => {
            core.receipts(&chat, &ids, ReceiptState::Delivered);
        }
        ReceiptType::Read | ReceiptType::Played => {
            if source.chat.is_group() {
                let reader =
                    UserId::new(core.canonical(&source.sender, source.sender_alt.as_ref()));
                let read = core.group_reads(&chat, &ids, &reader);
                core.receipts(&chat, &ids, ReceiptState::Delivered);
                core.receipts(&chat, &read, ReceiptState::Read);
            } else {
                core.receipts(&chat, &ids, ReceiptState::Read);
            }
        }
        _ => {}
    }
}

/// We read these messages on another device.
fn read_elsewhere(core: &Core, chat: &ChatId, ids: &[MessageId]) {
    for id in ids {
        core.checked(core.store.update_receipt(chat, id, ReceiptState::Read));
    }
    core.update_chat(chat, |summary| {
        let changed = summary.unread_count != 0;
        summary.unread_count = 0;
        changed
    });
}

/// Who wrote a protocol message, in canonical form.
struct Author {
    id: String,
    from_me: bool,
}

impl Author {
    fn wrote(&self, core: &Core, target: &MessageItem) -> bool {
        if self.from_me {
            target.outgoing
        } else {
            !target.outgoing && core.canonical_str(target.sender_id.as_str()) == self.id
        }
    }
}

fn quoted(core: &Core, chat: &ChatId, message: &wa::Message) -> Option<QuotedMessage> {
    let (id, participant, preview) = convert::quote(message)?;
    let id = MessageId::new(id);
    let original = core.get_message(chat, &id);
    let sender_name = match (participant, &original) {
        (Some(participant), _) => {
            let participant = core.canonical_str(&participant);
            if core.own().is(&participant) {
                "You".to_owned()
            } else {
                core.name_of(&participant)
            }
        }
        (None, Some(original)) => original.sender_name.clone(),
        (None, None) => String::new(),
    };
    let preview = if preview.is_empty() {
        original.map(|o| o.kind.preview()).unwrap_or_default()
    } else {
        preview
    };
    Some(QuotedMessage {
        message_id: id,
        sender_name,
        preview,
    })
}

/// Builds a history entry for a message that is not stored yet.
#[allow(clippy::too_many_arguments)] // one call per field of a flat record
fn item(
    core: &Core,
    chat: &ChatId,
    id: MessageId,
    sender: (&str, &str),
    outgoing: bool,
    timestamp: i64,
    kind: MessageKind,
    message: Option<&wa::Message>,
) -> MessageItem {
    let mut item = MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(sender.0),
        sender_name: sender.1.to_owned(),
        outgoing,
        timestamp,
        kind,
        reply_to: message.and_then(|m| quoted(core, chat, m)),
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Pending
        },
        edited: false,
        deleted: false,
        starred: false,
    };
    if let Some(bytes) = message.and_then(convert::thumbnail) {
        core.save_thumbnail(&mut item, bytes);
    }
    item
}

fn sender_name(core: &Core, user: &str, from_me: bool, push_name: &str) -> String {
    if from_me {
        return "You".to_owned();
    }
    core.contact(user)
        .and_then(|c| c.name)
        .or_else(|| (!push_name.is_empty()).then(|| push_name.to_owned()))
        .unwrap_or_else(|| core.name_of(user))
}

fn message(core: &Core, inbound: &InboundMessage, live: bool) -> Option<Signal> {
    let info = &inbound.info;
    let source = &info.source;
    if !jid::is_chat(&source.chat) {
        return None;
    }
    let group = source.chat.is_group();
    let from_me = source.is_from_me;

    let chat_alt = if group {
        None
    } else if from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    if let Some(alt) = chat_alt {
        core.learn(&source.chat, alt);
    }
    if let Some(alt) = &source.sender_alt {
        core.learn(&source.sender, alt);
    }

    let chat = ChatId::new(core.canonical(&source.chat, chat_alt));
    let own = core.own();
    let sender = if from_me && !own.id().is_empty() {
        own.id()
    } else {
        core.canonical(&source.sender, source.sender_alt.as_ref())
    };
    if !from_me {
        core.update_contact(&sender, None, Some(info.push_name.as_str()));
    }
    let author = Author {
        id: sender,
        from_me,
    };
    let id = MessageId::new(info.id.as_str());

    match convert::classify(&inbound.message) {
        Content::Message(kind) => {
            if core.checked(core.store.get_message(&chat, &id))?.is_some() {
                // Redelivery: keep what we have (edits, reactions, stars).
                return None;
            }
            let name = sender_name(core, &author.id, from_me, info.push_name.as_str());
            let new = item(
                core,
                &chat,
                id,
                (&author.id, &name),
                from_me,
                info.timestamp.as_secs(),
                kind,
                Some(&inbound.message),
            );
            core.checked(core.store.upsert_message(&new))?;
            if group && !from_me {
                core.remember_wire_sender(&chat, &new.id, &source.sender);
            }
            core.checked(core.store.set_raw_message(
                &chat,
                &new.id,
                &inbound.message.get_base_message().encode_to_vec(),
            ));
            core.stopped_typing(&chat, &new.sender_id);
            core.emit(BackendEvent::MessageUpserted(new.clone()));
            let summary = core.upsert_chat(&chat, |summary| {
                if new.timestamp >= summary.last_message_ts {
                    set_last(summary, &new);
                }
                // Replying from another device means we have read the chat.
                summary.unread_count = if from_me {
                    0
                } else {
                    summary.unread_count.saturating_add(1)
                };
            })?;
            if from_me || !live {
                return None;
            }
            let who = (summary.kind == ChatKind::Group).then_some(name.as_str());
            let settings = core.settings();
            if let Some(body) =
                convert::notification_body(&settings, &summary, who, &new.kind, now())
            {
                core.emit(BackendEvent::Notify(NotificationPayload {
                    chat_id: chat.clone(),
                    message_id: new.id.clone(),
                    title: summary.title,
                    body,
                    avatar_path: summary.avatar_path,
                }));
            }
            let auto = matches!(
                new.kind,
                MessageKind::Image { .. } | MessageKind::Sticker { .. }
            );
            (auto && settings.auto_download_images).then_some(Signal::AutoDownload(chat, new.id))
        }
        Content::Edit { target, body } => {
            edit(core, &chat, &MessageId::new(target), &author, &body);
            None
        }
        Content::Revoke { target } => {
            let admin = group && info.edit == EditAttribute::AdminRevoke;
            revoke(core, &chat, &MessageId::new(target), &author, admin);
            None
        }
        Content::Reaction { target, emoji } => {
            react(core, &chat, &MessageId::new(target), &author, emoji);
            None
        }
        Content::Ignore => None,
    }
}

/// Only the author may edit a message.
fn edit(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, body: &str) {
    let Some(original) = core.get_message(chat, target) else {
        return;
    };
    if original.deleted || !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.update_body(chat, target, body)) == Some(true) {
        core.emit_message_and_preview(chat, target);
    }
}

/// The author, or a group admin, may delete for everyone.
fn revoke(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, admin: bool) {
    let Some(original) = core.get_message(chat, target) else {
        return;
    };
    if !admin && !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.mark_deleted(chat, target)) == Some(true) {
        core.emit_message_and_preview(chat, target);
    }
}

fn react(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, emoji: String) {
    let reaction = Reaction {
        emoji,
        sender_id: UserId::new(author.id.as_str()),
        sender_name: Some(sender_name(core, &author.id, author.from_me, "")),
    };
    if core.checked(core.store.set_reaction(chat, target, &reaction)) == Some(true) {
        core.emit_message(chat, target);
    }
}

/// One history-sync chunk.
pub fn history(core: &Core, data: &wa::HistorySync) {
    for mapping in &data.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (
            mapping.pn_jid.as_deref().and_then(jid::parse),
            mapping.lid_jid.as_deref().and_then(jid::parse),
        ) {
            core.learn(&pn, &lid);
        }
    }
    for entry in &data.pushnames {
        if let (Some(id), Some(name)) = (&entry.id, &entry.pushname) {
            core.update_contact(&core.canonical_str(id), None, Some(name));
        }
    }
    for conversation in &data.conversations {
        history_conversation(core, conversation);
    }
}

fn history_receipt(status: Option<wa::web_message_info::Status>) -> ReceiptState {
    use wa::web_message_info::Status;
    match status {
        Some(Status::ERROR) => ReceiptState::Failed,
        Some(Status::PENDING) => ReceiptState::Pending,
        Some(Status::DELIVERY_ACK) => ReceiptState::Delivered,
        Some(Status::READ | Status::PLAYED) => ReceiptState::Read,
        _ => ReceiptState::Sent,
    }
}

fn history_conversation(core: &Core, conversation: &wa::Conversation) {
    let Some(address) = jid::parse(&conversation.id).filter(jid::is_chat) else {
        return;
    };
    let pn = conversation.pn_jid.as_deref().and_then(jid::parse);
    let lid = conversation.lid_jid.as_deref().and_then(jid::parse);
    for alias in [&pn, &lid].into_iter().flatten() {
        core.learn(&address, alias);
    }
    let group = address.is_group();
    let chat = ChatId::new(core.canonical(&address, pn.as_ref()));

    // History is newest first; apply it in the order it happened.
    let mut entries: Vec<&wa::WebMessageInfo> = conversation
        .messages
        .iter()
        .filter_map(|m| m.message.as_option())
        .collect();
    entries.sort_by_key(|m| m.message_timestamp.unwrap_or(0));

    if !ingest_history_entries(core, &chat, group, &entries) {
        return;
    }
    update_history_summary(core, &chat, group, conversation);
}

fn ingest_history_entries(
    core: &Core,
    chat: &ChatId,
    group: bool,
    entries: &[&wa::WebMessageInfo],
) -> bool {
    let own = core.own();
    let author_of = |from_me: bool, participant: Option<&str>| -> Author {
        let id = if from_me {
            own.id()
        } else {
            participant
                .filter(|p| !p.is_empty())
                .map_or_else(|| chat.0.clone(), |p| core.canonical_str(p))
        };
        Author { id, from_me }
    };

    let mut new: Vec<MessageItem> = Vec::new();
    let mut raw: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut changes: Vec<(Author, Content, bool)> = Vec::new();
    for entry in entries {
        let Some(key) = entry.key.as_option() else {
            continue;
        };
        let Some(id) = key.id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let id = MessageId::new(id);
        let from_me = key.from_me.unwrap_or(false);
        let author = author_of(
            from_me,
            key.participant.as_deref().or(entry.participant.as_deref()),
        );
        let message = entry.message.as_option();
        let revoked = message.is_none()
            && entry.message_stub_type == Some(wa::web_message_info::StubType::REVOKE);
        let content = match message {
            Some(message) => convert::classify(message),
            None if revoked => Content::Message(MessageKind::System(String::new())),
            None => Content::Ignore,
        };
        match content {
            Content::Message(kind) => {
                if core.checked(core.store.get_message(chat, &id)) != Some(None) {
                    continue;
                }
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    entry.message_timestamp.unwrap_or(0) as i64,
                    kind,
                    message,
                );
                new_item.receipt = if from_me {
                    history_receipt(entry.status)
                } else {
                    ReceiptState::Read
                };
                new_item.deleted = revoked;
                new_item.starred = entry.starred.unwrap_or(false);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if let Some(message) = message {
                    raw.push((id, message.get_base_message().encode_to_vec()));
                }
                new.push(new_item);
            }
            Content::Ignore => {}
            change => {
                let admin = message.is_some_and(|m| {
                    m.get_base_message()
                        .protocol_message
                        .as_option()
                        .and_then(|p| p.key.as_option())
                        .is_some_and(|k| group && k.from_me == Some(false))
                });
                changes.push((author, change, admin));
            }
        }
    }

    if core.checked(core.store.upsert_messages(&new)).is_none() {
        return false;
    }
    for (id, bytes) in raw {
        core.checked(core.store.set_raw_message(chat, &id, &bytes));
    }
    for (author, change, admin) in changes {
        match change {
            Content::Edit { target, body } => {
                edit(core, chat, &MessageId::new(target), &author, &body);
            }
            Content::Revoke { target } => {
                revoke(core, chat, &MessageId::new(target), &author, admin);
            }
            Content::Reaction { target, emoji } => {
                react(core, chat, &MessageId::new(target), &author, emoji);
            }
            Content::Message(_) | Content::Ignore => {}
        }
    }
    true
}

fn apply_history_reactions(
    core: &Core,
    item: &mut MessageItem,
    reactions: &[wa::Reaction],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) {
    for reaction in reactions {
        let Some(key) = reaction.key.as_option() else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let emoji = reaction.text.clone().unwrap_or_default();
        let sender_id = UserId::new(who.id.as_str());
        item.reactions.retain(|r| r.sender_id != sender_id);
        if !emoji.is_empty() {
            item.reactions.push(Reaction {
                emoji,
                sender_name: Some(sender_name(core, &who.id, who.from_me, "")),
                sender_id,
            });
        }
    }
}

fn update_history_summary(
    core: &Core,
    chat: &ChatId,
    group: bool,
    conversation: &wa::Conversation,
) {
    // Read back, so edits and deletions applied above show in the preview.
    let newest = core
        .checked(core.store.list_messages(chat, None, 1))
        .and_then(|mut page| page.pop());
    let newest = newest.as_ref();
    let timestamp = conversation
        .conversation_timestamp
        .or(conversation.last_msg_timestamp)
        .unwrap_or(0) as i64;
    if core.get_chat(chat).is_none() && newest.is_none() && timestamp == 0 {
        return;
    }
    let name = conversation
        .name
        .as_deref()
        .or(conversation.display_name.as_deref())
        .filter(|n| !n.is_empty());
    let has_address_book_name = !group && core.contact(&chat.0).is_some_and(|c| c.name.is_some());
    core.upsert_chat(chat, |summary| {
        if let Some(name) = name.filter(|_| !has_address_book_name) {
            summary.title = name.to_owned();
            summary.initials = jid::initials(name);
        }
        let latest = newest.map_or(0, |m| m.timestamp).max(timestamp);
        // Older chunks must not rewind a count that live messages already advanced.
        if latest >= summary.last_message_ts
            && let Some(unread) = conversation.unread_count
        {
            summary.unread_count = unread;
        }
        if conversation.marked_as_unread == Some(true) {
            summary.unread_count = summary.unread_count.max(1);
        }
        if let Some(newest) = newest.filter(|m| m.timestamp >= summary.last_message_ts) {
            set_last(summary, newest);
        }
        summary.last_message_ts = summary.last_message_ts.max(timestamp);
        if let Some(pinned) = conversation.pinned {
            summary.pinned = pinned > 0;
        }
        if let Some(archived) = conversation.archived {
            summary.archived = archived;
        }
        if conversation.mute_end_time.is_some() {
            summary.muted_until = convert::history_muted_until(conversation.mute_end_time);
        }
    });
}
