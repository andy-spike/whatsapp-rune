use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use crate::domain::*;
use crate::storage::*;

pub(super) type Key = (ChatId, MessageId);

#[derive(Default)]
pub(crate) struct Data {
    pub(crate) chats: BTreeMap<ChatId, ChatSummary>,
    pub(crate) messages: BTreeMap<Key, MessageItem>,
    pub(crate) raw: HashMap<Key, Vec<u8>>,
    pub(crate) media_sha256: HashMap<Key, Vec<u8>>,
    pub(crate) row_ids: HashMap<Key, i64>,
    pub(crate) next_row_id: i64,
    pub(crate) next_seq: i64,
    pub(crate) message_secrets: HashMap<Key, Vec<u8>>,
    pub(crate) receipts: HashMap<(ChatId, MessageId, UserId), MessageReceiptEntry>,
    pub(crate) lid_pn: HashMap<String, String>,
    pub(crate) wire_senders: HashMap<Key, String>,
    pub(crate) contacts: HashMap<UserId, ContactInfo>,
    pub(crate) groups: HashMap<ChatId, GroupInfo>,
    pub(crate) pending_mutations: Vec<(i64, PendingMutation)>,
    pub(crate) next_pending_mutation_seq: i64,
    pub(crate) settings: AppSettings,
    pub(crate) account_owner: Option<AccountOwner>,
    pub(crate) wipe_db: bool,
    pub(crate) wipe_pending: bool,
    pub(crate) wipe_session: bool,
    pub(crate) chat_history_cutoffs: HashMap<ChatId, (i64, i64)>,
    pub(crate) deleted_tombstones: HashMap<Key, i64>,
    pub(crate) labels: BTreeMap<String, ChatLabel>,
    pub(crate) chat_labels: HashMap<ChatId, Vec<String>>,
    pub(crate) message_labels: std::collections::BTreeSet<(ChatId, MessageId, String)>,
    pub(crate) favorite_chats: std::collections::BTreeSet<ChatId>,
    pub(crate) deferred_chat_flags: HashMap<ChatId, StoredChatFlags>,
    pub(crate) status_items: BTreeMap<MessageId, StatusItem>,
    pub(crate) status_raw: HashMap<MessageId, Vec<u8>>,
    pub(crate) status_mutes: std::collections::HashSet<UserId>,
    pub(crate) call_logs: BTreeMap<String, CallRecord>,
    pub(crate) quick_replies: BTreeMap<String, QuickReply>,
    pub(crate) app_state_needs_resync: bool,
    pub(crate) marked_unread: std::collections::HashSet<ChatId>,
    pub(crate) contact_disappearing_defaults: HashMap<UserId, (u32, i64)>,
    pub(crate) incoming_scheduled_envelopes: BTreeMap<String, IncomingScheduledEnvelope>,
    pub(crate) pending_scheduled_reveals: BTreeMap<String, PendingScheduledReveal>,
    pub(crate) pending_read_receipts: Vec<PendingReadReceiptRow>,
    pub(crate) next_pending_read_receipt_id: i64,
    pub(crate) pending_unread_marks: BTreeMap<ChatId, i64>,
    pub(crate) offline_queue: Vec<OfflineQueueItem>,
    pub(crate) next_offline_queue_id: i64,
    pub(crate) community_comments: BTreeMap<(ChatId, MessageId, MessageId), CommentItem>,
    pub(crate) scheduled_messages: BTreeMap<MessageId, ScheduledMessageItem>,
    pub(crate) edited_at: HashMap<Key, i64>,
    pub(crate) reaction_ts: HashMap<(ChatId, MessageId, UserId), (i64, bool)>,
    pub(crate) clock_offset_secs: i64,
}

#[derive(Default)]
pub(crate) struct MemStore(Mutex<Data>);

impl MemStore {
    pub(crate) fn from_default() -> Self {
        Self::default()
    }

    pub(crate) fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.0.lock().unwrap()
    }

    pub(super) fn chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary)) -> Result<bool> {
        Ok(self.data().chats.get_mut(id).map(change).is_some())
    }

    pub(super) fn assign_row_id(data: &mut Data, key: &Key) {
        if data.row_ids.contains_key(key) {
            return;
        }
        data.next_row_id = data.next_row_id.saturating_add(1);
        data.row_ids.insert(key.clone(), data.next_row_id);
    }

    pub(super) fn message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        change: impl FnOnce(&mut MessageItem),
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        Ok(self.data().messages.get_mut(&key).map(change).is_some())
    }
}
