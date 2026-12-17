use std::collections::{HashMap, HashSet};
use std::hash::RandomState;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use whatsapp_rust::Jid;
use whatsapp_rust::types::call::{CallAction, IncomingCall};

use super::jid::{self, LidMap};
use crate::bridge::{BackendEvent, EventSink};
use crate::domain::{
    AppSettings, AuthPrompt, ChannelPost, ChannelSummary, ChatFilter, ChatId, ChatLabel,
    ChatSummary, CommentItem, ContactInfo, MessageId, MessageItem, PresenceState, PrivacySettings,
    ReceiptState, StickerEntry, UserId,
};
use crate::media::StickerCatalog;
use crate::storage::{ChatStore, CommentCatalog, StorageError};

const RECENT_JOIN_LIMIT: usize = 3;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn new_message_id() -> MessageId {
    use std::hash::BuildHasher;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let rand = RandomState::new().hash_one((millis, count));
    MessageId::new(format!(
        "3EB0{:011X}{:02X}{:05X}",
        millis & 0x0FFF_FFFF_FFFF,
        count & 0xFF,
        rand & 0xF_FFFF
    ))
}

fn cache_hash(domain: &str, first: &str, second: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0u8]);
    hasher.update((first.len() as u64).to_le_bytes());
    hasher.update(first.as_bytes());
    hasher.update((second.len() as u64).to_le_bytes());
    hasher.update(second.as_bytes());
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in digest.as_ref() as &[u8] {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn jid_of(chat: &str) -> Result<Jid, String> {
    jid::parse(chat).ok_or_else(|| "Invalid chat address".to_owned())
}

#[derive(Clone, Default)]
pub struct Own {
    pub pn: Option<String>,
    pub lid: Option<String>,
}

impl Own {
    pub fn id(&self) -> String {
        self.pn
            .clone()
            .or_else(|| self.lid.clone())
            .unwrap_or_default()
    }

    pub fn is(&self, jid: &str) -> bool {
        self.pn.as_deref() == Some(jid) || self.lid.as_deref() == Some(jid)
    }
}

#[derive(Clone, Default)]
pub struct OwnStatusMeta {
    pub emoji: Option<String>,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Copy, Default)]
pub struct ChatFlags {
    pub pinned: Option<bool>,
    pub muted_until: Option<Option<i64>>,
    pub archived: Option<bool>,
    pub favorite: Option<bool>,
    pub locked: Option<bool>,
}

impl ChatFlags {
    pub fn pinned(pinned: bool) -> Self {
        Self {
            pinned: Some(pinned),
            ..Self::default()
        }
    }

    pub fn muted(until: Option<i64>) -> Self {
        Self {
            muted_until: Some(until),
            ..Self::default()
        }
    }

    pub fn archived(archived: bool) -> Self {
        Self {
            archived: Some(archived),
            ..Self::default()
        }
    }

    fn apply(self, chat: &mut ChatSummary) {
        if let Some(pinned) = self.pinned {
            chat.pinned = pinned;
        }
        if let Some(until) = self.muted_until {
            chat.muted_until = until;
        }
        if let Some(archived) = self.archived {
            chat.archived = archived;
        }
        if let Some(favorite) = self.favorite {
            chat.favorite = favorite;
        }
        if let Some(locked) = self.locked {
            chat.locked = locked;
        }
    }
}

type MessageKey = (ChatId, MessageId);

pub enum PendingAction {
    Edit {
        chat: ChatId,
        id: MessageId,
        old_body: String,
        old_raw: Option<Vec<u8>>,
    },
    Revoke {
        chat: ChatId,
        id: MessageId,
        old_item: Box<MessageItem>,
    },
    React {
        chat: ChatId,
        id: MessageId,
        previous: Option<crate::domain::Reaction>,
        own_sender: UserId,
    },
}

pub type PendingReadBatches = Vec<(Option<String>, Vec<String>)>;

#[derive(Default)]
struct EphemeralState {
    nacked_ids: HashMap<String, String>,
    pending_actions: HashMap<String, PendingAction>,
    readers: HashMap<MessageKey, HashSet<UserId>>,
    wire_senders: HashMap<MessageKey, String>,
}

impl EphemeralState {
    fn remove_chat(&mut self, chat: &ChatId) {
        self.readers.retain(|(c, _), _| c != chat);
        self.wire_senders.retain(|(c, _), _| c != chat);
        self.pending_actions.retain(|_, action| match action {
            PendingAction::Edit { chat: c, .. }
            | PendingAction::Revoke { chat: c, .. }
            | PendingAction::React { chat: c, .. } => c != chat,
        });
    }

    fn clear(&mut self) {
        self.nacked_ids.clear();
        self.pending_actions.clear();
        self.readers.clear();
        self.wire_senders.clear();
    }
}

pub struct Core {
    pub store: Arc<dyn ChatStore>,
    pub sink: EventSink,
    pub media_dir: PathBuf,
    pub cache_dir: PathBuf,
    sticker_catalog: Mutex<StickerCatalog>,
    comment_catalog: Mutex<CommentCatalog>,
    storage_failures: std::sync::atomic::AtomicU64,
    settings: Mutex<AppSettings>,
    privacy: Mutex<PrivacySettings>,
    lids: Mutex<LidMap>,
    own: Mutex<Own>,
    own_username: Mutex<Option<String>>,
    own_status: Mutex<OwnStatusMeta>,
    pub writes: Mutex<()>,
    merged_to: Mutex<HashMap<ChatId, ChatId>>,
    pub deleted_chats: Mutex<HashSet<ChatId>>,
    pub community_parents: Mutex<HashMap<ChatId, Jid>>,
    typing: Mutex<HashMap<ChatId, HashMap<UserId, String>>>,
    deferred: Mutex<HashMap<ChatId, ChatFlags>>,
    pub sending: Mutex<HashMap<String, ChatId>>,
    pub pending_reads: Mutex<HashMap<ChatId, PendingReadBatches>>,
    pub pending_unreads: Mutex<HashSet<ChatId>>,
    ephemeral: Mutex<EphemeralState>,
    linking: Mutex<Linking>,
    channels: Mutex<Vec<ChannelSummary>>,
    channel_posts: Mutex<HashMap<ChatId, Vec<ChannelPost>>>,
    voip_incoming: Mutex<HashMap<String, IncomingCall>>,
}

