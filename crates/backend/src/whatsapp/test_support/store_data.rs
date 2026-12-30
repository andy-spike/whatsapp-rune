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
    pub(crate) drafts: BTreeMap<ChatId, ChatDraft>,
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

    pub(crate) fn update_body_and_mentions_at_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        body: &str,
        mentions: Option<&[Mention]>,
        edited_at: i64,
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.get(&key).is_some_and(|m| !m.deleted && !m.view_once) {
            return Ok(false);
        }
        if edited_at > 0 && data.edited_at.get(&key).is_some_and(|cur| *cur > edited_at) {
            return Ok(false);
        }
        if let Some(msg) = data.messages.get_mut(&key) {
            match &mut msg.kind {
                MessageKind::Text(text) => body.clone_into(text),
                MessageKind::Image { caption, .. }
                | MessageKind::Video { caption, .. }
                | MessageKind::Document { caption, .. } => {
                    *caption = (!body.is_empty()).then(|| body.to_owned());
                }
                _ => return Ok(true),
            }
            if let Some(mentions) = mentions {
                msg.mentions = mentions.to_vec();
            }
            msg.edited = true;
        }
        if edited_at > 0 {
            let slot = data.edited_at.entry(key).or_insert(0);
            *slot = (*slot).max(edited_at);
        }
        Ok(true)
    }

    pub(crate) fn get_draft_impl(&self, chat: &ChatId) -> Result<Option<ChatDraft>> {
        let now = self.effective_now_impl();
        let data = self.data();
        let Some(mut draft) = data.drafts.get(chat).cloned() else {
            return Ok(None);
        };
        hide_expired_draft_quote_in_mem(&data, chat, &mut draft, now);
        Ok(Some(draft))
    }

    pub(crate) fn list_drafts_impl(&self) -> Result<Vec<DraftEntry>> {
        let now = self.effective_now_impl();
        let data = self.data();
        let mut out = Vec::new();
        for (chat_id, stored) in &data.drafts {
            let mut draft = stored.clone();
            hide_expired_draft_quote_in_mem(&data, chat_id, &mut draft, now);
            if !draft.is_empty() {
                out.push(DraftEntry {
                    chat_id: chat_id.clone(),
                    draft,
                });
            }
        }
        out.sort_by(|a, b| {
            b.draft
                .updated_at
                .cmp(&a.draft.updated_at)
                .then_with(|| a.chat_id.cmp(&b.chat_id))
        });
        Ok(out)
    }

    pub(crate) fn delete_message_collecting_quotes_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let key = (chat.clone(), id.clone());
        let now = self.effective_now_impl();
        let mut data = self.data();
        data.receipts.retain(|(c, m, _), _| !(c == chat && m == id));
        data.raw.remove(&key);
        data.media_sha256.remove(&key);
        data.row_ids.remove(&key);
        data.message_labels.retain(|(c, m, _)| !(c == chat && m == id));
        let removed = data.messages.remove(&key).is_some();
        let mut redacted = Vec::new();
        if removed {
            data.deleted_tombstones
                .entry(key)
                .and_modify(|cur| *cur = (*cur).max(now))
                .or_insert(now);
            redacted = redact_replies_in_mem(&mut data, chat, id, "This message was deleted");
            scrub_raw_quotes_for_pairs(&mut data, &redacted);
        }
        Ok((removed, redacted))
    }

    pub(crate) fn clear_messages_before_collecting_quotes_impl(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<(usize, Vec<(ChatId, MessageId)>)> {
        let mut data = self.data();
        let before = data.messages.len();
        let mut removed_ids = Vec::new();
        data.messages.retain(|(c, id), m| {
            let remove = c == chat && m.timestamp <= up_to_ts && (delete_starred || !m.starred);
            if remove {
                removed_ids.push(id.clone());
            }
            !remove
        });
        data.receipts
            .retain(|(c, id, _), _| !(c == chat && removed_ids.contains(id)));
        let removed_set: std::collections::HashSet<&MessageId> = removed_ids.iter().collect();
        let mut redacted = std::collections::BTreeSet::new();
        for id in &removed_ids {
            for pair in redact_replies_in_mem(&mut data, chat, id, "This message was deleted") {
                if !(&pair.0 == chat && removed_set.contains(&pair.1)) {
                    redacted.insert(pair);
                }
            }
        }
        let redacted_vec: Vec<_> = redacted.into_iter().collect();
        scrub_raw_quotes_for_pairs(&mut data, &redacted_vec);
        Ok((before - data.messages.len(), redacted_vec))
    }

    pub(crate) fn strip_raw_message_quote_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(raw) = data.raw.get(&key).cloned() else {
            return Ok(false);
        };
        match crate::storage::sqlite::scrub_quoted_message_from_raw_proto(&raw) {
            crate::storage::sqlite::RawQuoteScrub::Unchanged => Ok(false),
            crate::storage::sqlite::RawQuoteScrub::Scrubbed(bytes) => {
                data.raw.insert(key, bytes);
                Ok(true)
            }
            crate::storage::sqlite::RawQuoteScrub::Undecodable => {
                data.raw.remove(&key);
                Ok(true)
            }
        }
    }
}

