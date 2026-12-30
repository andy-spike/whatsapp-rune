use std::collections::{HashMap, HashSet};
use std::hash::RandomState;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use sha2::{Digest, Sha256};
use whatsapp_rust::Jid;
use whatsapp_rust::types::call::IncomingCall;
use super::jid::{self, LidMap};
use crate::bridge::{BackendEvent, EventSink};
use crate::domain::{
    AccountSwitchPrompt, AppSettings, ChannelPost, ChannelSummary, ChatFilter, ChatId, ChatLabel,
    ChatSummary, CommentItem, ContactInfo, Mention, MessageId, MessageItem, PresenceState,
    PrivacySettings, ReceiptState, StickerEntry, UserId,
};
use crate::media::StickerCatalog;
use crate::storage::{AccountOwner, ChatStore, CommentCatalog, StorageError};

const RECENT_JOIN_LIMIT: usize = 3;

const MAX_COMMITTED_LIVE_ENTRIES: usize = 2048;

const MAX_PENDING_EPHEMERAL_IDS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountOwnerOutcome {
    Matched,
    Switched,
    WipeFailed,
}

pub struct OfflineFlushGuard<'a>(&'a AtomicBool);

impl Drop for OfflineFlushGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub fn mask_owner_label(owner: &AccountOwner) -> String {
    if let Some(pn) = owner.pn.as_deref().filter(|s| !s.is_empty()) {
        let user = pn.split('@').next().unwrap_or(pn);
        let user = user.split(':').next().unwrap_or(user);
        let digits: String = user.chars().filter(char::is_ascii_digit).collect();
        if digits.len() >= 4 {
            return format!("+•••{}", &digits[digits.len() - 4..]);
        }
        if !digits.is_empty() {
            return "+•••".to_owned();
        }
        return "linked account".to_owned();
    }
    if let Some(lid) = owner.lid.as_deref().filter(|s| !s.is_empty()) {
        let user = lid.split('@').next().unwrap_or(lid);
        let user = user.split(':').next().unwrap_or(user);
        if user.len() >= 4 {
            return format!("ID •••{}", &user[user.len() - 4..]);
        }
        return "ID •••".to_owned();
    }
    "unknown account".to_owned()
}

#[derive(Default)]
struct CommittedLive {
    messages: HashSet<MessageKey>,
    message_order: std::collections::VecDeque<MessageKey>,
    reactions: HashMap<MessageKey, Vec<(String, String)>>,
    reaction_order: std::collections::VecDeque<MessageKey>,
}

impl CommittedLive {
    fn record_message(&mut self, chat: ChatId, id: MessageId) {
        let key = (chat, id);
        if self.messages.insert(key.clone()) {
            while self.message_order.len() >= MAX_COMMITTED_LIVE_ENTRIES {
                if let Some(oldest) = self.message_order.pop_front() {
                    self.messages.remove(&oldest);
                }
            }
            self.message_order.push_back(key);
        }
    }

    fn take_message(&mut self, chat: &ChatId, id: &MessageId) -> bool {
        let key = (chat.clone(), id.clone());
        if self.messages.remove(&key) {
            self.message_order.retain(|existing| existing != &key);
            true
        } else {
            false
        }
    }

    fn record_reaction(&mut self, chat: ChatId, id: MessageId, reactor: String, emoji: String) {
        let key = (chat, id);
        if !self.reactions.contains_key(&key) {
            while self.reaction_order.len() >= MAX_COMMITTED_LIVE_ENTRIES {
                if let Some(oldest) = self.reaction_order.pop_front() {
                    self.reactions.remove(&oldest);
                }
            }
            self.reaction_order.push_back(key.clone());
        }
        self.reactions
            .entry(key)
            .or_default()
            .push((reactor, emoji));
    }

    fn take_reactions(&mut self, chat: &ChatId, id: &MessageId) -> Vec<(String, String)> {
        let key = (chat.clone(), id.clone());
        if let Some(entries) = self.reactions.remove(&key) {
            self.reaction_order.retain(|existing| existing != &key);
            entries
        } else {
            Vec::new()
        }
    }

