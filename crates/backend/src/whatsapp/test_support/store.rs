#![allow(unused_imports)]
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;

use crate::domain::*;
use crate::storage::*;

use super::store_data::{Data, Key, MemStore};

impl ChatStore for MemStore {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()> {
        let mut data = self.data();
        if !chat.label_ids.is_empty() {
            data.chat_labels
                .insert(chat.id.clone(), chat.label_ids.clone());
        }
        if chat.unread_count == 0 {
            data.marked_unread.remove(&chat.id);
        }
        data.chats.insert(chat.id.clone(), chat.clone());
        Ok(())
    }
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
        let data = self.data();
        let labels = data.chat_labels.clone();
        let mut chats: Vec<_> = data
            .chats
            .values()
            .filter_map(|c| {
                let mut chat = c.clone();
                chat.label_ids = labels.get(&chat.id).cloned().unwrap_or_default();
                filter.matches(&chat).then_some(chat)
            })
            .collect();
        chats.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        Ok(chats)
    }
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>> {
        let data = self.data();
        Ok(data.chats.get(chat).cloned().map(|mut summary| {
            summary.label_ids = data.chat_labels.get(chat).cloned().unwrap_or_default();
            summary
        }))
    }
    fn delete_chat(&self, chat: &ChatId) -> Result<bool> { self.delete_chat_impl(chat) }
    fn merge_chat_atomic(&self, from: &ChatId, into: &ChatId) -> Result<Option<(ChatSummary, bool)>> {
        let result = self.merge_chat_atomic_impl(from, into);
        if from != into && result.is_ok() {
            let mut data = self.data();
            let moved: Vec<(MessageId, i64)> = data.deleted_tombstones.iter().filter(|((c, _), _)| c == from).map(|((_, id), ts)| (id.clone(), *ts)).collect();
            data.deleted_tombstones.retain(|(c, _), _| c != from);
            for (id, ts) in moved { data.deleted_tombstones.entry((into.clone(), id)).and_modify(|cur| *cur = (*cur).max(ts)).or_insert(ts); }
            let moved_exp: Vec<(MessageId, i64)> = data.expired_tombstones.iter().filter(|((c, _), _)| c == from).map(|((_, id), ts)| (id.clone(), *ts)).collect();
            data.expired_tombstones.retain(|(c, _), _| c != from);
            for (id, ts) in moved_exp { data.expired_tombstones.entry((into.clone(), id)).and_modify(|cur| *cur = (*cur).max(ts)).or_insert(ts); }
        }
        result
    }
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        self.clear_messages_before_impl(chat, up_to_ts, delete_starred)
    }
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool> { self.chat(chat, |c| c.pinned = pinned) }
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool> { self.chat(chat, |c| c.muted_until = until) }
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool> { self.chat(chat, |c| c.archived = archived) }
    fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool> { self.set_chat_favorite_impl(chat, favorite) }
    fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()> { self.replace_favorite_chats_impl(chats) }
    fn list_favorite_chat_ids(&self) -> Result<Vec<ChatId>> { self.list_favorite_chat_ids_impl() }
    fn save_deferred_chat_flags(&self, chat: &ChatId, flags: &StoredChatFlags) -> Result<()> { self.save_deferred_chat_flags_impl(chat, flags) }
    fn take_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> { self.take_deferred_chat_flags_impl(chat) }
    fn delete_deferred_chat_flags(&self, chat: &ChatId) -> Result<()> { self.delete_deferred_chat_flags_impl(chat) }
    fn get_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> { self.get_deferred_chat_flags_impl(chat) }
    fn upsert_chat_clearing_deferred(&self, chat: &ChatSummary) -> Result<()> { self.upsert_chat_clearing_deferred_impl(chat) }
    fn set_marked_unread(&self, chat: &ChatId, marked: bool) -> Result<bool> { self.set_marked_unread_impl(chat, marked) }
    fn is_marked_unread(&self, chat: &ChatId) -> Result<bool> { self.is_marked_unread_impl(chat) }
    fn remap_user_in_group_messages(&self, from: &UserId, into: &UserId) -> Result<()> { self.remap_user_in_group_messages_impl(from, into) }
    fn get_app_state_needs_resync(&self) -> Result<bool> { self.get_app_state_needs_resync_impl() }
    fn set_app_state_needs_resync(&self, needs: bool) -> Result<()> { self.set_app_state_needs_resync_impl(needs) }
    fn set_contact_disappearing_default(&self, u: &UserId, d: u32, ts: i64) -> Result<bool> { self.set_contact_disappearing_default_impl(u, d, ts) }
    fn get_contact_disappearing_default(&self, u: &UserId) -> Result<Option<(u32, i64)>> { self.get_contact_disappearing_default_impl(u) }
    fn save_incoming_scheduled_envelope(&self, env: &IncomingScheduledEnvelope) -> Result<()> {
        let key = Self::scheduled_key(env.chat_id.as_str(), &env.reveal_key_id);
        let mut data = self.data();
        match data.incoming_scheduled_envelopes.get_mut(&key) {
            Some(cur)
                if cur.sender_id == env.sender_id
                    && cur.message_id == env.message_id
                    && cur.outgoing == env.outgoing =>
            {
                cur.sender_name.clone_from(&env.sender_name);
                cur.wire_sender.clone_from(&env.wire_sender);
                cur.timestamp = env.timestamp;
                cur.scheduled_at = env.scheduled_at;
                cur.raw_proto.clone_from(&env.raw_proto);
                cur.created_at = env.created_at;
                cur.ephemeral_expiration = env.ephemeral_expiration;
            }
            Some(_) => {}
            None => {
                data.incoming_scheduled_envelopes.insert(key, env.clone());
            }
        }
        Ok(())
    }
    fn get_incoming_scheduled_envelope(&self, k: &str) -> Result<Option<IncomingScheduledEnvelope>> { self.get_incoming_scheduled_envelope_impl(k) }
    fn get_incoming_scheduled_envelope_for_chat(&self, c: &ChatId, k: &str) -> Result<Option<IncomingScheduledEnvelope>> { Ok(self.data().incoming_scheduled_envelopes.get(&Self::scheduled_key(c.as_str(), k)).cloned()) }
    fn list_incoming_scheduled_envelopes_by_key(&self, k: &str) -> Result<Vec<IncomingScheduledEnvelope>> {
        let mut out: Vec<_> = self.data().incoming_scheduled_envelopes.values().filter(|e| e.reveal_key_id == k).cloned().collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.chat_id.cmp(&b.chat_id)));
        Ok(out)
    }
    fn delete_incoming_scheduled_envelope(&self, k: &str) -> Result<bool> { self.delete_incoming_scheduled_envelope_impl(k) }
    fn delete_incoming_scheduled_envelope_for_chat(&self, c: &ChatId, k: &str) -> Result<bool> { Ok(self.data().incoming_scheduled_envelopes.remove(&Self::scheduled_key(c.as_str(), k)).is_some()) }
    fn take_incoming_scheduled_envelope(&self, k: &str) -> Result<Option<IncomingScheduledEnvelope>> { self.take_incoming_scheduled_envelope_impl(k) }
    fn save_pending_scheduled_reveal(&self, r: &PendingScheduledReveal) -> Result<()> { self.save_pending_scheduled_reveal_impl(r) }
    fn get_pending_scheduled_reveal(&self, k: &str) -> Result<Option<PendingScheduledReveal>> { self.get_pending_scheduled_reveal_impl(k) }
    fn get_pending_scheduled_reveal_for_chat(&self, c: &ChatId, k: &str) -> Result<Option<PendingScheduledReveal>> {
        let data = self.data();
        Ok(data.pending_scheduled_reveals.get(&Self::scheduled_key(c.as_str(), k)).or_else(|| data.pending_scheduled_reveals.get(&Self::scheduled_key("", k))).cloned())
    }
    fn delete_pending_scheduled_reveal(&self, k: &str) -> Result<bool> { self.delete_pending_scheduled_reveal_impl(k) }
    fn delete_pending_scheduled_reveal_for_chat(&self, c: Option<&ChatId>, k: &str) -> Result<bool> { Ok(self.data().pending_scheduled_reveals.remove(&Self::scheduled_key(c.map_or("", ChatId::as_str), k)).is_some()) }
    fn take_pending_scheduled_reveal(&self, k: &str) -> Result<Option<PendingScheduledReveal>> { self.take_pending_scheduled_reveal_impl(k) }
    fn get_scheduled_by_reveal(&self, k: &str) -> Result<Option<ScheduledMessageItem>> { self.get_scheduled_by_reveal_impl(k) }
    fn save_scheduled_message(&self, item: &ScheduledMessageItem) -> Result<()> { self.data().scheduled_messages.insert(item.id.clone(), item.clone()); Ok(()) }
    fn list_scheduled_messages(&self, chat: Option<&ChatId>) -> Result<Vec<ScheduledMessageItem>> {
        let mut items: Vec<_> = self.data().scheduled_messages.values().filter(|i| chat.is_none_or(|c| &i.chat_id == c)).cloned().collect();
        items.sort_by(|a, b| a.send_at.cmp(&b.send_at).then_with(|| a.id.cmp(&b.id)));
        Ok(items)
    }
    fn add_pending_read_receipt(&self, c: &ChatId, s: Option<&str>, ids: &[String], at: i64) -> Result<()> { self.add_pending_read_receipt_impl(c, s, ids, at) }
    fn add_pending_read_receipt_with_range(&self, c: &ChatId, s: Option<&str>, ids: &[String], r: Option<&OfflineMessageRange>, at: i64) -> Result<i64> { self.add_pending_read_receipt_with_range_impl(c, s, ids, r, at) }
    fn list_pending_read_receipts(&self) -> Result<Vec<PendingReadReceiptRow>> { self.list_pending_read_receipts_impl() }
    fn delete_pending_read_receipt(&self, id: i64) -> Result<()> { self.delete_pending_read_receipt_impl(id) }
    fn delete_pending_read_receipts_for_chat(&self, c: &ChatId) -> Result<()> { self.delete_pending_read_receipts_for_chat_impl(c) }
    fn add_pending_unread_mark(&self, c: &ChatId, at: i64) -> Result<()> { self.add_pending_unread_mark_impl(c, at) }
    fn list_pending_unread_marks(&self) -> Result<Vec<ChatId>> { self.list_pending_unread_marks_impl() }
    fn delete_pending_unread_mark(&self, c: &ChatId) -> Result<()> { self.delete_pending_unread_mark_impl(c) }
    fn enqueue_offline_action(&self, c: &ChatId, k: &OfflineActionKind, at: i64) -> Result<i64> { self.enqueue_offline_action_impl(c, k, at) }
    fn enqueue_offline_action_with_range(&self, c: &ChatId, k: &OfflineActionKind, r: Option<&OfflineMessageRange>, at: i64) -> Result<i64> { self.enqueue_offline_action_with_range_impl(c, k, r, at) }
    fn list_offline_actions(&self) -> Result<Vec<OfflineQueueItem>> { self.list_offline_actions_impl() }
    fn delete_offline_action(&self, id: i64) -> Result<bool> { self.delete_offline_action_impl(id) }
    fn record_offline_action_attempt(&self, id: i64, e: &str) -> Result<u32> { self.record_offline_action_attempt_impl(id, e) }
    fn delete_offline_send_for_message(&self, c: &ChatId, m: &MessageId) -> Result<usize> { self.delete_offline_send_for_message_impl(c, m) }
    fn has_queued_offline_send(&self, c: &ChatId, m: &MessageId) -> Result<bool> { self.has_queued_offline_send_impl(c, m) }
    fn queued_offline_send_state(&self, c: &ChatId, m: &MessageId) -> Result<Option<bool>> { self.queued_offline_send_state_impl(c, m) }
    fn upsert_community_comment(&self, cm: &CommentItem) -> Result<bool> { self.upsert_community_comment_impl(cm) }
    fn update_community_comment_text(&self, c: &ChatId, id: &MessageId, text: &str) -> Result<Option<MessageId>> { self.update_community_comment_text_impl(c, id, text) }
    fn get_community_comment(&self, c: &ChatId, id: &MessageId) -> Result<Option<CommentItem>> { self.get_community_comment_impl(c, id) }
    fn delete_community_comment(&self, c: &ChatId, id: &MessageId, deleted_at: i64) -> Result<Option<MessageId>> { self.delete_community_comment_impl(c, id, deleted_at) }
    fn list_community_comments(&self, c: &ChatId, p: &MessageId) -> Result<Vec<CommentItem>> { self.list_community_comments_impl(c, p) }
    fn count_community_comments(&self, c: &ChatId) -> Result<Vec<(MessageId, usize)>> { self.count_community_comments_impl(c) }
    fn delete_community_comments_for_chat(&self, c: &ChatId) -> Result<usize> { self.delete_community_comments_for_chat_impl(c) }
    fn update_body_at(&self, c: &ChatId, id: &MessageId, b: &str, at: i64) -> Result<bool> {
        if !self.data().messages.get(&(c.clone(), id.clone())).is_some_and(|m| !m.deleted && !m.view_once) {
            return Ok(false);
        }
        self.update_body_at_impl(c, id, b, at)
    }
    fn restore_message_body(&self, c: &ChatId, id: &MessageId, b: &str, e: bool, at: i64) -> Result<bool> { self.restore_message_body_impl(c, id, b, e, at) }
    fn get_message_edited_at(&self, c: &ChatId, id: &MessageId) -> Result<Option<i64>> { self.get_message_edited_at_impl(c, id) }
    fn set_message_edited_at(&self, c: &ChatId, id: &MessageId, at: i64) -> Result<bool> {
        let mut d = self.data();
        let k = (c.clone(), id.clone());
        if d.messages.contains_key(&k) { d.edited_at.insert(k, at); Ok(true) } else { Ok(false) }
    }
    fn set_reaction_at(&self, c: &ChatId, id: &MessageId, r: &Reaction, ts: i64) -> Result<bool> { self.set_reaction_at_impl(c, id, r, ts) }
    fn clear_media_path_returning(&self, p: &Path) -> Result<Vec<(ChatId, MessageId)>> { self.clear_media_path_returning_impl(p) }
    fn list_pending_mutation_targets_for_existing_messages(&self) -> Result<Vec<(ChatId, MessageId)>> { self.list_pending_mutation_targets_for_existing_messages_impl() }
    fn set_chat_locked(&self, chat: &ChatId, locked: bool) -> Result<bool> {
        self.chat(chat, |c| c.locked = locked)
    }
    fn list_labels(&self) -> Result<Vec<ChatLabel>> {
        let mut labels: Vec<ChatLabel> = self.data().labels.values().cloned().collect();
        labels.sort_by(|a, b| {
            a.order_index
                .cmp(&b.order_index)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(labels)
    }
    fn upsert_label(&self, label: &ChatLabel) -> Result<()> {
        self.data().labels.insert(label.id.clone(), label.clone());
        Ok(())
    }
    fn delete_label(&self, label_id: &str) -> Result<()> { self.delete_label_impl(label_id) }
    fn set_message_label(&self, chat: &ChatId, id: &MessageId, label_id: &str, labeled: bool) -> Result<bool> { self.set_message_label_impl(chat, id, label_id, labeled) }
    fn set_chat_label(&self, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()> {
        let mut data = self.data();
        let labels = data.chat_labels.entry(chat.clone()).or_default();
        if labeled {
            if !labels.iter().any(|id| id == label_id) {
                labels.push(label_id.to_owned());
            }
        } else {
            labels.retain(|id| id != label_id);
        }
        labels.sort();
        Ok(())
    }
    fn replace_labels_snapshot(&self, labels: &[ChatLabel], memberships: &[(ChatId, String)]) -> Result<()> { self.replace_labels_snapshot_impl(labels, memberships) }
    fn list_quick_replies(&self) -> Result<Vec<QuickReply>> { self.quick_reply_list() }
    fn upsert_quick_reply(&self, reply: &QuickReply) -> Result<()> { self.quick_reply_upsert(reply) }
    fn delete_quick_reply(&self, id: &str) -> Result<()> { self.quick_reply_delete(id) }

    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        let mut data = self.data();
        if count == 0 {
            data.marked_unread.remove(chat);
        }
        Ok(data.chats.get_mut(chat).map(|c| c.unread_count = count).is_some())
    }
    fn set_chat_ephemeral(&self, chat: &ChatId, secs: u32) -> Result<bool> {
        self.chat(chat, |c| c.ephemeral_expiration = secs)
    }
    fn set_chat_pinned_message(
        &self,
        chat: &ChatId,
        id: Option<&MessageId>,
        until: Option<i64>,
    ) -> Result<bool> {
        self.chat(chat, |c| {
            c.pinned_message_id = id.cloned();
            c.pinned_until = until;
        })
    }
    fn set_chat_pinned_messages(&self, chat: &ChatId, pins: &[ChatPin]) -> Result<bool> {
        self.chat(chat, |c| { c.pinned_messages = pins.to_vec(); c.sync_legacy_pin() })
    }
    fn set_chat_notify_for(&self, chat: &ChatId, notify_for: ChatNotify) -> Result<bool> {
        self.chat(chat, |c| c.notify_for = notify_for)
    }
    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        let key = (message.chat_id.clone(), message.id.clone());
        let mut data = self.data();
        Self::assign_row_id(&mut data, &key);
        let mut stored = message.clone();
        if let Some(existing) = data.messages.get(&key) { stored.seq = existing.seq; } else { data.next_seq = data.next_seq.saturating_add(1); stored.seq = data.next_seq; }
        data.messages.insert(key, stored);
        Ok(())
    }
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()> { messages.iter().try_for_each(|m| self.upsert_message(m)) }
    fn save_draft(&self, chat: &ChatId, draft: &ChatDraft) -> Result<()> { self.data().drafts.insert(chat.clone(), draft.clone()); Ok(()) }
    fn delete_draft(&self, chat: &ChatId) -> Result<bool> { Ok(self.data().drafts.remove(chat).is_some()) }
    fn get_draft(&self, chat: &ChatId) -> Result<Option<ChatDraft>> { self.get_draft_impl(chat) }
    fn list_drafts(&self) -> Result<Vec<DraftEntry>> { self.list_drafts_impl() }
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let now = self.effective_now_impl();
        let data = self.data();
        let mut list: Vec<_> = data
            .messages
            .values()
            .filter(|m| &m.chat_id == chat && before.is_none_or(|b| m.cursor() < *b))
            .cloned()
            .collect();
        for msg in &mut list {
            Self::attach_message_labels_mem(&data, msg);
            super::store_data::hide_expired_quote_in_mem(&data, msg, now);
        }
        list.sort_by_key(MessageItem::cursor);
        list.drain(..list.len().saturating_sub(limit));
        Ok(list)
    }
    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        self.list_messages_around_impl(chat, id, limit)
    }
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        let now = self.effective_now_impl();
        let data = self.data();
        Ok(data.messages.get(&(chat.clone(), id.clone())).cloned().map(|mut msg| {
            Self::attach_message_labels_mem(&data, &mut msg);
            super::store_data::hide_expired_quote_in_mem(&data, &mut msg, now);
            msg
        }))
    }
    fn has_nearby_call_message(
        &self,
        chat_id: &ChatId,
        timestamp: i64,
        is_video: bool,
        outgoing: bool,
    ) -> Result<bool> {
        let lower = timestamp.saturating_sub(15);
        let upper = timestamp.saturating_add(15);
        let data = self.data();
        Ok(data.messages.values().any(|message| {
            &message.chat_id == chat_id
                && !message.deleted
                && message.outgoing == outgoing
                && message.timestamp >= lower
                && message.timestamp <= upper
                && matches!(
                    &message.kind,
                    MessageKind::Call {
                        is_video: existing,
                        ..
                    } if *existing == is_video
                )
        }))
    }
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.delete_message_collecting_quotes_impl(chat, id).map(|(r, _)| r) }
    fn is_message_deleted_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        Ok(self.data().deleted_tombstones.contains_key(&(chat.clone(), id.clone())))
    }
    fn list_deleted_tombstones(&self, chat: &ChatId) -> Result<std::collections::HashSet<MessageId>> {
        Ok(self.data().deleted_tombstones.keys().filter(|(c, _)| c == chat).map(|(_, id)| id.clone()).collect())
    }
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.message(chat, id, |m| m.deleted = true) }
    fn scrub_deleted_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.scrub_deleted_message_impl(chat, id) }
    fn scrub_deleted_message_collecting_quotes(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> { self.scrub_deleted_message_collecting_quotes_impl(chat, id) }
    fn scrub_all_deleted_messages(&self) -> Result<usize> { self.scrub_all_deleted_messages_impl() }
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool> {
        self.message(chat, id, |m| {
            m.kind = MessageKind::Text(body.into());
            m.edited = true;
        })
    }
    fn update_message_kind(
        &self,
        chat: &ChatId,
        id: &MessageId,
        kind: &MessageKind,
    ) -> Result<bool> {
        self.message(chat, id, |message| message.kind = kind.clone())
    }
    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool> {
        self.message(chat, id, |m| m.timestamp = timestamp)
    }
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool> {
        self.message(chat, id, |m| m.receipt = m.receipt.advance(receipt))
    }
    fn record_message_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool> {
        self.record_message_receipt_impl(chat, id, user, receipt, played, at)
    }
    fn list_message_receipts(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Vec<MessageReceiptEntry>> {
        let mut list: Vec<_> = self
            .data()
            .receipts
            .iter()
            .filter(|((c, m, _), _)| c == chat && m == id)
            .map(|(_, entry)| entry.clone())
            .collect();
        list.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        Ok(list)
    }
    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        if let Some(msg) = data.messages.get_mut(&(chat.clone(), id.clone()))
            && msg.outgoing
            && matches!(msg.receipt, ReceiptState::Pending | ReceiptState::Sent)
        {
            msg.receipt = ReceiptState::Failed;
            return Ok(true);
        }
        Ok(false)
    }
    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize> {
        let mut count = 0;
        for ((c, _), msg) in &mut self.data().messages {
            if c == chat && !msg.outgoing && msg.receipt != ReceiptState::Read {
                msg.receipt = ReceiptState::Read;
                count += 1;
            }
        }
        Ok(count)
    }
    fn mark_incoming_read_up_to(&self, chat: &ChatId, up_to_ts: i64) -> Result<usize> {
        let mut count = 0;
        for ((c, _), msg) in &mut self.data().messages {
            if c == chat
                && !msg.outgoing
                && msg.receipt != ReceiptState::Read
                && msg.timestamp <= up_to_ts
            {
                msg.receipt = ReceiptState::Read;
                count += 1;
            }
        }
        Ok(count)
    }
    fn count_unread_incoming_after(&self, chat: &ChatId, after_ts: i64) -> Result<u32> {
        let data = self.data();
        let count = data
            .messages
            .values()
            .filter(|msg| {
                &msg.chat_id == chat
                    && !msg.outgoing
                    && !msg.deleted
                    && msg.receipt != ReceiptState::Read
                    && msg.timestamp > after_ts
            })
            .count();
        Ok(count as u32)
    }
    fn fail_all_pending_outgoing(&self) -> Result<usize> { self.fail_all_pending_outgoing_impl() }
    fn save_pending_mutation(&self, mutation: &PendingMutation) -> Result<()> {
        let mut data = self.data();
        let duplicate = data.pending_mutations.iter().any(|(_, m)| {
            m.chat_id == mutation.chat_id && m.target_id == mutation.target_id
                && m.author_id == mutation.author_id && m.from_me == mutation.from_me
                && m.kind == mutation.kind
        });
        if !duplicate {
            data.next_pending_mutation_seq = data.next_pending_mutation_seq.saturating_add(1);
            let seq = data.next_pending_mutation_seq;
            data.pending_mutations.push((seq, mutation.clone()));
        }
        Ok(())
    }
    fn list_pending_mutations(&self, chat: &ChatId, target: &MessageId) -> Result<Vec<(i64, PendingMutation)>> {
        let mut list: Vec<_> = self.data().pending_mutations.iter().filter(|(_, m)| &m.chat_id == chat && &m.target_id == target).cloned().collect();
        list.sort_by_key(|(seq, m)| (m.timestamp, *seq));
        Ok(list)
    }
    fn delete_pending_mutations_by_seq(&self, seqs: &[i64]) -> Result<usize> {
        let mut data = self.data();
        let before = data.pending_mutations.len();
        data.pending_mutations.retain(|(seq, _)| !seqs.contains(seq));
        Ok(before - data.pending_mutations.len())
    }
    fn take_pending_mutations(&self, chat: &ChatId, target: &MessageId) -> Result<Vec<PendingMutation>> {
        let mut data = self.data();
        let mut taken = Vec::new();
        data.pending_mutations.retain(|(seq, m)| {
            if &m.chat_id == chat && &m.target_id == target { taken.push((*seq, m.clone())); false } else { true }
        });
        taken.sort_by_key(|(seq, m)| (m.timestamp, *seq));
        Ok(taken.into_iter().map(|(_, m)| m).collect())
    }
    fn prune_pending_mutations_before(&self, cutoff_ts: i64) -> Result<usize> {
        let mut data = self.data();
        let before = data.pending_mutations.len();
        data.pending_mutations.retain(|(_, m)| !(m.timestamp > 0 && m.timestamp < cutoff_ts));
        Ok(before - data.pending_mutations.len())
    }
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool> {
        self.message(chat, id, |m| {
            m.reactions.retain(|r| r.sender_id != reaction.sender_id);
            if !reaction.emoji.is_empty() {
                m.reactions.push(reaction.clone());
            }
        })
    }
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool> {
        self.message(chat, id, |m| m.starred = starred)
    }
    fn set_message_kept(&self, chat: &ChatId, id: &MessageId, kept: bool) -> Result<bool> {
        self.message(chat, id, |m| m.kept = kept)
    }
    fn mark_view_once_opened(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.mark_view_once_opened_collecting_quotes(chat, id).map(|(c, _)| c) }
    fn scrub_view_once_media(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.scrub_view_once_media_collecting_quotes(chat, id).map(|(c, _)| c) }
    fn scrub_opened_view_once_messages(&self) -> Result<usize> { self.scrub_opened_view_once_messages_impl() }
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.get(&key).is_some_and(|m| !m.deleted && !m.view_once_opened) {
            return Ok(false);
        }
        Self::assign_row_id(&mut data, &key);
        data.raw.insert(key, raw.to_vec());
        Ok(true)
    }
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self.data().raw.get(&(chat.clone(), id.clone())).cloned())
    }
    fn set_message_secret(&self, chat: &ChatId, id: &MessageId, secret: &[u8]) -> Result<bool> {
        self.data()
            .message_secrets
            .insert((chat.clone(), id.clone()), secret.to_vec());
        Ok(true)
    }
    fn get_message_secret(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .data()
            .message_secrets
            .get(&(chat.clone(), id.clone()))
            .cloned())
    }
    fn upsert_lid_pn(&self, lid: &str, pn: &str) -> Result<()> {
        self.data().lid_pn.insert(lid.to_owned(), pn.to_owned());
        Ok(())
    }
    fn load_lid_pn_map(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .data()
            .lid_pn
            .iter()
            .map(|(lid, pn)| (lid.clone(), pn.clone()))
            .collect())
    }
    fn set_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &str) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.contains_key(&key) {
            return Ok(false);
        }
        data.wire_senders.insert(key, sender.to_owned());
        Ok(true)
    }
    fn get_wire_sender(&self, chat: &ChatId, id: &MessageId) -> Result<Option<String>> {
        Ok(self
            .data()
            .wire_senders
            .get(&(chat.clone(), id.clone()))
            .cloned())
    }
    fn search_messages(&self, _: &str, _: Option<&ChatId>, _: usize) -> Result<Vec<SearchHit>> {
        Ok(Vec::new())
    }
    fn search_messages_filtered(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        self.search_messages_filtered_impl(query, chat, filter, limit)
    }
    fn list_starred_messages(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        self.list_starred_messages_impl(chat, limit)
    }
    fn list_chat_gallery(&self, chat: &ChatId, limit: usize) -> Result<Vec<MessageItem>> {
        self.list_chat_gallery_impl(chat, limit)
    }
    fn find_message_on_or_after(&self, chat: &ChatId, timestamp: i64) -> Result<Option<MessageId>> {
        let data = self.data();
        let mut messages: Vec<&MessageItem> = data
            .messages
            .values()
            .filter(|m| &m.chat_id == chat && !m.deleted)
            .collect();
        messages.sort_by_key(|m| m.cursor());
        if let Some(next) = messages.iter().find(|m| m.timestamp >= timestamp) {
            return Ok(Some(next.id.clone()));
        }
        Ok(messages
            .iter()
            .rev()
            .find(|m| m.timestamp < timestamp)
            .map(|m| m.id.clone()))
    }
    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()> {
        self.data()
            .contacts
            .insert(contact.id.clone(), contact.clone());
        Ok(())
    }
    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>> {
        Ok(self.data().contacts.get(id).cloned())
    }
    fn list_contacts(&self) -> Result<Vec<ContactInfo>> {
        let mut contacts: Vec<ContactInfo> = self.data().contacts.values().cloned().collect();
        contacts.sort_by(|a, b| {
            let (a_name, b_name) = (a.display_name(), b.display_name());
            a_name
                .starts_with('+')
                .cmp(&b_name.starts_with('+'))
                .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(contacts)
    }
    fn upsert_group(&self, group: &GroupInfo) -> Result<()> {
        self.data().groups.insert(group.id.clone(), group.clone());
        Ok(())
    }
    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>> {
        Ok(self.data().groups.get(id).cloned())
    }
    fn list_common_groups(&self, user: &UserId) -> Result<Vec<GroupInfo>> {
        let mut groups: Vec<GroupInfo> = self
            .data()
            .groups
            .values()
            .filter(|group| group.participants.iter().any(|p| &p.id == user))
            .cloned()
            .collect();
        groups.sort_by_key(|group| group.subject.to_lowercase());
        Ok(groups)
    }
    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        _: Option<&Path>,
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(m) = data.messages.get_mut(&key).filter(|m| !m.deleted && !m.view_once_opened) else {
            return Ok(false);
        };
        if let Some(media) = m.kind.media_mut() {
            media.status = status.clone();
            if let Some(path) = local_path {
                media.local_path = Some(path.into());
            }
        }
        Ok(true)
    }
    fn set_media_sha256(&self, chat: &ChatId, id: &MessageId, sha256: &[u8]) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.get(&key).is_some_and(|m| !m.view_once) { return Ok(false); }
        data.media_sha256.insert(key, sha256.to_vec());
        Ok(true)
    }
    fn set_media_sha256_batch(&self, entries: &[(ChatId, MessageId, Vec<u8>)]) -> Result<usize> {
        let mut data = self.data();
        let mut updated = 0usize;
        for (chat, id, sha256) in entries {
            let key = (chat.clone(), id.clone());
            if data.messages.get(&key).is_some_and(|m| !m.view_once) {
                data.media_sha256.insert(key, sha256.clone());
                updated += 1;
            }
        }
        Ok(updated)
    }
    fn find_media_by_sha256(&self, sha256: &[u8], exclude_chat: &ChatId, exclude_id: &MessageId, limit: usize) -> Result<Vec<MediaShaSibling>> {
        let data = self.data();
        let mut siblings: Vec<MediaShaSibling> = data.messages.iter().filter(|((chat, id), message)| {
            !(chat == exclude_chat && id == exclude_id)
                && !message.view_once
                && !message.deleted
                && (chat == exclude_chat || !data.chats.get(chat).is_some_and(|c| c.locked))
                && data.media_sha256.get(&(chat.clone(), id.clone())).is_some_and(|stored| stored.as_slice() == sha256)
        }).filter_map(|(key, message)| {
            let local_path = message.kind.media().and_then(|m| m.local_path.clone());
            let raw_proto = data.raw.get(key).cloned();
            (local_path.is_some() || raw_proto.is_some()).then(|| MediaShaSibling { chat_id: key.0.clone(), message_id: key.1.clone(), local_path, raw_proto, timestamp: message.timestamp })
        }).collect();
        siblings.sort_by_key(|a| std::cmp::Reverse((a.local_path.is_some(), a.timestamp)));
        siblings.truncate(limit);
        Ok(siblings)
    }
    fn list_unindexed_media_raw(&self, limit: usize) -> Result<Vec<(ChatId, MessageId, Vec<u8>)>> {
        let data = self.data();
        let mut rows: Vec<(i64, ChatId, MessageId, Vec<u8>)> = data.messages.iter().filter(|(key, message)| {
            message.kind.media().is_some() && !message.view_once && !data.media_sha256.contains_key(*key) && data.raw.contains_key(*key)
        }).map(|(key, _)| (data.row_ids.get(key).copied().unwrap_or(0), key.0.clone(), key.1.clone(), data.raw.get(key).cloned().unwrap_or_default())).collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.0));
        Ok(rows.into_iter().take(limit).map(|(_, chat, id, raw)| (chat, id, raw)).collect())
    }
    fn list_unindexed_media_raw_after(&self, after_row_id: i64, limit: usize) -> Result<Vec<UnindexedMediaRawRow>> {
        let data = self.data();
        let mut rows: Vec<(i64, ChatId, MessageId, Vec<u8>)> = data.messages.iter().filter(|(key, message)| {
            message.kind.media().is_some() && !message.view_once && !data.media_sha256.contains_key(*key) && data.raw.contains_key(*key)
        }).filter_map(|(key, _)| {
            let row_id = data.row_ids.get(key).copied()?;
            (row_id > after_row_id).then(|| (row_id, key.0.clone(), key.1.clone(), data.raw.get(key).cloned().unwrap_or_default()))
        }).collect();
        rows.sort_by_key(|row| row.0);
        rows.truncate(limit);
        Ok(rows)
    }
    fn upsert_status(&self, item: &StatusItem, raw_proto: Option<&[u8]>) -> Result<()> { self.upsert_status_impl(item, raw_proto) }
    fn delete_status(&self, id: &MessageId) -> Result<bool> { self.delete_status_impl(id) }
    fn delete_status_for_author(&self, id: &MessageId, author: &UserId, outgoing: bool) -> Result<bool> { self.delete_status_for_author_impl(id, author, outgoing) }
    fn list_active_statuses(&self, since_ts: i64) -> Result<Vec<StatusItem>> { self.list_active_statuses_impl(since_ts) }
    fn list_statuses_unpruned(&self, since_ts: i64) -> Result<Vec<StatusItem>> { self.list_statuses_unpruned_impl(since_ts) }
    fn mark_status_viewed(&self, id: &MessageId) -> Result<bool> { self.mark_status_viewed_impl(id) }
    fn set_status_muted(&self, user: &UserId, muted: bool) -> Result<()> { self.set_status_muted_impl(user, muted) }
    fn list_muted_status_users(&self) -> Result<Vec<UserId>> { self.list_muted_status_users_impl() }
    fn get_status_raw_proto(&self, id: &MessageId) -> Result<Option<Vec<u8>>> { self.get_status_raw_proto_impl(id) }
    fn update_status_media(&self, id: &MessageId, status: MediaStatus, local_path: Option<&Path>) -> Result<bool> { self.update_status_media_trait_impl(id, status, local_path) }
    fn clear_media_path(&self, path: &Path) -> Result<usize> { self.clear_media_path_impl(path) }
    fn load_settings(&self) -> Result<AppSettings> { Ok(self.data().settings.clone()) }
    fn save_settings(&self, settings: &AppSettings) -> Result<()> { self.data().settings = settings.clone(); Ok(()) }
    fn get_account_owner(&self) -> Result<Option<AccountOwner>> { Ok(self.data().account_owner.clone()) }
    fn set_account_owner(&self, owner: &AccountOwner) -> Result<()> { self.data().account_owner = Some(owner.clone()); Ok(()) }
    fn get_wipe_pending(&self) -> Result<bool> { Ok(self.data().wipe_pending) }
    fn get_wipe_state(&self) -> Result<(bool, bool)> { let d = self.data(); Ok((d.wipe_pending, d.wipe_session)) }
    fn begin_logout_wipe(&self) -> Result<()> { let mut d = self.data(); d.wipe_db = true; d.wipe_session = true; d.wipe_pending = true; Ok(()) }
    fn get_wipe_flags(&self) -> Result<WipeFlags> { let d = self.data(); Ok(WipeFlags { wipe_db: d.wipe_db, wipe_session: d.wipe_session, wipe_media: d.wipe_pending }) }
    fn clear_wipe_session(&self) -> Result<()> { self.data().wipe_session = false; Ok(()) }
    fn clear_wipe_media(&self) -> Result<()> { self.data().wipe_pending = false; Ok(()) }
    fn set_wipe_pending(&self, pending: bool) -> Result<()> { let mut d = self.data(); d.wipe_pending = pending; if !pending { d.wipe_db = false; d.wipe_session = false; } Ok(()) }
    fn get_chat_history_cutoff(&self, chat: &ChatId) -> Result<Option<(i64, i64)>> { Ok(self.data().chat_history_cutoffs.get(chat).copied()) }
    fn set_chat_cleared_before(&self, chat: &ChatId, ts: i64) -> Result<()> { let mut d = self.data(); let e = d.chat_history_cutoffs.entry(chat.clone()).or_default(); e.0 = e.0.max(ts); Ok(()) }
    fn set_chat_deleted_at(&self, chat: &ChatId, ts: i64) -> Result<()> { let mut d = self.data(); let e = d.chat_history_cutoffs.entry(chat.clone()).or_default(); e.1 = e.1.max(ts); Ok(()) }
    fn upsert_call_log(&self, record: &CallRecord) -> Result<()> { self.data().call_logs.insert(record.call_id.clone(), record.clone()); Ok(()) }
    fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>> {
        let data = self.data();
        let mut list: Vec<CallRecord> = data.call_logs.values().cloned().collect();
        list.sort_by(|a, b| b.started_at.cmp(&a.started_at).then_with(|| a.call_id.cmp(&b.call_id)));
        list.truncate(limit);
        Ok(list)
    }
    fn get_call_log(&self, call_id: &str) -> Result<Option<CallRecord>> { Ok(self.data().call_logs.get(call_id).cloned()) }
    fn expire_stale_ongoing_calls(&self, older_than_ts: i64) -> Result<usize> {
        let mut data = self.data();
        let mut expired = 0;
        for record in data.call_logs.values_mut() {
            if record.outcome == CallOutcome::Ongoing && record.started_at < older_than_ts { record.outcome = CallOutcome::Missed; expired += 1; }
        }
        Ok(expired)
    }
    fn delete_call_log(&self, call_id: &str) -> Result<bool> { Ok(self.data().call_logs.remove(call_id).is_some()) }
    fn clear_call_logs(&self) -> Result<()> { self.data().call_logs.clear(); Ok(()) }
    fn set_clock_offset_secs(&self, offset: i64) { self.data().clock_offset_secs = offset; }
    fn effective_now(&self) -> i64 { self.effective_now_impl() }
    fn next_expiration(&self, now: i64) -> Result<Option<i64>> { Ok(super::store_data::next_expiration_in_mem(&self.data(), now)) }
    fn is_message_expired(&self, chat: &ChatId, id: &MessageId, now: i64) -> Result<bool> {
        let data = self.data();
        let key = (chat.clone(), id.clone());
        Ok(data.expired_tombstones.contains_key(&key) || data.messages.get(&key).is_some_and(|m| super::store_data::message_is_expired(m, now)))
    }
    fn delete_expired_message(&self, chat: &ChatId, id: &MessageId, files: &[PendingDeleteFile], now: i64) -> Result<bool> { self.delete_expired_message_collecting_quotes(chat, id, files, now).map(|(d, _)| d) }
    fn delete_expired_message_collecting_quotes(&self, chat: &ChatId, id: &MessageId, _files: &[PendingDeleteFile], now: i64) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.get(&key).is_some_and(|m| super::store_data::message_is_expired(m, now)) { return Ok((false, Vec::new())); }
        data.messages.remove(&key); data.raw.remove(&key); data.media_sha256.remove(&key); data.message_secrets.remove(&key);
        data.community_comments.retain(|(c, p, _), _| !(c == chat && p == id));
        data.expired_tombstones.entry(key).and_modify(|cur| *cur = (*cur).max(now)).or_insert(now);
        let cutoff = now.saturating_sub(180 * 86_400);
        data.expired_tombstones.retain(|_, ts| *ts >= cutoff);
        Ok((true, super::store_data::redact_replies_in_mem(&mut data, chat, id, "Disappearing message")))
    }
    fn clear_account_data(&self) -> Result<()> { wipe_mem(self, true) }
    fn clear_account_data_keeping_session(&self) -> Result<()> { wipe_mem(self, false) }
}
impl ChatStoreExtras for MemStore {
    fn delete_expired_community_comments(&self, now: i64) -> Result<Vec<(ChatId, MessageId)>> { Ok(super::store_data::delete_expired_comments_in_mem(&mut self.data(), now)) }
    fn has_deleted_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { Ok(self.data().deleted_tombstones.contains_key(&(chat.clone(), id.clone()))) }
    fn has_expired_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { Ok(self.data().expired_tombstones.contains_key(&(chat.clone(), id.clone()))) }
    fn set_message_ephemeral_expiration(&self, chat: &ChatId, id: &MessageId, exp: u32) -> Result<bool> {
        let mut d = self.data();
        Ok(d.messages.get_mut(&(chat.clone(), id.clone())).is_some_and(|m| if m.deleted || m.ephemeral_expiration == exp { false } else { m.ephemeral_expiration = exp; true }))
    }
    fn update_body_and_mentions_at(&self, c: &ChatId, id: &MessageId, b: &str, m: &[Mention], at: i64) -> Result<bool> { self.update_body_and_mentions_at_impl(c, id, b, Some(m), at) }
    fn scrub_view_once_media_collecting_quotes(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        if !self.mark_view_once_opened_impl(chat, id)? { return Ok((false, Vec::new())); }
        let mut data = self.data();
        let stub = data.messages.get(&(chat.clone(), id.clone())).map_or("View once message", |m| super::store_data::view_once_stub(&m.kind));
        Ok((true, super::store_data::redact_replies_in_mem(&mut data, chat, id, stub)))
    }
    fn mark_view_once_opened_collecting_quotes(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(msg) = data.messages.get_mut(&key) else { return Ok((false, Vec::new())); };
        msg.view_once_opened = true; msg.link_preview = None;
        if let MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } | MessageKind::Document { caption, .. } | MessageKind::GroupInvite { caption, .. } = &mut msg.kind { *caption = None; }
        if let Some(media) = msg.kind.media_mut() { media.thumbnail_path = None; }
        let stub = super::store_data::view_once_stub(&msg.kind);
        data.raw.remove(&key); data.media_sha256.remove(&key);
        Ok((true, super::store_data::redact_replies_in_mem(&mut data, chat, id, stub)))
    }
    fn delete_message_collecting_quotes(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> { self.delete_message_collecting_quotes_impl(chat, id) }
    fn clear_messages_before_collecting_quotes(&self, chat: &ChatId, up_to_ts: i64, delete_starred: bool) -> Result<(usize, Vec<(ChatId, MessageId)>)> { self.clear_messages_before_collecting_quotes_impl(chat, up_to_ts, delete_starred) }
    fn delete_chat_collecting_quotes(&self, chat: &ChatId) -> Result<(bool, Vec<(ChatId, MessageId)>)> { self.delete_chat_collecting_quotes_impl(chat) }
    fn strip_raw_message_quote(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { self.strip_raw_message_quote_impl(chat, id) }
}
fn wipe_mem(store: &MemStore, wipe_session: bool) -> Result<()> {
    let mut data = store.data(); let mut settings = data.settings.clone(); settings.reset_account_scoped();
    *data = Data { settings, wipe_db: false, wipe_pending: true, wipe_session, ..Data::default() }; Ok(())
}
