//! State shared by the event pipeline and the command handlers: the store, the event sink and
//! the in-memory maps. Everything here is synchronous and needs no network.
//!
//! Chat rows are read-modify-written from several tasks, so every such update holds `writes`.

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

/// A new outgoing message id in WhatsApp Web's `3EB0…` shape. Works offline.
pub fn new_message_id() -> MessageId {
    use std::hash::BuildHasher;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    // `RandomState` is randomly seeded per instance.
    let a = RandomState::new().hash_one((nanos, count));
    let b = RandomState::new().hash_one((count, nanos));
    MessageId::new(format!("3EB0{a:016X}{:02X}", b & 0xff))
}

pub fn jid_of(chat: &str) -> Result<Jid, String> {
    jid::parse(chat).ok_or_else(|| "Invalid chat address".to_owned())
}

/// Our own account addresses, known once paired.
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

/// Chat flags that arrived (app-state sync) before the chat itself.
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

pub struct Core {
    pub store: Arc<dyn ChatStore>,
    pub sink: EventSink,
    pub media_dir: PathBuf,
    settings: Mutex<AppSettings>,
    lids: Mutex<LidMap>,
    own: Mutex<Own>,
    writes: Mutex<()>,
    /// chat -> user -> display name, for people typing now.
    typing: Mutex<HashMap<ChatId, HashMap<UserId, String>>>,
    deferred: Mutex<HashMap<ChatId, ChatFlags>>,
    /// Our unacknowledged sends: message id -> chat.
    pub sending: Mutex<HashMap<String, ChatId>>,
    /// Group read receipts seen so far.
    readers: Mutex<HashMap<MessageKey, HashSet<UserId>>>,
    /// The address a group message's author used on the wire (LID or phone). Replies,
    /// reactions and read receipts must echo it; storage only keeps the canonical form.
    wire_senders: Mutex<HashMap<MessageKey, String>>,
    linking: Mutex<Linking>,
}

#[derive(Default)]
struct Linking {
    /// Latest QR code and its expiry.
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
            // Our own subdirectory, so logout never deletes files we did not create.
            media_dir: media_cache_dir.join("wa"),
            settings: Mutex::new(settings),
            lids: Mutex::default(),
            own: Mutex::default(),
            writes: Mutex::default(),
            typing: Mutex::default(),
            deferred: Mutex::default(),
            sending: Mutex::default(),
            readers: Mutex::default(),
            wire_senders: Mutex::default(),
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

    /// Logs and reports a storage failure; the value on success.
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
        let mut own = lock(&self.own);
        if let Some(pn) = pn {
            own.pn = Some(pn.to_non_ad_string());
        }
        if let Some(lid) = lid {
            own.lid = Some(lid.to_non_ad_string());
        }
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