fn scrub_raw_quotes_for_pairs(data: &mut Data, pairs: &[(ChatId, MessageId)]) {
    for pair in pairs {
        if let Some(raw) = data.raw.get(pair).cloned() {
            match crate::storage::sqlite::scrub_quoted_message_from_raw_proto(&raw) {
                crate::storage::sqlite::RawQuoteScrub::Unchanged => {}
                crate::storage::sqlite::RawQuoteScrub::Scrubbed(bytes) => {
                    data.raw.insert(pair.clone(), bytes);
                }
                crate::storage::sqlite::RawQuoteScrub::Undecodable => {
                    data.raw.remove(pair);
                }
            }
        }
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

pub(super) fn target_is_expired_in_mem(data: &Data, chat: &ChatId, id: &MessageId, now: i64) -> bool {
    let key = (chat.clone(), id.clone());
    data.expired_tombstones.contains_key(&key)
        || data.messages.get(&key).is_some_and(|m| message_is_expired(m, now))
}

fn is_redacted_disappearing_quote(quote: &QuotedMessage) -> bool {
    quote.preview == "Disappearing message" && quote.thumbnail_path.is_none()
}

pub(super) fn hide_expired_quote_in_mem(data: &Data, msg: &mut MessageItem, now: i64) {
    let expired = msg.reply_to.as_ref().is_some_and(|quote| {
        if is_redacted_disappearing_quote(quote) {
            return false;
        }
        let target_chat = quote.remote_jid.as_ref().unwrap_or(&msg.chat_id);
        target_is_expired_in_mem(data, target_chat, &quote.message_id, now)
    });
    if expired {
        msg.reply_to = None;
    }
}

pub(super) fn hide_expired_draft_quote_in_mem(
    data: &Data,
    chat: &ChatId,
    draft: &mut ChatDraft,
    now: i64,
) {
    let expired = draft.reply.as_ref().is_some_and(|quote| {
        if is_redacted_disappearing_quote(quote) {
            return false;
        }
        let target_chat = quote.remote_jid.as_ref().unwrap_or(chat);
        target_is_expired_in_mem(data, target_chat, &quote.message_id, now)
    });
    if expired {
        draft.reply = None;
    }
}

pub(super) fn remap_remote_quotes_in_mem(data: &mut Data, from: &ChatId, into: &ChatId) {
    if from == into {
        return;
    }
    for msg in data.messages.values_mut() {
        if let Some(quote) = msg.reply_to.as_mut()
            && quote.remote_jid.as_ref() == Some(from)
        {
            quote.remote_jid = (&msg.chat_id != into).then(|| into.clone());
        }
    }
    for (chat_id, draft) in data.drafts.iter_mut() {
        if let Some(quote) = draft.reply.as_mut()
            && quote.remote_jid.as_ref() == Some(from)
        {
            quote.remote_jid = (chat_id != into).then(|| into.clone());
        }
    }
}

pub(super) fn merge_drafts_in_mem(data: &mut Data, from: &ChatId, into: &ChatId) {
    let Some(source) = data.drafts.remove(from) else {
        return;
    };
    let mut draft = match data.drafts.remove(into) {
        Some(mut target) => {
            if !source.text.is_empty() {
                if target.text.is_empty() {
                    target.text = source.text;
                } else {
                    target.text = format!("{}\n{}", target.text, source.text);
                }
            }
            if target.reply.is_none() {
                target.reply = source.reply;
            }
            for mention in source.mentions {
                if !target.mentions.iter().any(|existing| existing.token == mention.token) {
                    target.mentions.push(mention);
                }
            }
            target.updated_at = target.updated_at.max(source.updated_at);
            target
        }
        None => source,
    };
    draft.updated_at = draft.updated_at.max(0);
    data.drafts.insert(into.clone(), draft);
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
    for (d_chat, draft) in data.drafts.iter_mut() {
        let Some(quote) = draft.reply.as_mut() else { continue; };
        let target_chat = quote.remote_jid.as_ref().unwrap_or(d_chat);
        if target_chat == chat && &quote.message_id == id && (quote.preview != stub || quote.thumbnail_path.is_some()) {
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
        }
    }
    redacted
}

pub(super) fn redact_cross_chat_replies_for_chat_in_mem(
    data: &mut Data,
    deleted_chat: &ChatId,
    stub: &str,
) -> Vec<(ChatId, MessageId)> {
    let mut redacted = Vec::new();
    for ((r_chat, r_id), msg) in data.messages.iter_mut() {
        if r_chat == deleted_chat {
            continue;
        }
        let Some(quote) = msg.reply_to.as_mut() else { continue; };
        if quote.remote_jid.as_ref() == Some(deleted_chat)
            && (quote.preview != stub || quote.thumbnail_path.is_some())
        {
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
            redacted.push((r_chat.clone(), r_id.clone()));
        }
    }
    for draft in data.drafts.values_mut() {
        let Some(quote) = draft.reply.as_mut() else { continue; };
        if quote.remote_jid.as_ref() == Some(deleted_chat)
            && (quote.preview != stub || quote.thumbnail_path.is_some())
        {
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
        }
    }
    redacted
}

pub(super) fn upsert_comment_in_mem(data: &mut Data, comment: &CommentItem) -> bool {
    let key = (comment.chat_id.clone(), comment.parent_message_id.clone(), comment.id.clone());
    let tomb_key = (comment.chat_id.clone(), comment.id.clone());
    if data.deleted_tombstones.contains_key(&tomb_key)
        || data.expired_tombstones.contains_key(&tomb_key)
    {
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
    let mut expired_keys = Vec::new();
    data.community_comments.retain(|_, c| {
        if comment_is_expired(c, now) {
            parents.insert((c.chat_id.clone(), c.parent_message_id.clone()));
            expired_keys.push((c.chat_id.clone(), c.id.clone()));
            false
        } else {
            true
        }
    });
    for key in expired_keys {
        data.expired_tombstones
            .entry(key)
            .and_modify(|cur| *cur = (*cur).max(now))
            .or_insert(now);
    }
    parents.into_iter().collect()
}
