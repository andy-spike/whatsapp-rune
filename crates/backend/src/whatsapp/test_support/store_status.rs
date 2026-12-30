#![allow(unused_imports)]
use std::path::Path;

use crate::domain::*;
use crate::storage::*;

use super::store_data::MemStore;

impl MemStore {
    pub(crate) fn upsert_status_impl(
        &self,
        item: &StatusItem,
        raw_proto: Option<&[u8]>,
    ) -> Result<()> {
        let mut data = self.data();
        let mut stored = item.clone();
        stored.raw_proto = None;
        if let Some(existing) = data.status_items.get(&item.id) {
            if existing.author != item.author || existing.outgoing != item.outgoing {
                return Ok(());
            }
            stored.viewed |= existing.viewed;
            if let (Some(prev), Some(next)) =
                (existing.content.media(), stored.content.media_mut())
            {
                if next.local_path.is_none() && prev.local_path.is_some() {
                    next.local_path = prev.local_path.clone();
                }
                if next.thumbnail_path.is_none() && prev.thumbnail_path.is_some() {
                    next.thumbnail_path = prev.thumbnail_path.clone();
                }
                if matches!(next.status, MediaStatus::NotDownloaded)
                    && prev.status == MediaStatus::Ready
                {
                    next.status = MediaStatus::Ready;
                }
            }
        }
        if let Some(raw) = raw_proto.or(item.raw_proto.as_deref()) {
            data.status_raw.insert(item.id.clone(), raw.to_vec());
        }
        data.status_items.insert(item.id.clone(), stored);
        Ok(())
    }
    pub(crate) fn delete_status_impl(&self, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        data.status_raw.remove(id);
        Ok(data.status_items.remove(id).is_some())
    }
    pub(crate) fn delete_status_for_author_impl(
        &self,
        id: &MessageId,
        author: &UserId,
        outgoing: bool,
    ) -> Result<bool> {
        let mut data = self.data();
        if !data
            .status_items
            .get(id)
            .is_some_and(|item| &item.author == author && item.outgoing == outgoing)
        {
            return Ok(false);
        }
        data.status_raw.remove(id);
        Ok(data.status_items.remove(id).is_some())
    }
    pub(crate) fn mark_status_viewed_impl(&self, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        let Some(item) = data.status_items.get_mut(id) else {
            return Ok(false);
        };
        if item.viewed {
            return Ok(false);
        }
        item.viewed = true;
        Ok(true)
    }
    pub(crate) fn set_status_muted_impl(&self, user: &UserId, muted: bool) -> Result<()> {
        let mut data = self.data();
        if muted {
            data.status_mutes.insert(user.clone());
        } else {
            data.status_mutes.remove(user);
        }
        Ok(())
    }
    pub(crate) fn list_muted_status_users_impl(&self) -> Result<Vec<UserId>> {
        let mut users: Vec<UserId> = self.data().status_mutes.iter().cloned().collect();
        users.sort();
        Ok(users)
    }
    pub(crate) fn list_statuses_unpruned_impl(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        let mut items: Vec<StatusItem> = self.data().status_items.values().filter(|i| i.timestamp >= since_ts).cloned().collect();
        items.sort_by(|a, b| a.author.cmp(&b.author).then_with(|| a.timestamp.cmp(&b.timestamp)).then_with(|| a.id.cmp(&b.id)));
        Ok(items)
    }
    pub(crate) fn get_status_raw_proto_impl(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self.data().status_raw.get(id).cloned())
    }
    pub(crate) fn update_status_media_trait_impl(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        self.update_status_media_impl(id, status, local_path)
    }
    pub(crate) fn get_deferred_chat_flags_impl(
        &self,
        chat: &ChatId,
    ) -> Result<Option<StoredChatFlags>> {
        Ok(self.data().deferred_chat_flags.get(chat).copied())
    }
    pub(crate) fn upsert_chat_clearing_deferred_impl(&self, chat: &ChatSummary) -> Result<()> {
        let mut data = self.data();
        if !chat.label_ids.is_empty() {
            data.chat_labels
                .insert(chat.id.clone(), chat.label_ids.clone());
        }
        if chat.unread_count == 0 {
            data.marked_unread.remove(&chat.id);
        }
        data.chats.insert(chat.id.clone(), chat.clone());
        data.deferred_chat_flags.remove(&chat.id);
        Ok(())
    }
    pub(crate) fn set_marked_unread_impl(&self, chat: &ChatId, marked: bool) -> Result<bool> {
        let mut data = self.data();
        if !data.chats.contains_key(chat) {
            return Ok(false);
        }
        if marked {
            data.marked_unread.insert(chat.clone());
        } else {
            data.marked_unread.remove(chat);
        }
        Ok(true)
    }
    pub(crate) fn is_marked_unread_impl(&self, chat: &ChatId) -> Result<bool> {
        Ok(self.data().marked_unread.contains(chat))
    }
    pub(crate) fn remap_user_in_group_messages_impl(
        &self,
        from_lid: &UserId,
        into_pn: &UserId,
    ) -> Result<()> {
        if from_lid == into_pn {
            return Ok(());
        }
        let mut data = self.data();
        let moved_keys: Vec<_> = data
            .reaction_ts
            .keys()
            .filter(|(_, _, sender)| sender == from_lid)
            .cloned()
            .collect();
        for key in moved_keys {
            let (ts, tombstone) = data.reaction_ts.remove(&key).unwrap();
            let target = (key.0.clone(), key.1.clone(), into_pn.clone());
            if data.reaction_ts.get(&target).is_none_or(|(cur, _)| ts > *cur) {
                data.reaction_ts.insert(target, (ts, tombstone));
            }
        }
        for msg in data.messages.values_mut() {
            if let Some(pos) = msg.reactions.iter().position(|r| &r.sender_id == from_lid) {
                let mut moved = msg.reactions.remove(pos);
                moved.sender_id = into_pn.clone();
                if !msg.reactions.iter().any(|r| &r.sender_id == into_pn) {
                    msg.reactions.push(moved);
                }
            }
        }
        let receipt_keys: Vec<_> = data
            .receipts
            .keys()
            .filter(|(_, _, user)| user == from_lid)
            .cloned()
            .collect();
        for key in receipt_keys {
            let entry = data.receipts.remove(&key).unwrap();
            let target = (key.0.clone(), key.1.clone(), into_pn.clone());
            let slot = data.receipts.entry(target).or_insert(MessageReceiptEntry {
                user_id: into_pn.clone(),
                user_name: None,
                delivered_at: None,
                read_at: None,
                played_at: None,
            });
            slot.delivered_at = match (slot.delivered_at, entry.delivered_at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            slot.read_at = match (slot.read_at, entry.read_at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            slot.played_at = match (slot.played_at, entry.played_at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        Ok(())
    }
    pub(crate) fn get_app_state_needs_resync_impl(&self) -> Result<bool> {
        Ok(self.data().app_state_needs_resync)
    }
    pub(crate) fn set_app_state_needs_resync_impl(&self, needs: bool) -> Result<()> {
        self.data().app_state_needs_resync = needs;
        Ok(())
    }
    pub(crate) fn set_contact_disappearing_default_impl(
        &self,
        user: &UserId,
        duration: u32,
        ts: i64,
    ) -> Result<bool> {
        let mut data = self.data();
        if data
            .contact_disappearing_defaults
            .get(user)
            .is_some_and(|(_, existing)| ts <= *existing)
        {
            return Ok(false);
        }
        data.contact_disappearing_defaults
            .insert(user.clone(), (duration, ts));
        Ok(true)
    }
    pub(crate) fn get_contact_disappearing_default_impl(
        &self,
        user: &UserId,
    ) -> Result<Option<(u32, i64)>> {
        Ok(self.data().contact_disappearing_defaults.get(user).copied())
    }
    pub(crate) fn scheduled_key(chat_id: &str, reveal_key_id: &str) -> String {
        format!("{}:{chat_id}:{reveal_key_id}", chat_id.len())
    }
    pub(crate) fn save_incoming_scheduled_envelope_impl(&self, env: &IncomingScheduledEnvelope) -> Result<()> {
        let key = Self::scheduled_key(env.chat_id.as_str(), &env.reveal_key_id);
        self.data().incoming_scheduled_envelopes.insert(key, env.clone());
        Ok(())
    }
    pub(crate) fn get_incoming_scheduled_envelope_impl(&self, key: &str) -> Result<Option<IncomingScheduledEnvelope>> {
        let mut m: Vec<_> = self.data().incoming_scheduled_envelopes.values().filter(|e| e.reveal_key_id == key).cloned().collect();
        Ok((m.len() == 1).then(|| m.pop()).flatten())
    }
    pub(crate) fn delete_incoming_scheduled_envelope_impl(&self, key: &str) -> Result<bool> {
        let mut data = self.data();
        let keys: Vec<_> = data.incoming_scheduled_envelopes.iter().filter(|(_, e)| e.reveal_key_id == key).map(|(k, _)| k.clone()).collect();
        Ok(keys.len() == 1 && data.incoming_scheduled_envelopes.remove(&keys[0]).is_some())
    }
    pub(crate) fn take_incoming_scheduled_envelope_impl(&self, key: &str) -> Result<Option<IncomingScheduledEnvelope>> {
        let mut data = self.data();
        let keys: Vec<_> = data.incoming_scheduled_envelopes.iter().filter(|(_, e)| e.reveal_key_id == key).map(|(k, _)| k.clone()).collect();
        Ok((keys.len() == 1).then(|| data.incoming_scheduled_envelopes.remove(&keys[0])).flatten())
    }
    pub(crate) fn save_pending_scheduled_reveal_impl(&self, r: &PendingScheduledReveal) -> Result<()> {
        let key = Self::scheduled_key(r.chat_id.as_ref().map_or("", ChatId::as_str), &r.reveal_key_id);
        self.data().pending_scheduled_reveals.insert(key, r.clone());
        Ok(())
    }
    pub(crate) fn get_pending_scheduled_reveal_impl(&self, key: &str) -> Result<Option<PendingScheduledReveal>> {
        let mut m: Vec<_> = self.data().pending_scheduled_reveals.values().filter(|r| r.reveal_key_id == key).cloned().collect();
        Ok((m.len() == 1).then(|| m.pop()).flatten())
    }
    pub(crate) fn delete_pending_scheduled_reveal_impl(&self, key: &str) -> Result<bool> {
        let mut data = self.data();
        let keys: Vec<_> = data.pending_scheduled_reveals.iter().filter(|(_, r)| r.reveal_key_id == key).map(|(k, _)| k.clone()).collect();
        Ok(keys.len() == 1 && data.pending_scheduled_reveals.remove(&keys[0]).is_some())
    }
    pub(crate) fn take_pending_scheduled_reveal_impl(&self, key: &str) -> Result<Option<PendingScheduledReveal>> {
        let mut data = self.data();
        let keys: Vec<_> = data.pending_scheduled_reveals.iter().filter(|(_, r)| r.reveal_key_id == key).map(|(k, _)| k.clone()).collect();
        Ok((keys.len() == 1).then(|| data.pending_scheduled_reveals.remove(&keys[0])).flatten())
    }
    pub(crate) fn get_scheduled_by_reveal_impl(
        &self,
        key: &str,
    ) -> Result<Option<ScheduledMessageItem>> {
        Ok(self
            .data()
            .scheduled_messages
            .values()
            .find(|item| item.reveal_key_id == key)
            .cloned())
    }
    pub(crate) fn add_pending_read_receipt_impl(
        &self,
        chat: &ChatId,
        sender_jid: Option<&str>,
        ids: &[String],
        created_at: i64,
    ) -> Result<()> {
        self.add_pending_read_receipt_with_range_impl(chat, sender_jid, ids, None, created_at)?;
        Ok(())
    }
    pub(crate) fn add_pending_read_receipt_with_range_impl(
        &self,
        chat: &ChatId,
        sender_jid: Option<&str>,
        ids: &[String],
        message_range: Option<&OfflineMessageRange>,
        created_at: i64,
    ) -> Result<i64> {
        let mut data = self.data();
        data.next_pending_read_receipt_id += 1;
        let id = data.next_pending_read_receipt_id;
        data.pending_read_receipts.push(PendingReadReceiptRow {
            id,
            chat_id: chat.clone(),
            sender_jid: sender_jid.map(str::to_owned),
            message_ids: ids.to_vec(),
            message_range: message_range.cloned(),
            created_at,
        });
        Ok(id)
    }
    pub(crate) fn list_pending_read_receipts_impl(&self) -> Result<Vec<PendingReadReceiptRow>> {
        Ok(self.data().pending_read_receipts.clone())
    }
    pub(crate) fn delete_pending_read_receipt_impl(&self, id: i64) -> Result<()> {
        self.data().pending_read_receipts.retain(|row| row.id != id);
        Ok(())
    }
    pub(crate) fn delete_pending_read_receipts_for_chat_impl(&self, chat: &ChatId) -> Result<()> {
        self.data()
            .pending_read_receipts
            .retain(|row| &row.chat_id != chat);
        Ok(())
    }
    pub(crate) fn add_pending_unread_mark_impl(
        &self,
        chat: &ChatId,
        created_at: i64,
    ) -> Result<()> {
        let mut data = self.data();
        data.pending_unread_marks
            .entry(chat.clone())
            .and_modify(|ts| *ts = (*ts).min(created_at))
            .or_insert(created_at);
        Ok(())
    }
    pub(crate) fn list_pending_unread_marks_impl(&self) -> Result<Vec<ChatId>> {
        let mut entries: Vec<_> = self
            .data()
            .pending_unread_marks
            .iter()
            .map(|(chat, ts)| (*ts, chat.clone()))
            .collect();
        entries.sort();
        Ok(entries.into_iter().map(|(_, chat)| chat).collect())
    }
    pub(crate) fn delete_pending_unread_mark_impl(&self, chat: &ChatId) -> Result<()> {
        self.data().pending_unread_marks.remove(chat);
        Ok(())
    }
    pub(crate) fn delete_chat_impl(&self, chat: &ChatId) -> Result<bool> {
        self.delete_chat_collecting_quotes_impl(chat)
            .map(|(deleted, _)| deleted)
    }

    pub(crate) fn delete_chat_collecting_quotes_impl(
        &self,
        chat: &ChatId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let mut data = self.data();
        data.deleted_tombstones.retain(|(c, _), _| c != chat);
        data.expired_tombstones.retain(|(c, _), _| c != chat);
        data.drafts.remove(chat);
        data.messages.retain(|k, _| &k.0 != chat);
        data.raw.retain(|k, _| &k.0 != chat);
        data.media_sha256.retain(|k, _| &k.0 != chat);
        data.row_ids.retain(|k, _| &k.0 != chat);
        data.message_secrets.retain(|k, _| &k.0 != chat);
        data.receipts.retain(|k, _| &k.0 != chat);
        data.wire_senders.retain(|k, _| &k.0 != chat);
        data.pending_mutations.retain(|(_, m)| &m.chat_id != chat);
        data.chat_labels.remove(chat);
        data.favorite_chats.remove(chat);
        data.deferred_chat_flags.remove(chat);
        data.incoming_scheduled_envelopes
            .retain(|_, v| &v.chat_id != chat);
        data.pending_read_receipts.retain(|r| &r.chat_id != chat);
        data.pending_unread_marks.remove(chat);
        data.offline_queue.retain(|q| &q.chat_id != chat);
        data.community_comments.retain(|(c, _, _), _| c != chat);
        data.marked_unread.remove(chat);
        data.message_labels.retain(|(c, _, _)| c != chat);
        let redacted = super::store_data::redact_cross_chat_replies_for_chat_in_mem(
            &mut data,
            chat,
            "This message was deleted",
        );
        for pair in &redacted {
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
        Ok((data.chats.remove(chat).is_some(), redacted))
    }
    pub(crate) fn fail_all_pending_outgoing_impl(&self) -> Result<usize> {
        let mut data = self.data();
        let queued: std::collections::HashSet<(ChatId, MessageId)> = data
            .offline_queue
            .iter()
            .filter_map(|item| match &item.kind {
                OfflineActionKind::SendMessage { message_id, .. } => {
                    Some((item.chat_id.clone(), message_id.clone()))
                }
                _ => None,
            })
            .collect();
        let mut count = 0;
        let mut latest_receipt: std::collections::HashMap<ChatId, ((i64, i64, MessageId), ReceiptState)> =
            std::collections::HashMap::new();
        for msg in data.messages.values_mut() {
            if msg.outgoing
                && msg.receipt == ReceiptState::Pending
                && !queued.contains(&(msg.chat_id.clone(), msg.id.clone()))
            {
                msg.receipt = ReceiptState::Failed;
                count += 1;
            }
            let rank = (msg.timestamp, msg.seq, msg.id.clone());
            latest_receipt
                .entry(msg.chat_id.clone())
                .and_modify(|existing| {
                    if rank > existing.0 {
                        *existing = (rank.clone(), msg.receipt);
                    }
                })
                .or_insert((rank, msg.receipt));
        }
        for chat in data.chats.values_mut() {
            if chat.last_message_outgoing
                && chat.last_receipt == Some(ReceiptState::Pending)
                && latest_receipt
                    .get(&chat.id)
                    .is_none_or(|(_, receipt)| *receipt != ReceiptState::Pending)
            {
                chat.last_receipt = Some(ReceiptState::Failed);
            }
        }
        Ok(count)
    }
    pub(crate) fn enqueue_offline_action_impl(
        &self,
        chat: &ChatId,
        kind: &OfflineActionKind,
        created_at: i64,
    ) -> Result<i64> {
        self.enqueue_offline_action_with_range_impl(chat, kind, None, created_at)
    }
    pub(crate) fn enqueue_offline_action_with_range_impl(
        &self,
        chat: &ChatId,
        kind: &OfflineActionKind,
        message_range: Option<&OfflineMessageRange>,
        created_at: i64,
    ) -> Result<i64> {
        let mut data = self.data();
        match kind {
            OfflineActionKind::SendMessage {
                message_id,
                handed_to_socket,
            } => {
                if let Some(existing) = data.offline_queue.iter_mut().find(|item| {
                    &item.chat_id == chat
                        && matches!(&item.kind, OfflineActionKind::SendMessage { message_id: id, .. } if id == message_id)
                }) {
                    if *handed_to_socket
                        && let OfflineActionKind::SendMessage {
                            handed_to_socket: slot,
                            ..
                        } = &mut existing.kind
                    {
                        *slot = true;
                    }
                    return Ok(existing.id);
                }
            }
            OfflineActionKind::DeleteChat => {
                if let Some(existing) = data.offline_queue.iter_mut().find(|item| {
                    &item.chat_id == chat && matches!(item.kind, OfflineActionKind::DeleteChat)
                }) {
                    if message_range.is_some() {
                        existing.message_range = message_range.cloned();
                    }
                    return Ok(existing.id);
                }
            }
            OfflineActionKind::SetStarred { message_id, .. } => {
                data.offline_queue.retain(|item| {
                    !(&item.chat_id == chat
                        && matches!(&item.kind, OfflineActionKind::SetStarred { message_id: id, .. } if id == message_id))
                });
            }
            OfflineActionKind::DeleteMessageForMe { .. }
            | OfflineActionKind::ClearChat { .. }
            | OfflineActionKind::CancelScheduled { .. }
            | OfflineActionKind::MarkPlayed { .. } => {}
        }
        data.next_offline_queue_id = data.next_offline_queue_id.saturating_add(1);
        let id = data.next_offline_queue_id;
        data.offline_queue.push(OfflineQueueItem {
            id,
            chat_id: chat.clone(),
            kind: kind.clone(),
            message_range: message_range.cloned(),
            attempts: 0,
            created_at,
            last_error: None,
        });
        Ok(id)
    }
    pub(crate) fn list_offline_actions_impl(&self) -> Result<Vec<OfflineQueueItem>> {
        let mut items = self.data().offline_queue.clone();
        items.sort_by_key(|item| item.id);
        Ok(items)
    }
    pub(crate) fn delete_offline_action_impl(&self, id: i64) -> Result<bool> {
        let mut data = self.data();
        let before = data.offline_queue.len();
        data.offline_queue.retain(|item| item.id != id);
        Ok(data.offline_queue.len() != before)
    }
    pub(crate) fn record_offline_action_attempt_impl(
        &self,
        id: i64,
        error: &str,
    ) -> Result<u32> {
        let mut data = self.data();
        let Some(item) = data.offline_queue.iter_mut().find(|item| item.id == id) else {
            return Ok(0);
        };
        item.attempts = item.attempts.saturating_add(1);
        item.last_error = Some(error.to_owned());
        Ok(item.attempts)
    }
    pub(crate) fn delete_offline_send_for_message_impl(
        &self,
        chat: &ChatId,
        message_id: &MessageId,
    ) -> Result<usize> {
        let mut data = self.data();
        let before = data.offline_queue.len();
        data.offline_queue.retain(|item| {
            !(&item.chat_id == chat
                && matches!(&item.kind, OfflineActionKind::SendMessage { message_id: id, .. } if id == message_id))
        });
        Ok(before - data.offline_queue.len())
    }
    pub(crate) fn has_queued_offline_send_impl(
        &self,
        chat: &ChatId,
        message_id: &MessageId,
    ) -> Result<bool> {
        Ok(self.data().offline_queue.iter().any(|item| {
            &item.chat_id == chat
                && matches!(&item.kind, OfflineActionKind::SendMessage { message_id: id, .. } if id == message_id)
        }))
    }
    pub(crate) fn queued_offline_send_state_impl(
        &self,
        chat: &ChatId,
        message_id: &MessageId,
    ) -> Result<Option<bool>> {
        Ok(self.data().offline_queue.iter().find_map(|item| {
            (&item.chat_id == chat).then_some(&item.kind).and_then(|kind| match kind {
                OfflineActionKind::SendMessage { message_id: id, handed_to_socket } if id == message_id => Some(*handed_to_socket),
                _ => None,
            })
        }))
    }
    pub(crate) fn upsert_community_comment_impl(&self, comment: &CommentItem) -> Result<bool> {
        Ok(super::store_data::upsert_comment_in_mem(&mut self.data(), comment))
    }
    pub(crate) fn update_community_comment_text_impl(&self, chat: &ChatId, id: &MessageId, text: &str) -> Result<Option<MessageId>> {
        let mut data = self.data();
        let Some(key) = data.community_comments.iter().filter(|((c, _, mid), _)| c == chat && mid == id).max_by_key(|(_, v)| v.timestamp).map(|(k, _)| k.clone()) else { return Ok(None); };
        let entry = data.community_comments.get_mut(&key).unwrap();
        if entry.text == text { return Ok(None); }
        entry.text = text.to_owned();
        Ok(Some(entry.parent_message_id.clone()))
    }
    pub(crate) fn get_community_comment_impl(&self, chat: &ChatId, id: &MessageId) -> Result<Option<CommentItem>> {
        let now = self.effective_now_impl();
        Ok(self.data().community_comments.values().filter(|c| &c.chat_id == chat && &c.id == id && !super::store_data::comment_is_expired(c, now)).max_by_key(|c| c.timestamp).cloned())
    }
    pub(crate) fn delete_community_comment_impl(&self, chat: &ChatId, id: &MessageId, deleted_at: i64) -> Result<Option<MessageId>> {
        let mut data = self.data();
        let parent = data.community_comments.values().find(|c| &c.chat_id == chat && &c.id == id).map(|c| c.parent_message_id.clone());
        data.community_comments.retain(|(c, _, mid), _| !(c == chat && mid == id));
        data.deleted_tombstones.insert((chat.clone(), id.clone()), deleted_at);
        Ok(parent)
    }
    pub(crate) fn list_community_comments_impl(
        &self,
        chat: &ChatId,
        parent: &MessageId,
    ) -> Result<Vec<CommentItem>> {
        let now = self.effective_now_impl();
        let mut items: Vec<_> = self
            .data()
            .community_comments
            .values()
            .filter(|c| &c.chat_id == chat && &c.parent_message_id == parent && !super::store_data::comment_is_expired(c, now))
            .cloned()
            .collect();
        items.sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)));
        Ok(items)
    }
    pub(crate) fn count_community_comments_impl(
        &self,
        chat: &ChatId,
    ) -> Result<Vec<(MessageId, usize)>> {
        let now = self.effective_now_impl();
        let mut counts: std::collections::BTreeMap<MessageId, usize> =
            std::collections::BTreeMap::new();
        for comment in self
            .data()
            .community_comments
            .values()
            .filter(|c| &c.chat_id == chat && !super::store_data::comment_is_expired(c, now))
        {
            *counts.entry(comment.parent_message_id.clone()).or_default() += 1;
        }
        Ok(counts.into_iter().collect())
    }
    pub(crate) fn delete_community_comments_for_chat_impl(&self, chat: &ChatId) -> Result<usize> {
        let mut data = self.data();
        let before = data.community_comments.len();
        data.community_comments.retain(|(c, _, _), _| c != chat);
        Ok(before - data.community_comments.len())
    }
    pub(crate) fn update_body_at_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        body: &str,
        edited_at: i64,
    ) -> Result<bool> {
        self.update_body_and_mentions_at_impl(chat, id, body, None, edited_at)
    }
    pub(crate) fn get_message_edited_at_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Option<i64>> {
        let key = (chat.clone(), id.clone());
        let data = self.data();
        Ok(data
            .messages
            .contains_key(&key)
            .then(|| data.edited_at.get(&key).copied().unwrap_or(0)))
    }
    pub(crate) fn set_reaction_at_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        reaction: &Reaction,
        ts: i64,
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let rkey = (chat.clone(), id.clone(), reaction.sender_id.clone());
        let mut data = self.data();
        if !data.messages.contains_key(&key) {
            return Ok(false);
        }
        if ts > 0 && data.reaction_ts.get(&rkey).is_some_and(|(cur, _)| *cur > ts) {
            return Ok(false);
        }
        if let Some(msg) = data.messages.get_mut(&key) {
            msg.reactions.retain(|r| r.sender_id != reaction.sender_id);
            if !reaction.emoji.is_empty() {
                msg.reactions.push(reaction.clone());
            }
        }
        if reaction.emoji.is_empty() {
            if ts > 0 {
                data.reaction_ts.insert(rkey, (ts, true));
            } else {
                data.reaction_ts.remove(&rkey);
            }
        } else {
            let prev = data.reaction_ts.get(&rkey).map_or(0, |(t, _)| *t);
            data.reaction_ts
                .insert(rkey, (if ts > 0 { ts } else { prev }, false));
        }
        Ok(true)
    }
    pub(crate) fn clear_media_path_returning_impl(
        &self,
        path: &Path,
    ) -> Result<Vec<(ChatId, MessageId)>> {
        let mut affected = Vec::new();
        for ((chat, id), msg) in &mut self.data().messages {
            if let Some(media) = msg.kind.media_mut()
                && media.local_path.as_deref() == Some(path)
            {
                media.local_path = None;
                media.status = MediaStatus::NotDownloaded;
                affected.push((chat.clone(), id.clone()));
            }
        }
        Ok(affected)
    }
    pub(crate) fn list_pending_mutation_targets_for_existing_messages_impl(
        &self,
    ) -> Result<Vec<(ChatId, MessageId)>> {
        let data = self.data();
        let mut targets: std::collections::BTreeSet<(ChatId, MessageId)> =
            std::collections::BTreeSet::new();
        for (_, pm) in &data.pending_mutations {
            let key = (pm.chat_id.clone(), pm.target_id.clone());
            if data
                .messages
                .get(&key)
                .is_some_and(|m| m.kind != MessageKind::Unavailable)
            {
                targets.insert(key);
            }
        }
        Ok(targets.into_iter().collect())
    }
    pub(crate) fn scrub_deleted_message_collecting_quotes_impl(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        Ok((self.scrub_deleted_message_impl(chat, id)?, Vec::new()))
    }
    pub(crate) fn scrub_deleted_message_impl(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(msg) = data.messages.get_mut(&key).filter(|m| m.deleted) else {
            return Ok(false);
        };
        msg.kind = MessageKind::Text(String::new());
        msg.reply_to = None;
        msg.mentions.clear();
        msg.link_preview = None;
        data.raw.remove(&key);
        data.media_sha256.remove(&key);
        Ok(true)
    }
    pub(crate) fn scrub_all_deleted_messages_impl(&self) -> Result<usize> {
        let mut data = self.data();
        let super::store_data::Data {
            messages,
            raw,
            media_sha256,
            ..
        } = &mut *data;
        let mut keys = Vec::new();
        for (key, msg) in messages.iter_mut() {
            if !msg.deleted {
                continue;
            }
            let dirty = msg.kind != MessageKind::Text(String::new())
                || msg.reply_to.is_some()
                || !msg.mentions.is_empty()
                || msg.link_preview.is_some()
                || raw.contains_key(key)
                || media_sha256.contains_key(key);
            if dirty {
                msg.kind = MessageKind::Text(String::new());
                msg.reply_to = None;
                msg.mentions.clear();
                msg.link_preview = None;
                keys.push(key.clone());
            }
        }
        for key in &keys {
            raw.remove(key);
            media_sha256.remove(key);
        }
        Ok(keys.len())
    }
}