    /// Records a LID/phone pair and folds any chat already stored under the LID into the
    /// phone-number chat.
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
        let Some(Some(old)) = self.checked(self.store.get_chat(from)) else {
            return;
        };
        let merge = || -> Result<ChatSummary, StorageError> {
            let mut before = None;
            loop {
                let page = self.store.list_messages(from, before.as_ref(), 500)?;
                let Some(oldest) = page.first() else { break };
                before = Some(oldest.cursor());
                for mut message in page {
                    let raw = self.store.get_raw_message(from, &message.id)?;
                    message.chat_id = into.clone();
                    if message.sender_id.as_str() == from.as_str() {
                        message.sender_id = UserId::new(into.as_str());
                    }
                    self.store.upsert_message(&message)?;
                    if let Some(raw) = raw {
                        self.store.set_raw_message(into, &message.id, &raw)?;
                    }
                }
            }
            let chat = match self.store.get_chat(into)? {
                Some(mut chat) => {
                    if old.last_message_ts > chat.last_message_ts {
                        chat.last_message_ts = old.last_message_ts;
                        chat.last_message_preview = old.last_message_preview.clone();
                        chat.last_message_outgoing = old.last_message_outgoing;
                        chat.last_receipt = old.last_receipt;
                    }
                    chat.unread_count += old.unread_count;
                    chat
                }
                None => ChatSummary {
                    id: into.clone(),
                    ..old.clone()
                },
            };
            self.store.upsert_chat(&chat)?;
            self.store.delete_chat(from)?;
            Ok(chat)
        };
        if let Some(chat) = self.checked(merge()) {
            self.emit(BackendEvent::ChatRemoved(from.clone()));
            self.emit_chat(chat);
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

    /// Best display name for a user.
    pub fn name_of(&self, user: &str) -> String {
        self.contact(user)
            .and_then(|c| c.name.or(c.push_name))
            .unwrap_or_else(|| jid::fallback_name(user))
    }

    /// Merges what we just learned about a person; `None` never erases a stored value. Renames
    /// their direct chat when the display name changed.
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

    fn blank_chat(&self, id: &ChatId) -> ChatSummary {
        let title = match jid::kind_of(id.as_str()) {
            crate::domain::ChatKind::Group => self.get_group(id).map(|g| g.subject),
            crate::domain::ChatKind::Direct => self.contact(id.as_str()).map(|c| c.display_name()),
        }
        .unwrap_or_else(|| jid::fallback_name(id.as_str()));
        let mut chat = ChatSummary {
            id: id.clone(),
            kind: jid::kind_of(id.as_str()),
            initials: jid::initials(&title),
            title,
            avatar_path: None,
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

    /// Creates the chat if needed, applies `change`, saves and announces it.
    pub fn upsert_chat(
        &self,
        id: &ChatId,
        change: impl FnOnce(&mut ChatSummary),
    ) -> Option<ChatSummary> {
        let _guard = lock(&self.writes);
        let mut chat = self
            .checked(self.store.get_chat(id))?
            .unwrap_or_else(|| self.blank_chat(id));
        change(&mut chat);
        self.checked(self.store.upsert_chat(&chat))?;
        self.emit_chat(chat.clone());
        Some(chat)
    }

    /// Like [`Core::upsert_chat`] for existing chats only; `change` returns whether it changed.
    pub fn update_chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary) -> bool) {
        let _guard = lock(&self.writes);
        let Some(Some(mut chat)) = self.checked(self.store.get_chat(id)) else {
            return;
        };
        if change(&mut chat) && self.checked(self.store.upsert_chat(&chat)).is_some() {
            self.emit_chat(chat);
        }
    }

    /// Sets pinned / muted / archived, remembering them for chats not stored yet.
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

    fn emit_chat(&self, mut chat: ChatSummary) {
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

    /// A message arrived from `user`, so they stopped typing.
    pub fn stopped_typing(&self, chat: &ChatId, user: &UserId) {
        let was_typing = lock(&self.typing)
            .get(chat)
            .is_some_and(|users| users.contains_key(user));
        if was_typing {
            self.set_presence(chat, user, PresenceState::Available);
        }
    }

    /// Rewrites the chat row's preview from its newest stored message.
    pub fn refresh_preview(&self, chat: &ChatId) {
        let Some(newest) = self.checked(self.store.list_messages(chat, None, 1)) else {
            return;
        };
        self.update_chat(chat, |summary| {
            match newest.last() {
                Some(message) => set_last(summary, message),
                None => {
                    summary.last_message_preview.clear();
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

    /// Announces an updated message and refreshes the chat's last-message preview.
    pub fn emit_message_and_preview(&self, chat: &ChatId, id: &MessageId) {
        self.emit_message(chat, id);
        self.refresh_preview(chat);
    }

    /// Advances receipts of our messages and the chat row's tick.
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

    /// A group message is read only once every other participant has read it. Returns the ids
    /// that reached that point; unknown membership never does.
    pub fn group_reads(&self, chat: &ChatId, ids: &[MessageId], reader: &UserId) -> Vec<MessageId> {
        let Some(group) = self.get_group(chat) else {
            return Vec::new();
        };
        let needed = group.participants.len().saturating_sub(1).max(1);
        let mut readers = lock(&self.readers);
        ids.iter()
            .filter(|id| {
                let seen = readers.entry((chat.clone(), (*id).clone())).or_default();
                seen.insert(reader.clone());
                seen.len() >= needed
            })
            .cloned()
            .collect()
    }

    /// Where a downloaded or outgoing file lives. Ids come from the network, so the name is a
    /// hash and the extension is restricted.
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

    /// Cached path for a chat or contact profile picture; hashing `pic_id` busts the UI image
    /// cache automatically whenever a user changes their photo.
    pub fn avatar_path(&self, chat: &ChatId, pic_id: &str) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        (chat.as_str(), pic_id).hash(&mut hasher);
        self.media_dir
            .join("avatars")
            .join(format!("{:016x}.jpg", hasher.finish()))
    }

    /// Updates a chat's cached avatar path (and the matching direct contact when applicable).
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
        lock(&self.wire_senders).insert((chat.clone(), id.clone()), sender.to_non_ad_string());
    }

    pub fn wire_sender(&self, message: &MessageItem) -> String {
        lock(&self.wire_senders)
            .get(&(message.chat_id.clone(), message.id.clone()))
            .cloned()
            .unwrap_or_else(|| message.sender_id.0.clone())
    }

    /// A new QR code from the server. Not shown while the user is linking by pairing code.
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

    /// Switches the linking screen to or from pairing-code mode. Leaving it brings the
    /// current QR code back.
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

    /// Logout: removes every trace of the account except settings.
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
        lock(&self.readers).clear();
        lock(&self.wire_senders).clear();
        self.reset_linking();
    }
}

/// Copies a message into the chat row's "last message" fields.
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
