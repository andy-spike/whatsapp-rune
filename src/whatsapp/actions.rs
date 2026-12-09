//! Everything else the UI asks for: queries, message and chat actions, downloads and lookups.
//!
//! Actions that change local state do so before returning, so the UI reacts at once even
//! while the outbox is busy; the returned future is the server half.

use std::future::Future;
use std::sync::Arc;

use whatsapp_rust::download::{DownloadLimits, Downloadable};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::{
    EditRequest, Jid, MessageRef, ProfilePictureLookup, ProfilePictureRequest,
    ProfilePictureTarget, ProfilePictureType,
};

use super::core::{ChatFlags, Core, jid_of, lock, now};
use super::jid;
use super::outgoing::{NOT_CONNECTED, raw_message};
use crate::bridge::BackendEvent;
use crate::domain::{
    ChatId, ChatKind, ContactInfo, GroupInfo, GroupParticipant, MUTED_FOREVER, MediaStatus,
    MessageId, MessageItem, MessageKind, PresenceState, Reaction, ReceiptState, UserId,
};

/// Runs a server call that requires a live client, reporting offline or server errors.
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

// ---- queries ----

pub fn load_messages(
    core: &Core,
    chat: ChatId,
    before: Option<crate::domain::MessageCursor>,
    limit: usize,
) {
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
    let Some(target) = core.get_message(&chat, &anchor) else {
        core.error(Some(chat), "That message is no longer available");
        return;
    };
    let cursor = target.cursor();
    let half = limit / 2;
    let Some(mut messages) = core.checked(core.store.list_messages(&chat, Some(&cursor), half))
    else {
        return;
    };
    // The store only pages backwards, so walk from the newest message down to the anchor.
    let mut newer: Vec<MessageItem> = Vec::new();
    let mut before = None;
    loop {
        let Some(page) = core.checked(core.store.list_messages(&chat, before.as_ref(), 200)) else {
            return;
        };
        let Some(oldest) = page.first().map(MessageItem::cursor) else {
            break;
        };
        let reached = oldest <= cursor;
        let mut page: Vec<_> = page.into_iter().filter(|m| m.cursor() > cursor).collect();
        page.append(&mut newer);
        page.truncate(limit.saturating_sub(half + 1));
        newer = page;
        if reached {
            break;
        }
        before = Some(oldest);
    }
    messages.push(target);
    messages.append(&mut newer);
    core.emit(BackendEvent::MessagesAroundLoaded {
        chat,
        anchor,
        messages,
    });
}

pub fn search(core: &Core, request_id: u64, query: &str, chat: Option<&ChatId>, limit: usize) {
    if let Some(hits) = core.checked(core.store.search_messages(query, chat, limit)) {
        core.emit(BackendEvent::SearchResults { request_id, hits });
    }
}

// ---- message actions ----

/// Owned parts of a [`MessageRef`].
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
            jid::parse(&core.own().id())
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

pub async fn react(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    emoji: String,
) {
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let ok = run_remote(&core, client, &chat, "react", |client| {
        let core = core.clone();
        let emoji = emoji.clone();
        async move {
            let target = Target::of(&core, &message)?;
            client
                .send_reaction(&target.as_ref()?, &emoji)
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        }
    })
    .await;
    if ok {
        let reaction = Reaction {
            emoji,
            sender_id: UserId::new(core.own().id()),
            sender_name: Some("You".to_owned()),
        };
        if core.checked(core.store.set_reaction(&chat, &id, &reaction)) == Some(true) {
            core.emit_message(&chat, &id);
        }
    }
}