    fn migrate_chat(&mut self, from: &ChatId, into: &ChatId) {
        if from == into {
            return;
        }
        let mut next_msg_order = std::collections::VecDeque::with_capacity(self.message_order.len());
        let mut next_messages = HashSet::with_capacity(self.messages.len());
        for (chat, id) in self.message_order.drain(..) {
            let key = if &chat == from {
                (into.clone(), id)
            } else {
                (chat, id)
            };
            if next_messages.insert(key.clone()) {
                next_msg_order.push_back(key);
            }
        }
        self.messages = next_messages;
        self.message_order = next_msg_order;

        let mut next_rxn_order = std::collections::VecDeque::with_capacity(self.reaction_order.len());
        let mut next_reactions: HashMap<MessageKey, Vec<(String, String)>> =
            HashMap::with_capacity(self.reactions.len());
        for key in self.reaction_order.drain(..) {
            let Some(entries) = self.reactions.remove(&key) else {
                continue;
            };
            let new_key = if &key.0 == from {
                (into.clone(), key.1)
            } else {
                key
            };
            if !next_reactions.contains_key(&new_key) {
                next_rxn_order.push_back(new_key.clone());
            }
            next_reactions.entry(new_key).or_default().extend(entries);
        }
        self.reactions = next_reactions;
        self.reaction_order = next_rxn_order;
    }

