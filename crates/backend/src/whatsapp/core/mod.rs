use std::collections::{HashMap, HashSet};

use std::hash::RandomState;

use std::path::PathBuf;

use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::{Arc, Mutex, MutexGuard};

use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use whatsapp_rust::Jid;

use whatsapp_rust::types::call::IncomingCall;

use super::jid::{self, LidMap};

use crate::bridge::{BackendEvent, EventSink};

use crate::domain::{
    AppLockTimeout, AppSettings, ChannelPost, ChannelSummary, ChatFilter, ChatId, ChatLabel,
    ChatSummary, CommentItem, ContactInfo, Mention, MessageId, MessageItem, PresenceState,
    PrivacySettings, ReceiptState, StickerEntry, UserId,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadWatermark {
    pub inclusive_ts: i64,
    pub strict_before_ts: i64,
}

impl ReadWatermark {
    pub fn is_read(&self, ts: i64) -> bool {
        ts > 0
            && ((self.inclusive_ts > 0 && ts <= self.inclusive_ts)
                || (self.strict_before_ts > 0 && ts < self.strict_before_ts))
    }
}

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
    read_watermarks: HashMap<ChatId, ReadWatermark>,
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
        self.read_watermarks.remove(chat);
    }

    fn clear(&mut self) {
        self.nacked_ids.clear();
        self.pending_actions.clear();
        self.readers.clear();
        self.wire_senders.clear();
        self.read_watermarks.clear();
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
    settings_load_error: Mutex<Option<String>>,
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
    linking: Mutex<LinkingPhase>,
    channels: Mutex<Vec<ChannelSummary>>,
    channel_posts: Mutex<HashMap<ChatId, Vec<ChannelPost>>>,
    incoming_calls: Mutex<HashMap<String, IncomingCall>>,
    expiry_wake: tokio::sync::Notify,
    interactive_guard: Mutex<InteractiveGuard>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Core {
    pub fn new(store: Arc<dyn ChatStore>, sink: EventSink, media_cache_dir: PathBuf) -> Self {
        let (settings, settings_load_error) = match store.load_settings() {
            Ok(settings) => (settings, None),
            Err(error) => {
                tracing::warn!(%error, "could not load settings");
                (AppSettings::default(), Some(error.to_string()))
            }
        };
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
            settings_load_error: Mutex::new(settings_load_error),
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
            linking: Mutex::new(LinkingPhase::default()),
            channels: Mutex::default(),
            channel_posts: Mutex::default(),
            incoming_calls: Mutex::default(),
            expiry_wake: tokio::sync::Notify::new(),
            interactive_guard: Mutex::default(),
        }
    }

    pub fn take_voip_incoming_call(&self, call_id: &str) -> Option<IncomingCall> {
        lock(&self.incoming_calls).remove(call_id)
    }

    pub fn emit(&self, event: BackendEvent) {
        self.sink.emit(event);
    }

    pub fn error(&self, chat: Option<ChatId>, message: impl Into<String>) {
        let message = message.into();
        let message = if super::errors::looks_technical(&message) {
            tracing::warn!(raw = %message, "sanitized technical error before emitting to UI");
            super::errors::sanitize_user_error(&message)
        } else {
            message
        };
        self.emit(BackendEvent::Error { chat, message });
    }

    pub fn wipe(&self) {
        let wiped = {
            let _guard = lock(&self.writes);
            match self.store.clear_account_data() {
                Ok(()) => true,
                Err(error) => {
                    self.storage_failures.fetch_add(1, Ordering::SeqCst);
                    tracing::warn!(%error, "storage operation failed");
                    self.error(None, "Couldn't erase local data. Try again.");
                    false
                }
            }
        };
        if !wiped {
            return;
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
        lock(&self.incoming_calls).clear();
        lock(&self.interactive_guard).clear();
        self.reset_linking();
        let mut settings = self.settings();
        if settings.app_lock_hash.is_some()
            || settings.app_lock_failed_attempts != 0
            || settings.app_lock_lockout_until != 0
            || settings.app_lock_timeout != AppLockTimeout::default()
        {
            settings.app_lock_hash = None;
            settings.app_lock_timeout = AppLockTimeout::default();
            settings.app_lock_failed_attempts = 0;
            settings.app_lock_lockout_until = 0;
            self.set_settings(settings);
        }
    }
}

pub fn set_last(chat: &mut ChatSummary, message: &MessageItem) {
    chat.last_message_preview = if message.deleted {
        "This message was deleted".to_owned()
    } else {
        message.kind.preview()
    };
    chat.last_mentions = if message.deleted {
        Vec::new()
    } else {
        message.mentions.clone()
    };
    chat.last_sender = crate::domain::last_sender_of(message);
    chat.last_media = crate::domain::MediaPreview::of(message);
    chat.last_message_ts = message.timestamp;
    chat.last_message_outgoing = message.outgoing;
    chat.last_receipt = message.outgoing.then_some(message.receipt);
}
mod assets;
mod chats;
mod interactive_guard;
mod linking;
mod messages;
mod paths;
mod quick_replies;

pub use self::interactive_guard::*;
pub use self::linking::*;
pub use self::paths::jid_of;

#[cfg(test)]
mod tests;

impl Core {
    pub fn effective_now(&self) -> i64 {
        now()
    }

    pub fn wake_expiry(&self) {
        self.expiry_wake.notify_one();
    }

    pub fn expiry_wake_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.expiry_wake.notified()
    }
}
