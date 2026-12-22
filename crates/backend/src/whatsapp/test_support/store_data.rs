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
    pub(crate) pending_mutations: Vec<PendingMutation>,
    pub(crate) settings: AppSettings,
    pub(crate) labels: BTreeMap<String, ChatLabel>,
    pub(crate) chat_labels: HashMap<ChatId, Vec<String>>,
    pub(crate) status_items: BTreeMap<MessageId, StatusItem>,
    pub(crate) status_raw: HashMap<MessageId, Vec<u8>>,
    pub(crate) status_mutes: std::collections::HashSet<UserId>,
    pub(crate) call_logs: BTreeMap<String, CallRecord>,
    pub(crate) quick_replies: BTreeMap<String, QuickReply>,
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
