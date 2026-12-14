use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher, RandomState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use whatsapp_rust::Jid;

use super::jid::{self, LidMap};
use crate::bridge::{BackendEvent, EventSink};
use crate::domain::{
    AppSettings, AuthPrompt, ChatFilter, ChatId, ChatSummary, ContactInfo, MessageId, MessageItem,
    PresenceState, ReceiptState, UserId,
};
use crate::storage::{ChatStore, StorageError};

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

#[derive(Clone, Copy, Default)]
pub struct ChatFlags {
    pub pinned: Option<bool>,
    pub muted_until: Option<Option<i64>>,
    pub archived: Option<bool>,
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
    settings: Mutex<AppSettings>,
    lids: Mutex<LidMap>,
    own: Mutex<Own>,
    pub writes: Mutex<()>,
    merged_to: Mutex<HashMap<ChatId, ChatId>>,
    pub deleted_chats: Mutex<HashSet<ChatId>>,
    typing: Mutex<HashMap<ChatId, HashMap<UserId, String>>>,
    deferred: Mutex<HashMap<ChatId, ChatFlags>>,
    pub sending: Mutex<HashMap<String, ChatId>>,
    pub pending_reads: Mutex<HashMap<ChatId, PendingReadBatches>>,
    pub pending_unreads: Mutex<HashSet<ChatId>>,
    ephemeral: Mutex<EphemeralState>,
    linking: Mutex<Linking>,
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
        Self {
            store,
            sink,
            media_dir: media_cache_dir.join("wa"),
            settings: Mutex::new(settings),
            lids: Mutex::default(),
            own: Mutex::default(),
            writes: Mutex::default(),
            merged_to: Mutex::default(),
            deleted_chats: Mutex::default(),
            typing: Mutex::default(),
            deferred: Mutex::default(),
            sending: Mutex::default(),
            pending_reads: Mutex::default(),
            pending_unreads: Mutex::default(),
            ephemeral: Mutex::default(),
            linking: Mutex::default(),
        }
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

    pub fn checked<T>(&self, result: Result<T, StorageError>) -> Option<T> {
        result
            .map_err(|error| {
                tracing::warn!(%error, "storage operation failed");
                self.error(None, "Could not access the local database");
            })
            .ok()
    }

    pub fn settings(&self) -> AppSettings {
        lock(&self.settings).clone()
    }

    pub fn set_settings(&self, settings: AppSettings) {
        if self.checked(self.store.save_settings(&settings)).is_some() {
            *lock(&self.settings) = settings;
        }
        self.emit(BackendEvent::SettingsLoaded(self.settings()));
    }

    pub fn own(&self) -> Own {
        lock(&self.own).clone()
    }

    pub fn set_own(&self, pn: Option<&Jid>, lid: Option<&Jid>) {
        if let (Some(pn), Some(lid)) = (pn, lid) {
            lock(&self.lids).learn(pn, lid);
        }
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
        self.checked(self.store.upsert_message(&item))?;
        if let Some(raw) = raw {
            self.checked(self.store.set_raw_message(&chat, &item.id, raw));
        }
        if track_sending {
            lock(&self.sending).insert(item.id.0.clone(), chat.clone());
        }
        let mut summary = self
            .checked(self.store.get_chat(&chat))?
            .unwrap_or_else(|| self.blank_chat(&chat));
        change(&mut summary, &item);
        self.checked(self.store.upsert_chat(&summary))?;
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
            self.merge_chats(&ChatId::new(lid), &ChatId::new(pn));
        }
    }

    fn merge_chats(&self, from: &ChatId, into: &ChatId) {
        let _guard = lock(&self.writes);
        let outcome = self
            .checked(self.store.merge_chat_atomic(from, into))
            .flatten();
        if outcome.is_some() {
            lock(&self.merged_to).insert(from.clone(), into.clone());
            for chat in lock(&self.sending).values_mut() {
                if chat == from {
                    *chat = into.clone();
                }
            }
            if let Some(batches) = lock(&self.pending_reads).remove(from) {
                lock(&self.pending_reads)
                    .entry(into.clone())
                    .or_default()
                    .extend(batches);
            }
            if lock(&self.pending_unreads).remove(from) {
                lock(&self.pending_unreads).insert(into.clone());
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
                && let Some(mut messages) =
                    self.checked(self.store.list_messages(into, None, 51))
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
            crate::domain::ChatKind::Group => (
                self.get_group(id).map(|g| g.subject),
                None,
            ),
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
            last_message_ts: 0,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        };
        if let Some(flags) = lock(&self.deferred).remove(id) {
            flags.apply(&mut chat);
        }
        chat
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

    pub fn set_flags(&self, id: &ChatId, flags: ChatFlags) {
        {
            let _guard = lock(&self.writes);
            if let Some(None) = self.checked(self.store.get_chat(id)) {
                let mut deferred = lock(&self.deferred);
                let entry = deferred.entry(id.clone()).or_default();
                entry.pinned = flags.pinned.or(entry.pinned);
                entry.muted_until = flags.muted_until.or(entry.muted_until);
                entry.archived = flags.archived.or(entry.archived);
                return;
            }
        }
        self.update_chat(id, |chat| {
            flags.apply(chat);
            true
        });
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
        if let Some(mut chats) = self.checked(self.store.list_chats(filter)) {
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
        let Some(newest) = self.checked(self.store.list_messages(chat, None, 1)) else {
            return;
        };
        self.update_chat(chat, |summary| {
            match newest.last() {
                Some(message) => set_last(summary, message),
                None => {
                    summary.last_message_ts = 0;
                    summary.last_message_preview.clear();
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
        self.update_chat(chat, |summary| {
            if !summary.last_message_outgoing || newest < summary.last_message_ts {
                return false;
            }
            let next = summary.last_receipt.unwrap_or_default().advance(receipt);
            let changed = summary.last_receipt != Some(next);
            summary.last_receipt = Some(next);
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
        let mut hasher = DefaultHasher::new();
        (chat, id).hash(&mut hasher);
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
        self.media_dir
            .join(format!("{:016x}.{extension}", hasher.finish()))
    }

    pub fn avatar_path(&self, chat: &ChatId, pic_id: &str) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        (chat.as_str(), pic_id).hash(&mut hasher);
        self.media_dir
            .join("avatars")
            .join(format!("{:016x}.jpg", hasher.finish()))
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

    pub fn remember_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &Jid) {
        lock(&self.ephemeral)
            .wire_senders
            .insert((chat.clone(), id.clone()), sender.to_non_ad_string());
    }

    pub fn wire_sender(&self, message: &MessageItem) -> String {
        lock(&self.ephemeral)
            .wire_senders
            .get(&(message.chat_id.clone(), message.id.clone()))
            .cloned()
            .unwrap_or_else(|| message.sender_id.0.clone())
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
        lock(&self.typing).clear();
        lock(&self.deferred).clear();
        lock(&self.sending).clear();
        lock(&self.merged_to).clear();
        lock(&self.deleted_chats).clear();
        lock(&self.pending_reads).clear();
        lock(&self.pending_unreads).clear();
        lock(&self.ephemeral).clear();
        self.reset_linking();
    }
}

pub fn set_last(chat: &mut ChatSummary, message: &MessageItem) {
    chat.last_message_preview = if message.deleted {
        "This message was deleted".to_owned()
    } else {
        message.kind.preview()
    };
    chat.last_message_ts = message.timestamp;
    chat.last_message_outgoing = message.outgoing;
    chat.last_receipt = message.outgoing.then_some(message.receipt);
}
