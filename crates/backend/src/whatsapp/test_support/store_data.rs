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
    pub(crate) expired_tombstones: HashMap<Key, i64>,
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

pub(super) fn comment_is_expired(c: &CommentItem, now: i64) -> bool {
    if c.ephemeral_expiration == 0 {
        return false;
    }
    let start = if c.ephemeral_start > 0 { c.ephemeral_start } else { c.timestamp };
    start > 0 && start.saturating_add(i64::from(c.ephemeral_expiration)) <= now
}

pub(super) fn message_is_expired(m: &MessageItem, now: i64) -> bool {
    if m.ephemeral_expiration == 0 || m.kept || matches!(m.kind, MessageKind::System(_) | MessageKind::Call { .. }) {
        return false;
    }
    let start = if m.ephemeral_start > 0 { m.ephemeral_start } else { m.timestamp };
    start > 0 && start.saturating_add(i64::from(m.ephemeral_expiration)) <= now
}

pub(super) fn view_once_stub(kind: &MessageKind) -> &'static str {
    match kind {
        MessageKind::Image { .. } => "Photo",
        MessageKind::Video { .. } => "Video",
        MessageKind::Audio { .. } => "Voice message",
        _ => "View once message",
    }
}

pub(super) fn redact_replies_in_mem(data: &mut Data, chat: &ChatId, id: &MessageId, stub: &str) -> Vec<(ChatId, MessageId)> {
    let mut redacted = Vec::new();
    for ((r_chat, r_id), msg) in data.messages.iter_mut() {
        let Some(quote) = msg.reply_to.as_mut() else { continue; };
        let target_chat = quote.remote_jid.as_ref().unwrap_or(r_chat);
        if target_chat == chat && &quote.message_id == id && (quote.preview != stub || quote.thumbnail_path.is_some()) {
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
            redacted.push((r_chat.clone(), r_id.clone()));
        }
    }
    redacted
}

pub(super) fn upsert_comment_in_mem(data: &mut Data, comment: &CommentItem) -> bool {
    let key = (comment.chat_id.clone(), comment.parent_message_id.clone(), comment.id.clone());
    if data.deleted_tombstones.contains_key(&(comment.chat_id.clone(), comment.id.clone())) {
        return false;
    }
    if let Some(existing) = data.community_comments.get_mut(&key) {
        if existing.sender_id != comment.sender_id || existing.outgoing != comment.outgoing {
            return false;
        }
        let next_exp = if existing.ephemeral_expiration > 0 { existing.ephemeral_expiration } else { comment.ephemeral_expiration };
        let next_start = if existing.ephemeral_start > 0 {
            existing.ephemeral_start
        } else if existing.ephemeral_expiration == 0 || (comment.ephemeral_start > 0 && (existing.timestamp <= 0 || comment.ephemeral_start <= existing.timestamp)) {
            comment.ephemeral_start
        } else {
            existing.ephemeral_start
        };
        let changed = existing.sender_name != comment.sender_name
            || existing.timestamp != comment.timestamp
            || existing.text != comment.text
            || existing.ephemeral_expiration != next_exp
            || existing.ephemeral_start != next_start;
        if changed {
            existing.sender_name.clone_from(&comment.sender_name);
            existing.timestamp = comment.timestamp;
            existing.text.clone_from(&comment.text);
            existing.ephemeral_expiration = next_exp;
            existing.ephemeral_start = next_start;
        }
        return changed;
    }
    data.community_comments.insert(key, comment.clone());
    true
}

pub(super) fn next_expiration_in_mem(data: &Data, now: i64) -> Option<i64> {
    let msg_next = data
        .messages
        .values()
        .filter(|m| m.ephemeral_expiration > 0 && !m.kept && !matches!(m.kind, MessageKind::System(_) | MessageKind::Call { .. }))
        .filter_map(|m| {
            let start = if m.ephemeral_start > 0 { m.ephemeral_start } else { m.timestamp };
            let deadline = start.saturating_add(i64::from(m.ephemeral_expiration));
            (start > 0 && deadline > now).then_some(deadline)
        })
        .min();
    let comment_next = data
        .community_comments
        .values()
        .filter(|c| c.ephemeral_expiration > 0)
        .filter_map(|c| {
            let start = if c.ephemeral_start > 0 { c.ephemeral_start } else { c.timestamp };
            let deadline = start.saturating_add(i64::from(c.ephemeral_expiration));
            (start > 0 && deadline > now).then_some(deadline)
        })
        .min();
    match (msg_next, comment_next) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

pub(super) fn delete_expired_comments_in_mem(data: &mut Data, now: i64) -> Vec<(ChatId, MessageId)> {
    let mut parents = std::collections::BTreeSet::new();
    data.community_comments.retain(|_, c| {
        if comment_is_expired(c, now) {
            parents.insert((c.chat_id.clone(), c.parent_message_id.clone()));
            false
        } else {
            true
        }
    });
    parents.into_iter().collect()
}