pub async fn edit(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    text: String,
) {
    let Some(message) = core.get_message(&chat, &id).filter(|m| m.outgoing && !m.deleted) else {
        return;
    };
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
    let ok = run_remote(&core, client, &chat, "edit the message", |client| {
        let core = core.clone();
        async move {
            let target = Target::of(&core, &message)?;
            client
                .edit_message(EditRequest::new(target.as_ref()?, content))
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        }
    })
    .await;
    if ok && core.checked(core.store.update_body(&chat, &id, &text)) == Some(true) {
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
    let message = core.get_message(&chat, &id);
    // A message that never left this device only needs removing here. One still in flight
    // is revoked after it goes out.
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
    let ok = run_remote(&core, client, &chat, "delete the message", |client| {
        let core = core.clone();
        async move {
            let target = Target::of(&core, &message)?;
            let target = target.as_ref()?;
            if for_everyone {
                client
                    .revoke_message(&target)
                    .await
                    .map(drop)
                    .map_err(|e| e.to_string())
            } else {
                client
                    .chat_actions()
                    .delete_message_for_me(&target, true, Some(message.timestamp))
                    .await
                    .map_err(|e| e.to_string())
            }
        }
    })
    .await;
    if ok && for_everyone && core.checked(core.store.mark_deleted(&chat, &id)) == Some(true) {
        core.emit_message_and_preview(&chat, &id);
    }
}

pub fn set_starred(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    starred: bool,
) -> impl Future<Output = ()> + Send + 'static {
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

// ---- chat actions ----

/// Read receipts still to send: per sender, since groups address them that way.
type Unread = Vec<(Option<String>, Vec<String>)>;

fn mark_read_locally(core: &Core, chat: &ChatId) -> Option<Unread> {
    let summary = core.get_chat(chat).filter(|c| c.unread_count > 0)?;
    let recent = core
        .checked(core.store.list_messages(
            chat,
            None,
            (summary.unread_count as usize).clamp(1, 200),
        ))
        .unwrap_or_default();
    let mut by_sender: Unread = Vec::new();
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
    let unread = mark_read_locally(&core, &chat);
    async move {
        // Opening a chat while offline is normal: no error, the phone stays unread.
        let (Some(by_sender), Some(client), Ok(address)) = (unread, client, jid_of(chat.as_str()))
        else {
            return;
        };
        for (sender, ids) in &by_sender {
            let sender = sender.as_deref().and_then(jid::parse);
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = client.mark_as_read(&address, sender.as_ref(), &ids).await {
                tracing::warn!(%error, "could not send read receipts");
            }
        }
        if let Err(error) = client
            .chat_actions()
            .mark_chat_as_read(&address, true, None)
            .await
        {
            tracing::warn!(%error, "could not sync the read state");
        }
    }
}

pub fn mark_unread(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    core.update_chat(&chat, |c| {
        c.unread_count = c.unread_count.max(1);
        true
    });
    async move {
        run_remote(&core, client, &chat, "mark the chat unread", |client| {
            let chat = chat.clone();
            async move {
                client
                    .chat_actions()
                    .mark_chat_as_read(&jid_of(chat.as_str())?, false, None)
                    .await
                    .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}

pub fn set_flags(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    flags: ChatFlags,
) -> impl Future<Output = ()> + Send + 'static {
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

pub fn delete_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let deleted = core.checked(core.store.delete_chat(&chat)).is_some();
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

// ---- presence ----

/// Ephemeral signals: failures are not worth telling the user about.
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

// ---- media ----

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
    if let Some(media) = core.get_message(chat, id).and_then(|m| m.kind.media().cloned()) {
        core.emit(BackendEvent::MediaUpdated {
            chat: chat.clone(),
            message_id: id.clone(),
            media,
        });
    }
}

pub async fn download(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId, id: MessageId) {
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let Some(media) = message.kind.media() else {
        return;
    };
    if media.local_path.as_ref().is_some_and(|p| p.is_file()) {
        return media_status(&core, &chat, &id, MediaStatus::Ready, None);
    }
    media_status(&core, &chat, &id, MediaStatus::Downloading(0.0), None);
    let path = core.media_path(&chat, &id, &extension_for(&message.kind));
    let result = async {
        let client = client.ok_or(NOT_CONNECTED)?;
        let raw = raw_message(&core, &chat, &id).ok_or("The file is no longer available")?;
        let source = downloadable(&raw).ok_or("The file is no longer available")?;
        let bytes = client
            .download(source, DownloadLimits::default())
            .await
            .map_err(|e| e.to_string())?;
        // Write aside and rename, so a crash never leaves a truncated file marked ready.
        let partial = path.with_extension("part");
        tokio::fs::create_dir_all(&core.media_dir)
            .await
            .map_err(|e| e.to_string())?;
        tokio::fs::write(&partial, bytes)
            .await
            .map_err(|e| e.to_string())?;
        tokio::fs::rename(&partial, &path)
            .await
            .map_err(|e| e.to_string())
    };
    match result.await {
        Ok(()) => media_status(&core, &chat, &id, MediaStatus::Ready, Some(&path)),
        Err(error) => media_status(&core, &chat, &id, MediaStatus::Failed(error), None),
    }
}

// ---- lookups ----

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
    let meta = match client.groups().fetch_metadata(&address).await {
        Ok(meta) => meta,
        Err(error) => {
            return core.error(Some(chat), format!("Could not load group info: {error}"));
        }
    };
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
            }
        })
        .collect();
    let group = GroupInfo {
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
    };
    core.checked(core.store.upsert_group(&group));
    core.rename_chat(&chat, &group.subject);
    core.emit(BackendEvent::GroupInfoLoaded(group));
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

/// Maximum accepted profile picture download size (5 MiB).
const MAX_AVATAR_BYTES: usize = 5 * 1024 * 1024;

/// Looks up and caches a contact or group profile picture without surfacing noisy UI errors.
pub async fn fetch_avatar(core: Arc<Core>, client: Arc<Client>, chat: ChatId, full: bool) {
    let raw = chat.as_str();
    if raw.is_empty() || raw.ends_with("@broadcast") || raw.ends_with("@newsletter") {
        return;
    }
    let Ok(address) = jid_of(raw) else {
        return;
    };
    let target = if address.is_group() {
        ProfilePictureTarget::Group(&address)
    } else {
        ProfilePictureTarget::Contact(&address)
    };
    let kind = if full {
        ProfilePictureType::Full
    } else {
        ProfilePictureType::Preview
    };
    let lookup = match client
        .pictures()
        .lookup(ProfilePictureRequest::new(target, kind))
        .await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::debug!(%error, chat = %chat, "profile picture lookup failed");
            return;
        }
    };
    match lookup {
        ProfilePictureLookup::Found(pic) => {
            let path = core.avatar_path(&chat, &pic.id);
            if path.is_file() {
                core.set_avatar(&chat, Some(path));
                return;
            }
            let response = match client
                .http_client()
                .execute(HttpRequest::get(pic.url))
                .await
            {
                Ok(resp) => resp,
                Err(error) => {
                    tracing::debug!(%error, chat = %chat, "profile picture download failed");
                    return;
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
                return;
            }
            if let Some(parent) = path.parent()
                && let Err(error) = tokio::fs::create_dir_all(parent).await
            {
                tracing::warn!(%error, "could not create avatar cache directory");
                return;
            }
            let partial = path.with_extension("part");
            if let Err(error) = tokio::fs::write(&partial, &response.body).await {
                tracing::warn!(%error, "could not write avatar cache file");
                return;
            }
            if let Err(error) = tokio::fs::rename(&partial, &path).await {
                let _ = tokio::fs::remove_file(&partial).await;
                tracing::warn!(%error, "could not finalize avatar cache file");
                return;
            }
            core.set_avatar(&chat, Some(path));
        }
        ProfilePictureLookup::NotFound => core.set_avatar(&chat, None),
        ProfilePictureLookup::NotAuthorized | ProfilePictureLookup::Unchanged | _ => {}
    }
}