    fn clear(&mut self) {
        self.messages.clear();
        self.message_order.clear();
        self.reactions.clear();
        self.reaction_order.clear();
    }
}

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

    pub(crate) fn apply(self, chat: &mut ChatSummary) {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionAckState {
    Pending,
    Acked,
    Nacked(String),
}

#[derive(Clone)]
pub enum PendingAction {
    Edit {
        chat: ChatId,
        id: MessageId,
        new_body: String,
        new_mentions: Vec<Mention>,
        new_raw: Vec<u8>,
        edited_at: i64,
    },
    Revoke {
        chat: ChatId,
        id: MessageId,
    },
    React {
        chat: ChatId,
        id: MessageId,
        reaction: crate::domain::Reaction,
    },
    PinChange {
        chat: ChatId,
        previous_pins: Vec<crate::domain::ChatPin>,
        previous_legacy_id: Option<MessageId>,
        previous_legacy_until: Option<i64>,
        label: &'static str,
    },
    Keep {
        chat: ChatId,
        target: MessageId,
        previous_kept: bool,
        target_kept: bool,
    },
}

pub type PendingReadBatches = Vec<(Option<String>, Vec<String>)>;

#[derive(Default)]
struct EphemeralState {
    acked_ids: HashSet<String>,
    acked_id_order: std::collections::VecDeque<String>,
    nacked_ids: HashMap<String, String>,
    nacked_id_order: std::collections::VecDeque<String>,
    pending_actions: HashMap<String, PendingAction>,
    pending_action_order: std::collections::VecDeque<String>,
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
            | PendingAction::React { chat: c, .. }
            | PendingAction::PinChange { chat: c, .. }
            | PendingAction::Keep { chat: c, .. } => c != chat,
        });
        self.pending_action_order
            .retain(|id| self.pending_actions.contains_key(id));
        self.read_watermarks.remove(chat);
    }

    fn clear(&mut self) {
        self.acked_ids.clear();
        self.acked_id_order.clear();
        self.nacked_ids.clear();
        self.nacked_id_order.clear();
        self.pending_actions.clear();
        self.pending_action_order.clear();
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
    storage_failures: AtomicU64,
    wipe_epoch: AtomicU64,
    quarantined: AtomicBool,
    startup_initialized: AtomicBool,
    active_blocking_db_work: Arc<(Mutex<usize>, std::sync::Condvar)>,
    offline_flush_requested: AtomicBool,
    offline_flush_wake: tokio::sync::Notify,
    upload_memory_permits: Arc<tokio::sync::Semaphore>,
    server_clock: Mutex<ServerClockState>,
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
    pub(crate) uploading: Mutex<HashSet<String>>,
    pub pending_reads: Mutex<HashMap<ChatId, PendingReadBatches>>,
    pub pending_unreads: Mutex<HashSet<ChatId>>,
    ephemeral: Mutex<EphemeralState>,
    committed_live: Mutex<CommittedLive>,
    linking: Mutex<LinkingPhase>,
    channels: Mutex<Vec<ChannelSummary>>,
    channel_posts: Mutex<HashMap<ChatId, Vec<ChannelPost>>>,
    incoming_calls: Mutex<HashMap<String, IncomingCall>>,
    expiry_wake: tokio::sync::Notify,
    interactive_guard: Mutex<InteractiveGuard>,
    offline_flush_active: AtomicBool,
    in_flight_offline_ids: Mutex<HashSet<i64>>,
    last_integrity_check: Mutex<Option<(bool, Option<String>, i64)>>,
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
        let default_disappearing_secs = settings.default_disappearing_secs;
        let core = Self {
            store,
            sink,
            media_dir: media_cache_dir.join("wa"),
            cache_dir: media_cache_dir,
            sticker_catalog: Mutex::new(sticker_catalog),
            storage_failures: AtomicU64::new(0),
            wipe_epoch: AtomicU64::new(0),
            quarantined: AtomicBool::new(false),
            startup_initialized: AtomicBool::new(false),
            active_blocking_db_work: Arc::new((Mutex::new(0), std::sync::Condvar::new())),
            offline_flush_requested: AtomicBool::new(false),
            offline_flush_wake: tokio::sync::Notify::new(),
            upload_memory_permits: Arc::new(tokio::sync::Semaphore::new(UPLOAD_MEMORY_LIMIT_MIB)),
            server_clock: Mutex::new(ServerClockState::default()),
            settings: Mutex::new(settings),
            settings_load_error: Mutex::new(settings_load_error),
            privacy: Mutex::new(PrivacySettings {
                default_disappearing_secs,
                ..PrivacySettings::default()
            }),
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
            uploading: Mutex::default(),
            pending_reads: Mutex::default(),
            pending_unreads: Mutex::default(),
            ephemeral: Mutex::default(),
            committed_live: Mutex::default(),
            linking: Mutex::new(LinkingPhase::default()),
            channels: Mutex::default(),
            channel_posts: Mutex::default(),
            incoming_calls: Mutex::default(),
            expiry_wake: tokio::sync::Notify::new(),
            interactive_guard: Mutex::default(),
            offline_flush_active: AtomicBool::new(false),
            in_flight_offline_ids: Mutex::default(),
            last_integrity_check: Mutex::new(None),
        };
        core.migrate_legacy_comments();
        core
    }

    pub fn list_statuses_checked(&self, since: i64) -> Option<Vec<crate::domain::StatusItem>> {
        if self.has_server_clock() {
            self.checked(self.store.list_active_statuses(since))
        } else {
            self.checked(self.store.list_statuses_unpruned(since))
        }
    }

    pub fn take_voip_incoming_call(&self, call_id: &str) -> Option<IncomingCall> {
        lock(&self.incoming_calls).remove(call_id)
    }

    pub fn record_committed_message(&self, chat: ChatId, id: MessageId) {
        lock(&self.committed_live).record_message(chat, id);
    }

    pub fn take_committed_message(&self, chat: &ChatId, id: &MessageId) -> bool {
        lock(&self.committed_live).take_message(chat, id)
    }

    pub fn record_committed_reaction(
        &self,
        chat: ChatId,
        id: MessageId,
        reactor_name: String,
        emoji: String,
    ) {
        lock(&self.committed_live).record_reaction(chat, id, reactor_name, emoji);
    }

    pub fn take_committed_reactions(&self, chat: &ChatId, id: &MessageId) -> Vec<(String, String)> {
        lock(&self.committed_live).take_reactions(chat, id)
    }

    pub fn emit(&self, event: BackendEvent) {
        self.sink.emit(event);
    }

    pub fn error(&self, chat: Option<ChatId>, message: impl Into<String>) {
        let message = message.into();
        let message = if super::errors::looks_technical(&message) {
            tracing::warn!(raw = %crate::diagnostics::redact(&message), "sanitized technical error before emitting to UI");
            super::errors::sanitize_user_error(&message)
        } else {
            message
        };
        self.emit(BackendEvent::Error { chat, message });
    }

    pub fn finish_pending_wipe(&self) -> bool {
        lock(&self.sticker_catalog).entries.clear();
        clean_pending_wipe_disk(&self.cache_dir, &self.media_dir, None)
    }

    pub fn wipe(&self) -> bool {
        self.wipe_with_session(None)
    }

    pub fn is_startup_initialized(&self) -> bool {
        self.startup_initialized.load(Ordering::Acquire)
    }

    pub fn mark_startup_initialized(&self) -> bool {
        !self.startup_initialized.swap(true, Ordering::AcqRel)
    }

    pub fn clear_in_memory_account_state(&self) {
        lock(&self.lids).clear();
        *lock(&self.own) = Own::default();
        *lock(&self.own_username) = None;
        *lock(&self.own_status) = OwnStatusMeta::default();
        lock(&self.typing).clear();
        lock(&self.deferred).clear();
        lock(&self.sending).clear();
        lock(&self.uploading).clear();
        lock(&self.merged_to).clear();
        lock(&self.deleted_chats).clear();
        lock(&self.pending_reads).clear();
        lock(&self.pending_unreads).clear();
        lock(&self.ephemeral).clear();
        lock(&self.committed_live).clear();
        lock(&self.community_parents).clear();
        lock(&self.sticker_catalog).entries.clear();
        *lock(&self.privacy) = PrivacySettings::default();
        lock(&self.channels).clear();
        lock(&self.channel_posts).clear();
        lock(&self.incoming_calls).clear();
        lock(&self.interactive_guard).clear();
        self.reset_linking();
        self.reset_server_clock();
        self.store.set_clock_offset_secs(0);
        self.offline_flush_requested.store(false, Ordering::Release);
        self.clear_integrity_check();
        self.clear_offline_claims();
    }

    pub fn reset_and_emit_sanitized_settings(&self) {
        let mut settings = self.store.load_settings().unwrap_or_else(|_| self.settings());
        settings.reset_account_scoped();
        *lock(&self.settings_load_error) = None;
        self.set_settings(settings);
    }

    pub fn try_clear_quarantine(&self) -> bool {
        match self.store.get_wipe_flags() {
            Ok(flags) if !flags.any() => {
                self.set_quarantined(false);
                true
            }
            Ok(_) => false,
            Err(error) => {
                tracing::warn!(%error, "could not read wipe flags before clearing quarantine");
                false
            }
        }
    }

    pub fn wipe_with_session(&self, session_db: Option<&Path>) -> bool {
        let wiped = {
            let _guard = lock(&self.writes);
            self.advance_wipe_epoch();
            let result = if session_db.is_some() {
                self.store.clear_account_data()
            } else {
                self.store.clear_account_data_keeping_session()
            };
            match result {
                Ok(()) => true,
                Err(error) => {
                    self.record_storage_failure();
                    tracing::warn!(%error, "storage operation failed");
                    self.error(None, "Couldn't erase local data. Try again.");
                    false
                }
            }
        };
        if !wiped {
            return false;
        }
        let session_ok = match session_db {
            Some(session_path) => {
                remove_session_files_checked(session_path)
                    && self.checked(self.store.clear_wipe_session()).is_some()
            }
            None => true,
        };
        let media_wipe_ok = clean_pending_wipe_disk(&self.cache_dir, &self.media_dir, None);
        self.clear_in_memory_account_state();
        let media_ok = media_wipe_ok && self.checked(self.store.clear_wipe_media()).is_some();
        let all_ok = session_ok && media_ok;
        if all_ok {
            self.reset_and_emit_sanitized_settings();
        }
        all_ok
    }

    pub fn begin_offline_flush(&self) -> Option<OfflineFlushGuard<'_>> {
        self.offline_flush_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| OfflineFlushGuard(&self.offline_flush_active))
    }

    pub fn account_owner_mismatch(
        &self,
        pn: Option<&Jid>,
        lid: Option<&Jid>,
    ) -> Result<Option<AccountSwitchPrompt>, ()> {
        let pn_str = pn.map(Jid::to_non_ad_string).filter(|s| !s.is_empty());
        let lid_str = lid.map(Jid::to_non_ad_string).filter(|s| !s.is_empty());
        if pn_str.is_none() && lid_str.is_none() {
            return Ok(None);
        }
        let existing = self.checked(self.store.get_account_owner()).ok_or(())?;
        let Some(existing) = existing.filter(|owner| !owner.is_empty()) else {
            return Ok(None);
        };
        if existing.matches(pn_str.as_deref(), lid_str.as_deref()) {
            return Ok(None);
        }
        let incoming = AccountOwner {
            pn: pn_str,
            lid: lid_str,
        };
        Ok(Some(AccountSwitchPrompt {
            previous_label: mask_owner_label(&existing),
            new_label: mask_owner_label(&incoming),
        }))
    }

    pub fn ensure_account_owner(&self, pn: Option<&Jid>, lid: Option<&Jid>) -> AccountOwnerOutcome {
        let pn_str = pn.map(Jid::to_non_ad_string).filter(|s| !s.is_empty());
        let lid_str = lid.map(Jid::to_non_ad_string).filter(|s| !s.is_empty());
        if pn_str.is_none() && lid_str.is_none() {
            return AccountOwnerOutcome::Matched;
        }
        let Some(existing) = self.checked(self.store.get_account_owner()) else {
            return AccountOwnerOutcome::WipeFailed;
        };
        if let Some(existing) = existing.as_ref().filter(|owner| !owner.is_empty())
            && !existing.matches(pn_str.as_deref(), lid_str.as_deref())
        {
            tracing::warn!("linked WhatsApp account changed; wiping local account data");
            let wiped = self.wipe();
            if !wiped {
                return AccountOwnerOutcome::WipeFailed;
            }
            let owner = AccountOwner {
                pn: pn_str,
                lid: lid_str,
            };
            let _ = self.checked(self.store.set_account_owner(&owner));
            return AccountOwnerOutcome::Switched;
        }
        let merged = match existing {
            Some(mut owner) => {
                let mut changed = false;
                if pn_str.is_some() && owner.pn != pn_str {
                    owner.pn = pn_str;
                    changed = true;
                }
                if lid_str.is_some() && owner.lid != lid_str {
                    owner.lid = lid_str;
                    changed = true;
                }
                changed.then_some(owner)
            }
            None => Some(AccountOwner {
                pn: pn_str,
                lid: lid_str,
            }),
        };
        if let Some(owner) = merged {
            let _ = self.checked(self.store.set_account_owner(&owner));
        }
        self.set_own(pn, lid);
        AccountOwnerOutcome::Matched
    }
}

pub fn set_last(chat: &mut ChatSummary, message: &MessageItem) {
    chat.last_message_preview = if message.deleted {
        "This message was deleted".to_owned()
    } else {
        message.preview()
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
mod clock;
mod fence;
mod interactive_guard;
mod linking;
mod messages;
mod paths;
mod quick_replies;

use self::clock::ServerClockState;
pub use self::assets::MEDIA_CACHE_MAX_BYTES;
#[allow(unused_imports)]
pub use self::fence::{BlockingDbGuard, HistoryImportGuard, OfflineClaimGuard};
use self::fence::UPLOAD_MEMORY_LIMIT_MIB;
pub use self::interactive_guard::*;
pub use self::linking::*;
#[allow(unused_imports)]
pub use self::messages::UploadingGuard;
pub(crate) use self::paths::{
    clean_pending_wipe_disk, finish_pending_wipe_before_init, remove_session_files_checked,
};
pub use self::paths::jid_of;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_wave2;
#[cfg(test)]
mod tests_wave3;