#[derive(Default)]
struct Linking {
    qr: Option<(String, i64)>,
    by_code: bool,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Core {
    pub fn new(store: Arc<dyn ChatStore>, sink: EventSink, media_cache_dir: PathBuf) -> Self {
        let settings = store.load_settings().unwrap_or_else(|error| {
            tracing::warn!(%error, "could not load settings");
            AppSettings::default()
        });
        let lids = match store.load_lid_pn_map() {
            Ok(entries) => {
                let mut map = LidMap::default();
                map.seed(entries);
                map
            }
            Err(error) => {
                tracing::warn!(%error, "could not load LID mappings");
                LidMap::default()
            }
        };
        let sticker_catalog = StickerCatalog::load(&media_cache_dir);
        let comment_catalog = CommentCatalog::load(&media_cache_dir);
        Self {
            store,
            sink,
            media_dir: media_cache_dir.join("wa"),
            cache_dir: media_cache_dir,
            sticker_catalog: Mutex::new(sticker_catalog),
            comment_catalog: Mutex::new(comment_catalog),
            storage_failures: std::sync::atomic::AtomicU64::new(0),
            settings: Mutex::new(settings),
            privacy: Mutex::default(),
            lids: Mutex::new(lids),
            own: Mutex::default(),
            own_username: Mutex::default(),
            own_status: Mutex::default(),
            writes: Mutex::default(),
            merged_to: Mutex::default(),
            deleted_chats: Mutex::default(),
            community_parents: Mutex::default(),
            typing: Mutex::default(),
            deferred: Mutex::default(),
            sending: Mutex::default(),
            pending_reads: Mutex::default(),
            pending_unreads: Mutex::default(),
            ephemeral: Mutex::default(),
            linking: Mutex::default(),
            channels: Mutex::default(),
            channel_posts: Mutex::default(),
            voip_incoming: Mutex::default(),
        }
    }

    pub fn store_voip_incoming_call(&self, incoming: IncomingCall) {
        let call_id = incoming.action.call_id().to_owned();
        if call_id.is_empty() {
            return;
        }
        if !matches!(&incoming.action, CallAction::Offer { .. }) {
            if matches!(
                &incoming.action,
                CallAction::Reject { .. } | CallAction::Terminate { .. }
            ) {
                lock(&self.voip_incoming).remove(&call_id);
            }
            return;
        }
        let mut pending = lock(&self.voip_incoming);
        if pending.len() >= 16
            && !pending.contains_key(&call_id)
            && let Some(oldest) = pending.keys().next().cloned()
        {
            pending.remove(&oldest);
        }
        pending.insert(call_id, incoming);
    }

    pub fn take_voip_incoming_call(&self, call_id: &str) -> Option<IncomingCall> {
        lock(&self.voip_incoming).remove(call_id)
    }

    pub fn emit(&self, event: BackendEvent) {
        self.sink.emit(event);
    }

    pub fn error(&self, chat: Option<ChatId>, message: impl Into<String>) {
        self.emit(BackendEvent::Error {
            chat,
            message: message.into(),
        });
    }

    pub fn sticker_entries(&self) -> Vec<StickerEntry> {
        lock(&self.sticker_catalog).entries()
    }

    pub fn update_sticker_catalog(
        &self,
        update: impl FnOnce(&mut StickerCatalog) -> bool,
    ) -> bool {
        let entries = {
            let mut catalog = lock(&self.sticker_catalog);
            if !update(&mut catalog) {
                return false;
            }
            if let Err(error) = catalog.save(&self.cache_dir) {
                tracing::warn!(%error, "could not save the sticker catalog");
            }
            catalog.entries()
        };
        self.emit(BackendEvent::StickersLoaded(entries));
        true
    }

    pub fn upsert_comment(&self, comment: CommentItem) -> bool {
        let mut catalog = lock(&self.comment_catalog);
        let changed = catalog.upsert_comment(comment);
        if changed && let Err(error) = catalog.save(&self.cache_dir) {
            tracing::warn!(%error, "could not save the comment catalog");
        }
        changed
    }

    pub fn comments(&self, chat: &ChatId, parent: &MessageId) -> Vec<CommentItem> {
        lock(&self.comment_catalog).comments(chat, parent)
    }

    pub fn comment_counts(&self, chat: &ChatId) -> Vec<(MessageId, usize)> {
        lock(&self.comment_catalog).counts(chat)
    }

    pub fn remove_chat_comments(&self, chat: &ChatId) {
        let changed = {
            let mut catalog = lock(&self.comment_catalog);
            let changed = catalog.remove_chat(chat);
            if changed && let Err(error) = catalog.save(&self.cache_dir) {
                tracing::warn!(%error, "could not save the comment catalog");
            }
            changed
        };
        if changed {
            self.emit(BackendEvent::CommentCountsUpdated {
                chat: chat.clone(),
                counts: Vec::new(),
            });
        }
    }

    pub fn storage_failures(&self) -> u64 {
        self.storage_failures
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn checked<T>(&self, result: Result<T, StorageError>) -> Option<T> {
        result
            .map_err(|error| {
                self.storage_failures
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tracing::warn!(%error, "storage operation failed");
                self.error(None, "Could not access the local database");
            })
            .ok()
    }

    pub fn settings(&self) -> AppSettings {
        lock(&self.settings).clone()
    }

    pub fn channels(&self) -> Vec<ChannelSummary> {
        lock(&self.channels).clone()
    }

    pub fn set_channels(&self, channels: Vec<ChannelSummary>) {
        *lock(&self.channels) = channels;
    }

    pub fn channel_posts(&self, channel: &ChatId) -> Vec<ChannelPost> {
        lock(&self.channel_posts)
            .get(channel)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_channel_posts(&self, channel: &ChatId, posts: Vec<ChannelPost>) {
        lock(&self.channel_posts).insert(channel.clone(), posts);
    }

    pub fn merge_channel_posts(&self, channel: &ChatId, posts: Vec<ChannelPost>) {
        let mut cache = lock(&self.channel_posts);
        let entry = cache.entry(channel.clone()).or_default();
        for post in posts {
            if let Some(existing) = entry
                .iter_mut()
                .find(|existing| existing.server_id == post.server_id)
            {
                *existing = post;
            } else {
                entry.push(post);
            }
        }
        entry.sort_by_key(|post| (post.timestamp, post.server_id));
    }

    pub fn remove_channel_posts(&self, channel: &ChatId) {
        lock(&self.channel_posts).remove(channel);
    }

    pub fn set_settings(&self, settings: AppSettings) {
        if self.checked(self.store.save_settings(&settings)).is_some() {
            *lock(&self.settings) = settings;
        }
        self.emit(BackendEvent::SettingsLoaded(self.settings()));
    }

    pub fn privacy_settings(&self) -> PrivacySettings {
        lock(&self.privacy).clone()
    }

    pub fn set_privacy_settings(&self, settings: PrivacySettings) {
        *lock(&self.privacy) = settings;
    }

    pub fn own(&self) -> Own {
        lock(&self.own).clone()
    }

    pub fn own_username(&self) -> Option<String> {
        lock(&self.own_username).clone()
    }

    pub fn set_own_username(&self, username: Option<String>) {
        *lock(&self.own_username) = username
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
    }

    pub fn own_status_meta(&self) -> OwnStatusMeta {
        lock(&self.own_status).clone()
    }

    pub fn set_own_status_meta(&self, meta: OwnStatusMeta) {
        *lock(&self.own_status) = meta;
    }

    pub fn set_own(&self, pn: Option<&Jid>, lid: Option<&Jid>) {
        let own_id = {
            let mut own = lock(&self.own);
            if let Some(pn) = pn {
                own.pn = Some(pn.to_non_ad_string());
            }
            if let Some(lid) = lid {
                own.lid = Some(lid.to_non_ad_string());
            }
            own.id()
        };
        if let (Some(pn), Some(lid)) = (pn, lid) {
            self.learn(pn, lid);
        }
        if !own_id.is_empty() {
            self.emit(BackendEvent::OwnUserLoaded(UserId::new(own_id)));
        }
    }

    pub fn resolve_merged(&self, chat: &ChatId) -> ChatId {
        let map = lock(&self.merged_to);
        let mut cur = chat.clone();
        for _ in 0..8 {
            if let Some(next) = map.get(&cur) {
                if next == &cur {
                    break;
                }
                cur = next.clone();
            } else {
                break;
            }
        }
        cur
    }

    pub fn record_nack(&self, stanza_id: &str, code: &str) -> Option<PendingAction> {
        let mut eph = lock(&self.ephemeral);
        if let Some(action) = eph.pending_actions.remove(stanza_id) {
            return Some(action);
        }
        if eph.nacked_ids.len() >= 256 {
            eph.nacked_ids.clear();
        }
        eph.nacked_ids.insert(stanza_id.to_owned(), code.to_owned());
        None
    }

    pub fn take_nack_or_register(
        &self,
        stanza_id: String,
        action: PendingAction,
    ) -> Option<String> {
        let mut eph = lock(&self.ephemeral);
        if let Some(code) = eph.nacked_ids.remove(&stanza_id) {
            return Some(code);
        }
        if eph.pending_actions.len() >= 256 {
            eph.pending_actions.clear();
        }
        eph.pending_actions.insert(stanza_id, action);
        None
    }

    pub fn delete_chat(&self, chat: &ChatId) -> bool {
        let _guard = lock(&self.writes);
        let removed = self.checked(self.store.delete_chat(chat)) == Some(true);
        lock(&self.deleted_chats).insert(chat.clone());
        lock(&self.deferred).remove(chat);
        lock(&self.typing).remove(chat);
        lock(&self.sending).retain(|_, c| c != chat);
        lock(&self.ephemeral).remove_chat(chat);
        lock(&self.pending_reads).remove(chat);
        lock(&self.pending_unreads).remove(chat);
        if removed {
            self.remove_chat_comments(chat);
        }
        removed
    }

    pub fn insert_message_with_chat(
        &self,
        mut item: MessageItem,
        raw: Option<&[u8]>,
        track_sending: bool,
        change: impl FnOnce(&mut ChatSummary, &MessageItem),
    ) -> Option<(MessageItem, ChatSummary)> {
        let _guard = lock(&self.writes);
        let chat = self.resolve_merged(&item.chat_id);
        lock(&self.deleted_chats).remove(&chat);
        item.chat_id = chat.clone();
        let mut summary = self
            .checked(self.store.get_chat(&chat))?
            .unwrap_or_else(|| self.blank_chat(&chat));
        change(&mut summary, &item);
        self.checked(self.store.save_message_with_chat(&item, raw, &summary))?;
        if track_sending {
            lock(&self.sending).insert(item.id.0.clone(), chat.clone());
        }
        drop(_guard);
        self.emit(BackendEvent::MessageUpserted(item.clone()));
        self.emit_chat(summary.clone());
        Some((item, summary))
    }

    pub fn canonical(&self, jid: &Jid, alt: Option<&Jid>) -> String {
        lock(&self.lids).canonical(jid, alt)
    }

    pub fn canonical_str(&self, jid: &str) -> String {
        lock(&self.lids).canonical_str(jid)
    }

    pub fn swap_user(&self, jid: &str) -> Option<String> {
        lock(&self.lids).swap(jid)
    }

    pub fn knows_lid(&self, lid: &str) -> bool {
        lock(&self.lids).pn_for(lid).is_some()
    }

    pub fn learn(&self, a: &Jid, b: &Jid) {
        let learned = {
            let mut lids = lock(&self.lids);
            lids.learn(a, b)
                .and_then(|lid| lids.pn_for(&lid).map(|pn| (lid.clone(), pn.to_owned())))
        };
        if let Some((lid, pn)) = learned {
            let _ = self.checked(self.store.upsert_lid_pn(&lid, &pn));
            self.merge_chats(&ChatId::new(lid), &ChatId::new(pn));
        }
    }

    fn merge_chats(&self, from: &ChatId, into: &ChatId) {
        if from == into {
            return;
        }
        let _guard = lock(&self.writes);
        lock(&self.merged_to).insert(from.clone(), into.clone());
        {
            let mut deferred = lock(&self.deferred);
            if let Some(old_flags) = deferred.remove(from) {
                let entry = deferred.entry(into.clone()).or_default();
                if entry.pinned.is_none() {
                    entry.pinned = old_flags.pinned;
                }
                if entry.muted_until.is_none() {
                    entry.muted_until = old_flags.muted_until;
                }
                if entry.archived.is_none() {
                    entry.archived = old_flags.archived;
                }
                if entry.favorite.is_none() {
                    entry.favorite = old_flags.favorite;
                }
                if entry.locked.is_none() {
                    entry.locked = old_flags.locked;
                }
            }
        }
        let outcome = self
            .checked(self.store.merge_chat_atomic(from, into))
            .flatten();
        if outcome.is_some() {
            for chat in lock(&self.sending).values_mut() {
                if chat == from {
                    *chat = into.clone();
                }
            }
            {
                let mut pending_reads = lock(&self.pending_reads);
                if let Some(batches) = pending_reads.remove(from) {
                    pending_reads
                        .entry(into.clone())
                        .or_default()
                        .extend(batches);
                }
            }
            {
                let mut pending_unreads = lock(&self.pending_unreads);
                if pending_unreads.remove(from) {
                    pending_unreads.insert(into.clone());
                }
            }
            {
                let mut eph = lock(&self.ephemeral);
                let moved: Vec<(MessageId, String)> = eph
                    .wire_senders
                    .iter()
                    .filter(|((chat, _), _)| chat == from)
                    .map(|((_, id), sender)| (id.clone(), sender.clone()))
                    .collect();
                for (id, sender) in moved {
                    eph.wire_senders.remove(&(from.clone(), id.clone()));
                    eph.wire_senders.entry((into.clone(), id)).or_insert(sender);
                }
            }
        }
        drop(_guard);
        if let Some((chat, moved_any)) = outcome {
            self.emit(BackendEvent::ChatMerged {
                from: from.clone(),
                into: chat,
            });
            self.refresh_preview(into);
            if moved_any
                && let Some(mut messages) = self.checked(self.store.list_messages(into, None, 51))
            {
                let has_more = messages.len() > 50;
                if has_more {
                    messages.drain(..messages.len() - 50);
                }
                self.emit(BackendEvent::MessagesLoaded {
                    chat: into.clone(),
                    before: None,
                    messages,
                    has_more,
                });
            }
        }
    }

    pub fn contact(&self, id: &str) -> Option<ContactInfo> {
        self.checked(self.store.get_contact(&UserId::new(id)))
            .flatten()
    }

    pub fn get_chat(&self, id: &ChatId) -> Option<ChatSummary> {
        self.checked(self.store.get_chat(id)).flatten()
    }

    pub fn get_message(&self, chat: &ChatId, id: &MessageId) -> Option<MessageItem> {
        self.checked(self.store.get_message(chat, id)).flatten()
    }

    pub fn get_group(&self, id: &ChatId) -> Option<crate::domain::GroupInfo> {
        self.checked(self.store.get_group(id)).flatten()
    }

    pub fn name_of(&self, user: &str) -> String {
        self.contact(user)
            .and_then(|c| c.name.or(c.push_name))
            .unwrap_or_else(|| jid::fallback_name(user))
    }

    pub fn update_contact(&self, user: &str, name: Option<&str>, push_name: Option<&str>) {
        let keep = |new: Option<&str>| new.filter(|s| !s.is_empty()).map(str::to_owned);
        let (name, push_name) = (keep(name), keep(push_name));
        if name.is_none() && push_name.is_none() {
            return;
        }
        let id = UserId::new(user);
        let old = self.contact(user);
        let mut contact = old.clone().unwrap_or_else(|| ContactInfo {
            id: id.clone(),
            name: None,
            push_name: None,
            phone: jid::phone_of(user),
            about: None,
            avatar_path: None,
        });
        contact.name = name.or(contact.name);
        contact.push_name = push_name.or(contact.push_name);
        if old.as_ref() == Some(&contact) {
            return;
        }
        if self.checked(self.store.upsert_contact(&contact)).is_some() {
            self.rename_chat(&ChatId::new(user), &contact.display_name());
        }
    }

    pub fn forget_contact_name(&self, user: &str) {
        let Some(mut contact) = self.contact(user) else {
            return;
        };
        if contact.name.take().is_none() {
            return;
        }
        if self.checked(self.store.upsert_contact(&contact)).is_some() {
            self.rename_chat(&ChatId::new(user), &contact.display_name());
        }
    }

    pub fn move_number(&self, old: &ChatId, new: &ChatId) {
        if old != new {
            self.merge_chats(old, new);
        }
    }

    pub fn rename_chat(&self, chat: &ChatId, title: &str) {
        if title.is_empty() {
            return;
        }
        self.update_chat(chat, |chat| {
            if chat.title == title {
                return false;
            }
            chat.title = title.to_owned();
            chat.initials = jid::initials(title);
            true
        });
    }

    pub fn blank_chat(&self, id: &ChatId) -> ChatSummary {
        let kind = jid::kind_of(id.as_str());
        let (title, avatar_path) = match kind {
            crate::domain::ChatKind::Group => (self.get_group(id).map(|g| g.subject), None),
            crate::domain::ChatKind::Direct => {
                let contact = self.contact(id.as_str());
                (
                    contact.as_ref().map(|c| c.display_name()),
                    contact.and_then(|c| c.avatar_path),
                )
            }
        };
        let title = title.unwrap_or_else(|| jid::fallback_name(id.as_str()));
        let mut chat = ChatSummary {
            id: id.clone(),
            kind,
            initials: jid::initials(&title),
            title,
            avatar_path,
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 0,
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
        };
        if let Some(flags) = lock(&self.deferred).remove(id) {
            flags.apply(&mut chat);
        }
        chat
    }

    pub fn add_joined_groups(&self, groups: Vec<(ChatId, Option<String>)>) -> usize {
        let missing: Vec<(ChatId, Option<String>)> = groups
            .into_iter()
            .filter(|(id, _)| self.lacks_chat(id))
            .collect();
        let joined_at = if missing.len() <= RECENT_JOIN_LIMIT {
            now()
        } else {
            0
        };
        missing
            .into_iter()
            .filter(|(id, subject)| self.add_joined_group(id, subject.clone(), joined_at))
            .count()
    }

    pub fn add_joined_group(&self, id: &ChatId, subject: Option<String>, joined_at: i64) -> bool {
        let _guard = lock(&self.writes);
        if !self.lacks_chat(id) {
            return false;
        }
        let mut chat = self.blank_chat(id);
        if let Some(subject) = subject.filter(|s| !s.is_empty()) {
            chat.initials = jid::initials(&subject);
            chat.title = subject;
        }
        chat.last_message_ts = joined_at;
        if self.checked(self.store.upsert_chat(&chat)).is_none() {
            return false;
        }
        self.emit_chat(chat);
        true
    }

    pub fn lacks_chat(&self, id: &ChatId) -> bool {
        !lock(&self.deleted_chats).contains(id)
            && matches!(self.checked(self.store.get_chat(id)), Some(None))
    }

    pub fn update_chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary) -> bool) {
        let _guard = lock(&self.writes);
        let Some(Some(mut chat)) = self.checked(self.store.get_chat(id)) else {
            return;
        };
        if change(&mut chat) && self.checked(self.store.upsert_chat(&chat)).is_some() {
            self.emit_chat(chat);
        }
    }

    pub fn set_chat_ephemeral(&self, id: &ChatId, secs: u32) {
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(id)) {
                Some(Some(mut chat)) => {
                    if chat.ephemeral_expiration != secs
                        && self.checked(self.store.set_chat_ephemeral(id, secs)) == Some(true)
                    {
                        chat.ephemeral_expiration = secs;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let mut chat = self.blank_chat(id);
                    chat.ephemeral_expiration = secs;
                    if self.checked(self.store.upsert_chat(&chat)).is_some() {
                        updated = Some(chat);
                    }
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn set_chat_pinned_message(
        &self,
        id: &ChatId,
        message_id: Option<&MessageId>,
        until: Option<i64>,
    ) {
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(id)) {
                Some(Some(mut chat)) => {
                    if (chat.pinned_message_id.as_ref() != message_id
                        || chat.pinned_until != until)
                        && self
                            .checked(self.store.set_chat_pinned_message(id, message_id, until))
                            == Some(true)
                    {
                        chat.pinned_message_id = message_id.cloned();
                        chat.pinned_until = until;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    if let Some(message_id) = message_id {
                        let mut chat = self.blank_chat(id);
                        chat.pinned_message_id = Some(message_id.clone());
                        chat.pinned_until = until;
                        if self.checked(self.store.upsert_chat(&chat)).is_some() {
                            updated = Some(chat);
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn set_flags(&self, id: &ChatId, flags: ChatFlags) {
        {
            let _guard = lock(&self.writes);
            if let Some(None) = self.checked(self.store.get_chat(id)) {
                let mut deferred = lock(&self.deferred);
                let entry = deferred.entry(id.clone()).or_default();
                entry.pinned = flags.pinned.or(entry.pinned);
                entry.muted_until = flags.muted_until.or(entry.muted_until);
                entry.archived = flags.archived.or(entry.archived);
                entry.favorite = flags.favorite.or(entry.favorite);
                entry.locked = flags.locked.or(entry.locked);
                return;
            }
        }
        self.update_chat(id, |chat| {
            flags.apply(chat);
            true
        });
    }

    pub fn set_chat_favorite(&self, id: &ChatId, favorite: bool) {
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(id)) {
                Some(Some(mut chat)) => {
                    if chat.favorite != favorite
                        && self.checked(self.store.set_chat_favorite(id, favorite)) == Some(true)
                    {
                        chat.favorite = favorite;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let mut deferred = lock(&self.deferred);
                    deferred.entry(id.clone()).or_default().favorite = Some(favorite);
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn set_chat_locked(&self, id: &ChatId, locked: bool) {
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(id)) {
                Some(Some(mut chat)) => {
                    if chat.locked != locked
                        && self.checked(self.store.set_chat_locked(id, locked)) == Some(true)
                    {
                        chat.locked = locked;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let mut deferred = lock(&self.deferred);
                    deferred.entry(id.clone()).or_default().locked = Some(locked);
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn refresh_chat(&self, id: &ChatId) {
        if let Some(chat) = self.get_chat(id) {
            self.emit_chat(chat);
        }
    }

    pub fn refresh_all_chats(&self) {
        let mut seen = HashSet::new();
        let mut chats = Vec::new();
        for filter in [
            ChatFilter::All,
            ChatFilter::Archived,
            ChatFilter::Locked,
        ] {
            if let Some(list) = self.checked(self.store.list_chats(filter)) {
                for chat in list {
                    if seen.insert(chat.id.clone()) {
                        chats.push(chat);
                    }
                }
            }
        }
        for chat in chats {
            self.emit_chat(chat);
        }
    }

    pub fn labels(&self) -> Vec<ChatLabel> {
        self.checked(self.store.list_labels())
            .unwrap_or_default()
    }

    pub fn emit_labels(&self) {
        self.emit(BackendEvent::LabelsLoaded(self.labels()));
    }

    fn typing_names(&self, chat: &ChatId) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.typing)
            .get(chat)
            .map(|users| users.values().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn emit_chat(&self, mut chat: ChatSummary) {
        chat.typing_users = self.typing_names(&chat.id);
        self.emit(BackendEvent::ChatUpserted(chat));
    }

    pub fn load_chats(&self, filter: ChatFilter) {
        if let Some(mut chats) = self.checked(self.store.list_chats(filter.clone())) {
            for chat in &mut chats {
                chat.typing_users = self.typing_names(&chat.id);
            }
            self.emit(BackendEvent::ChatsLoaded { filter, chats });
        }
    }

    pub fn set_presence(&self, chat: &ChatId, user: &UserId, state: PresenceState) {
        let name = self.name_of(user.as_str());
        {
            let mut typing = lock(&self.typing);
            let users = typing.entry(chat.clone()).or_default();
            if matches!(state, PresenceState::Composing | PresenceState::Recording) {
                users.insert(user.clone(), name.clone());
            } else {
                users.remove(user);
            }
            if users.is_empty() {
                typing.remove(chat);
            }
        }
        self.emit(BackendEvent::PresenceChanged {
            chat: chat.clone(),
            user: user.clone(),
            name: Some(name),
            state,
        });
    }

    pub fn stopped_typing(&self, chat: &ChatId, user: &UserId) {
        let was_typing = lock(&self.typing)
            .get(chat)
            .is_some_and(|users| users.contains_key(user));
        if was_typing {
            self.set_presence(chat, user, PresenceState::Unavailable);
        }
    }

    pub fn refresh_preview(&self, chat: &ChatId) {
        self.update_chat(chat, |summary| {
            let Some(newest) = self.checked(self.store.list_messages(chat, None, 1)) else {
                return false;
            };
            match newest.last() {
                Some(message) => set_last(summary, message),
                None => {
                    summary.last_message_ts = 0;
                    summary.last_message_preview.clear();
                    summary.last_sender = None;
                    summary.last_media = None;
                    summary.last_message_outgoing = false;
                    summary.last_receipt = None;
                }
            }
            true
        });
    }

    pub fn emit_message(&self, chat: &ChatId, id: &MessageId) {
        if let Some(message) = self.get_message(chat, id) {
            self.emit(BackendEvent::MessageUpserted(message));
        }
    }

    pub fn emit_message_and_preview(&self, chat: &ChatId, id: &MessageId) {
        self.emit_message(chat, id);
        self.refresh_preview(chat);
    }

    pub fn receipts(&self, chat: &ChatId, ids: &[MessageId], receipt: ReceiptState) {
        let mut changed = Vec::new();
        let mut newest = 0;
        for id in ids {
            let Some(message) = self.get_message(chat, id) else {
                continue;
            };
            if !message.outgoing || message.receipt.advance(receipt) == message.receipt {
                continue;
            }
            if self
                .checked(self.store.update_receipt(chat, id, receipt))
                .is_some()
            {
                newest = newest.max(message.timestamp);
                changed.push(id.clone());
            }
        }
        if changed.is_empty() {
            return;
        }
        self.emit(BackendEvent::ReceiptChanged {
            chat: chat.clone(),
            message_ids: changed,
            receipt,
        });
        if newest < self.get_chat(chat).map_or(0, |c| c.last_message_ts) {
            return;
        }
        self.update_chat(chat, |summary| {
            let latest = self
                .checked(self.store.list_messages(chat, None, 1))
                .and_then(|mut page| page.pop());
            let Some(latest) = latest.filter(|m| m.outgoing) else {
                return false;
            };
            let changed = summary.last_receipt != Some(latest.receipt);
            summary.last_receipt = Some(latest.receipt);
            changed
        });
    }

    pub fn group_reads(
        &self,
        chat: &ChatId,
        ids: &[MessageId],
        reader: &UserId,
    ) -> (Vec<MessageId>, bool) {
        let group = self.get_group(chat);
        let mut eph = lock(&self.ephemeral);
        if eph.readers.len() > 2048 {
            eph.readers.retain(|(c, _), _| c == chat);
        }
        for id in ids {
            eph.readers
                .entry((chat.clone(), id.clone()))
                .or_default()
                .insert(reader.clone());
        }
        let Some(group) = group else {
            return (Vec::new(), true);
        };
        let needed = group.participants.len().saturating_sub(1).max(1);
        let ready = ids
            .iter()
            .filter(|id| {
                eph.readers
                    .get(&(chat.clone(), (*id).clone()))
                    .is_some_and(|seen| seen.len() >= needed)
            })
            .cloned()
            .collect();
        (ready, false)
    }

    pub fn evaluate_group_reads(&self, chat: &ChatId) {
        let Some(group) = self.get_group(chat) else {
            return;
        };
        let needed = group.participants.len().saturating_sub(1).max(1);
        let ready: Vec<MessageId> = {
            let eph = lock(&self.ephemeral);
            eph.readers
                .iter()
                .filter(|((c, _), seen)| c == chat && seen.len() >= needed)
                .map(|((_, id), _)| id.clone())
                .collect()
        };
        if !ready.is_empty() {
            self.receipts(chat, &ready, ReceiptState::Read);
        }
    }

    pub fn media_path(&self, chat: &ChatId, id: &MessageId, extension: &str) -> PathBuf {
        let stem = cache_hash("media", chat.as_str(), id.as_str());
        let extension: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
        let extension = if extension.is_empty() {
            "bin".to_owned()
        } else {
            extension
        };
        self.media_dir.join(format!("{stem}.{extension}"))
    }

    pub fn status_media_path(&self, id: &MessageId, extension: &str) -> PathBuf {
        self.media_path(&ChatId::new("status@broadcast"), id, extension)
    }

    pub fn avatar_path(&self, chat: &ChatId, pic_id: &str) -> PathBuf {
        let stem = cache_hash("avatar", chat.as_str(), pic_id);
        self.media_dir.join("avatars").join(format!("{stem}.jpg"))
    }

    pub fn current_avatar(&self, chat: &ChatId) -> Option<PathBuf> {
        self.get_chat(chat)
            .and_then(|c| c.avatar_path)
            .or_else(|| self.contact(chat.as_str()).and_then(|c| c.avatar_path))
            .filter(|p| p.is_file())
    }

    pub fn emit_cached_avatars(&self, chats: Vec<ChatId>) -> Vec<ChatId> {
        chats
            .into_iter()
            .filter(|chat| {
                let cached = self
                    .contact(chat.as_str())
                    .filter(|c| c.avatar_path.as_ref().is_some_and(|p| p.is_file()));
                match cached {
                    Some(contact) => {
                        self.emit(BackendEvent::ContactInfoLoaded(contact));
                        false
                    }
                    None => true,
                }
            })
            .collect()
    }

    pub fn full_avatar_ready(&self, chat: &ChatId, full: PathBuf) {
        if self.current_avatar(chat).is_none() {
            self.set_avatar(chat, Some(full));
            return;
        }
        if let Some(summary) = self.get_chat(chat) {
            self.emit(BackendEvent::ChatUpserted(summary));
        }
        if let Some(contact) = self.contact(chat.as_str()) {
            self.emit(BackendEvent::ContactInfoLoaded(contact));
        }
    }

    pub fn set_avatar(&self, chat: &ChatId, path: Option<PathBuf>) {
        self.update_chat(chat, |summary| {
            if summary.avatar_path == path {
                return false;
            }
            summary.avatar_path = path.clone();
            true
        });
        if !chat.as_str().ends_with("@g.us") {
            let user_id = UserId::new(chat.0.clone());
            let mut contact = self.contact(chat.as_str()).unwrap_or_else(|| ContactInfo {
                id: user_id,
                name: None,
                push_name: None,
                phone: jid::phone_of(chat.as_str()),
                about: None,
                avatar_path: None,
            });
            if contact.avatar_path != path {
                contact.avatar_path = path;
                if self.checked(self.store.upsert_contact(&contact)).is_some() {
                    self.emit(BackendEvent::ContactInfoLoaded(contact));
                }
            }
        }
    }

    pub fn save_thumbnail(&self, item: &mut MessageItem, bytes: &[u8]) {
        let path = self
            .media_path(&item.chat_id, &item.id, "jpg")
            .with_extension("thumb.jpg");
        let Some(media) = item.kind.media_mut() else {
            return;
        };
        if std::fs::create_dir_all(&self.media_dir)
            .and_then(|()| std::fs::write(&path, bytes))
            .is_ok()
        {
            media.thumbnail_path = Some(path);
        }
    }

    pub fn save_link_preview_thumbnail(&self, item: &mut MessageItem, bytes: &[u8]) {
        let path = self
            .media_path(&item.chat_id, &item.id, "jpg")
            .with_extension("link.jpg");
        if std::fs::create_dir_all(&self.media_dir)
            .and_then(|()| std::fs::write(&path, bytes))
            .is_ok()
            && let Some(preview) = item.link_preview.as_mut()
        {
            preview.thumbnail_path = Some(path);
        }
    }

    pub fn remember_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &Jid) {
        let wire = sender.to_non_ad_string();
        {
            let mut eph = lock(&self.ephemeral);
            if eph.wire_senders.len() >= 4096 {
                eph.wire_senders.retain(|(c, _), _| c == chat);
            }
            eph.wire_senders
                .insert((chat.clone(), id.clone()), wire.clone());
        }
        let _ = self.checked(self.store.set_wire_sender(chat, id, &wire));
    }

    pub fn wire_sender(&self, message: &MessageItem) -> String {
        let key = (message.chat_id.clone(), message.id.clone());
        let cached = {
            let eph = lock(&self.ephemeral);
            eph.wire_senders.get(&key).cloned()
        };
        if let Some(sender) = cached {
            return sender;
        }
        if let Some(sender) = self
            .checked(self.store.get_wire_sender(&message.chat_id, &message.id))
            .flatten()
        {
            {
                let mut eph = lock(&self.ephemeral);
                if eph.wire_senders.len() >= 4096 {
                    eph.wire_senders.retain(|(c, _), _| c == &message.chat_id);
                }
                eph.wire_senders.insert(key, sender.clone());
            }
            return sender;
        }
        message.sender_id.0.clone()
    }

    pub fn show_qr(&self, data: String, expires_at: i64) {
        let by_code = {
            let mut linking = lock(&self.linking);
            linking.qr = Some((data.clone(), expires_at));
            linking.by_code
        };
        if !by_code {
            self.emit(BackendEvent::Auth(AuthPrompt::QrCode {
                data,
                expires_at: Some(expires_at),
            }));
        }
    }

    pub fn link_by_code(&self, by_code: bool) {
        let qr = {
            let mut linking = lock(&self.linking);
            linking.by_code = by_code;
            linking.qr.clone()
        };
        if !by_code {
            let prompt = match qr {
                Some((data, expires_at)) if expires_at > now() => AuthPrompt::QrCode {
                    data,
                    expires_at: Some(expires_at),
                },
                _ => AuthPrompt::None,
            };
            self.emit(BackendEvent::Auth(prompt));
        }
    }

    pub fn reset_linking(&self) {
        *lock(&self.linking) = Linking::default();
    }

    pub fn wipe(&self) {
        {
            let _guard = lock(&self.writes);
            self.checked(self.store.clear_account_data());
        }
        if let Err(error) = std::fs::remove_dir_all(&self.media_dir)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "could not remove cached media");
        }
        lock(&self.lids).clear();
        *lock(&self.own) = Own::default();
        *lock(&self.own_username) = None;
        *lock(&self.own_status) = OwnStatusMeta::default();
        lock(&self.typing).clear();
        lock(&self.deferred).clear();
        lock(&self.sending).clear();
        lock(&self.merged_to).clear();
        lock(&self.deleted_chats).clear();
        lock(&self.pending_reads).clear();
        lock(&self.pending_unreads).clear();
        lock(&self.ephemeral).clear();
        lock(&self.community_parents).clear();
        lock(&self.comment_catalog).threads.clear();
        CommentCatalog::wipe(&self.cache_dir);
        *lock(&self.privacy) = PrivacySettings::default();
        lock(&self.channels).clear();
        lock(&self.channel_posts).clear();
        lock(&self.voip_incoming).clear();
        self.reset_linking();
    }
}

pub fn set_last(chat: &mut ChatSummary, message: &MessageItem) {
    chat.last_message_preview = if message.deleted {
        "This message was deleted".to_owned()
    } else {
        message.kind.preview()
    };
    chat.last_sender = crate::domain::last_sender_of(message);
    chat.last_media = crate::domain::MediaPreview::of(message);
    chat.last_message_ts = message.timestamp;
    chat.last_message_outgoing = message.outgoing;
    chat.last_receipt = message.outgoing.then_some(message.receipt);
}

#[cfg(test)]
mod path_tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::{Core, cache_hash};
    use crate::bridge;
    use crate::domain::{ChatId, MessageId};
    use crate::storage::SqliteChatStore;

    fn test_core() -> Core {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        Core::new(store, worker.sink(), PathBuf::from("/tmp/media-cache"))
    }

    fn is_lowercase_hex(value: &str) -> bool {
        value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    #[test]
    fn cache_hash_is_deterministic_sha256_hex() {
        let hash = cache_hash("media", "chat", "message");
        assert_eq!(hash.len(), 64);
        assert!(is_lowercase_hex(&hash));
        assert_eq!(hash, cache_hash("media", "chat", "message"));
    }

    #[test]
    fn cache_hash_length_prefixes_and_separates_domains() {
        assert_ne!(
            cache_hash("media", "a", "bc"),
            cache_hash("media", "ab", "c")
        );
        assert_ne!(
            cache_hash("media", "x", "y"),
            cache_hash("avatar", "x", "y")
        );
    }

    #[test]
    fn media_and_avatar_paths_use_sha256_filenames() {
        let core = test_core();
        let chat = ChatId::new("123@s.whatsapp.net");
        let id = MessageId::new("ABC123");
        let base = PathBuf::from("/tmp/media-cache").join("wa");

        let media = core.media_path(&chat, &id, "JPG");
        let media_stem = cache_hash("media", chat.as_str(), id.as_str());
        assert_eq!(media, base.join(format!("{media_stem}.jpg")));
        assert_eq!(media.file_name().unwrap().len(), 68);
        assert!(is_lowercase_hex(&media_stem));

        assert_eq!(
            core.media_path(&chat, &id, ""),
            base.join(format!("{media_stem}.bin"))
        );
        assert_eq!(
            core.media_path(&chat, &id, "!!!"),
            base.join(format!("{media_stem}.bin"))
        );
        assert_eq!(
            core.media_path(&chat, &id, "VIDEO-MP4"),
            base.join(format!("{media_stem}.videomp4"))
        );

        let avatar = core.avatar_path(&chat, "pic-1");
        let avatar_stem = cache_hash("avatar", chat.as_str(), "pic-1");
        assert_eq!(
            avatar,
            base.join("avatars").join(format!("{avatar_stem}.jpg"))
        );
        assert_eq!(avatar.file_name().unwrap().len(), 68);
        assert!(is_lowercase_hex(&avatar_stem));
    }
}
