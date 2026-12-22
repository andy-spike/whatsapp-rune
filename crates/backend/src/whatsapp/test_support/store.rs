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
    fn delete_chat(&self, chat: &ChatId) -> Result<bool> {
        let mut data = self.data();
        data.messages.retain(|k, _| &k.0 != chat);
        data.raw.retain(|k, _| &k.0 != chat);
        data.media_sha256.retain(|k, _| &k.0 != chat);
        data.row_ids.retain(|k, _| &k.0 != chat);
        data.message_secrets.retain(|k, _| &k.0 != chat);
        data.receipts.retain(|k, _| &k.0 != chat);
        data.wire_senders.retain(|k, _| &k.0 != chat);
        data.pending_mutations.retain(|m| &m.chat_id != chat);
        data.chat_labels.remove(chat);
        Ok(data.chats.remove(chat).is_some())
    }
    fn merge_chat_atomic(
        &self,
        from: &ChatId,
        into: &ChatId,
    ) -> Result<Option<(ChatSummary, bool)>> {
        self.merge_chat_atomic_impl(from, into)
    }
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        self.clear_messages_before_impl(chat, up_to_ts, delete_starred)
    }
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool> {
        self.chat(chat, |c| c.pinned = pinned)
    }
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool> {
        self.chat(chat, |c| c.muted_until = until)
    }
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool> {
        self.chat(chat, |c| c.archived = archived)
    }
    fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool> {
        self.chat(chat, |c| c.favorite = favorite)
    }
    fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()> {
        let mut data = self.data();
        for chat in data.chats.values_mut() {
            chat.favorite = false;
        }
        for id in chats {
            if let Some(chat) = data.chats.get_mut(id) {
                chat.favorite = true;
            }
        }
        Ok(())
    }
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
    fn delete_label(&self, label_id: &str) -> Result<()> {
        let mut data = self.data();
        data.labels.remove(label_id);
        for labels in data.chat_labels.values_mut() {
            labels.retain(|id| id != label_id);
        }
        Ok(())
    }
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
    fn replace_labels_snapshot(
        &self,
        labels: &[ChatLabel],
        memberships: &[(ChatId, String)],
    ) -> Result<()> {
        let mut data = self.data();
        data.labels.clear();
        for label in labels {
            data.labels.insert(label.id.clone(), label.clone());
        }
        data.chat_labels.clear();
        for (chat, label_id) in memberships {
            let list = data.chat_labels.entry(chat.clone()).or_default();
            if !list.contains(label_id) {
                list.push(label_id.clone());
            }
        }
        for list in data.chat_labels.values_mut() {
            list.sort();
        }
        Ok(())
    }
    fn list_quick_replies(&self) -> Result<Vec<QuickReply>> { self.quick_reply_list() }
    fn upsert_quick_reply(&self, reply: &QuickReply) -> Result<()> { self.quick_reply_upsert(reply) }
    fn delete_quick_reply(&self, id: &str) -> Result<()> { self.quick_reply_delete(id) }

    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        self.chat(chat, |c| c.unread_count = count)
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
        data.messages.insert(key, message.clone());
        Ok(())
    }
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()> {
        messages.iter().try_for_each(|m| self.upsert_message(m))
    }
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let mut list: Vec<_> = self
            .data()
            .messages
            .values()
            .filter(|m| &m.chat_id == chat && before.is_none_or(|b| m.cursor() < *b))
            .cloned()
            .collect();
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
        Ok(self
            .data()
            .messages
            .get(&(chat.clone(), id.clone()))
            .cloned())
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
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        data.receipts.retain(|(c, m, _), _| !(c == chat && m == id));
        data.raw.remove(&key);
        data.media_sha256.remove(&key);
        data.row_ids.remove(&key);
        Ok(data.messages.remove(&key).is_some())
    }
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.message(chat, id, |m| m.deleted = true)
    }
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
    fn fail_all_pending_outgoing(&self) -> Result<usize> {
        let mut data = self.data();
        let mut count = 0;
        for msg in data.messages.values_mut() {
            if msg.outgoing && msg.receipt == ReceiptState::Pending {
                msg.receipt = ReceiptState::Failed;
                count += 1;
            }
        }
        for chat in data.chats.values_mut() {
            if chat.last_message_outgoing && chat.last_receipt == Some(ReceiptState::Pending) {
                chat.last_receipt = Some(ReceiptState::Failed);
            }
        }
        Ok(count)
    }
    fn save_pending_mutation(&self, mutation: &PendingMutation) -> Result<()> {
        let mut data = self.data();
        let duplicate = data.pending_mutations.iter().any(|m| {
            m.chat_id == mutation.chat_id
                && m.target_id == mutation.target_id
                && m.author_id == mutation.author_id
                && m.from_me == mutation.from_me
                && m.kind == mutation.kind
        });
        if !duplicate {
            data.pending_mutations.push(mutation.clone());
        }
        Ok(())
    }
    fn take_pending_mutations(
        &self,
        chat: &ChatId,
        target: &MessageId,
    ) -> Result<Vec<PendingMutation>> {
        let mut data = self.data();
        let mut taken = Vec::new();
        data.pending_mutations.retain(|m| {
            if &m.chat_id == chat && &m.target_id == target {
                taken.push(m.clone());
                false
            } else {
                true
            }
        });
        taken.sort_by_key(|m| m.timestamp);
        Ok(taken)
    }
    fn prune_pending_mutations_before(&self, cutoff_ts: i64) -> Result<usize> {
        let mut data = self.data();
        let before = data.pending_mutations.len();
        data.pending_mutations
            .retain(|m| !(m.timestamp > 0 && m.timestamp < cutoff_ts));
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
    fn mark_view_once_opened(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.message(chat, id, |m| m.view_once_opened = true)
    }
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.contains_key(&key) {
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
        self.message(chat, id, |m| {
            if let Some(media) = m.kind.media_mut() {
                media.status = status.clone();
                if let Some(path) = local_path {
                    media.local_path = Some(path.into());
                }
            }
        })
    }
    fn set_media_sha256(&self, chat: &ChatId, id: &MessageId, sha256: &[u8]) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        if !data.messages.contains_key(&key) {
            return Ok(false);
        }
        data.media_sha256.insert(key, sha256.to_vec());
        Ok(true)
    }
    fn set_media_sha256_batch(&self, entries: &[(ChatId, MessageId, Vec<u8>)]) -> Result<usize> {
        let mut data = self.data();
        let mut updated = 0usize;
        for (chat, id, sha256) in entries {
            let key = (chat.clone(), id.clone());
            if data.messages.contains_key(&key) {
                data.media_sha256.insert(key, sha256.clone());
                updated += 1;
            }
        }
        Ok(updated)
    }
    fn find_media_by_sha256(
        &self,
        sha256: &[u8],
        exclude_chat: &ChatId,
        exclude_id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MediaShaSibling>> {
        let data = self.data();
        let mut siblings: Vec<MediaShaSibling> = data
            .messages
            .iter()
            .filter(|((chat, id), _)| {
                !(chat == exclude_chat && id == exclude_id)
                    && data
                        .media_sha256
                        .get(&(chat.clone(), id.clone()))
                        .is_some_and(|stored| stored.as_slice() == sha256)
            })
            .filter_map(|(key, message)| {
                let local_path = message.kind.media().and_then(|m| m.local_path.clone());
                let raw_proto = data.raw.get(key).cloned();
                (local_path.is_some() || raw_proto.is_some()).then(|| MediaShaSibling {
                    chat_id: key.0.clone(),
                    message_id: key.1.clone(),
                    local_path,
                    raw_proto,
                    timestamp: message.timestamp,
                })
            })
            .collect();
        siblings.sort_by(|a, b| {
            (b.local_path.is_some(), b.timestamp).cmp(&(a.local_path.is_some(), a.timestamp))
        });
        siblings.truncate(limit);
        Ok(siblings)
    }
    fn list_unindexed_media_raw(&self, limit: usize) -> Result<Vec<(ChatId, MessageId, Vec<u8>)>> {
        let data = self.data();
        let mut rows: Vec<(i64, ChatId, MessageId, Vec<u8>)> = data
            .messages
            .iter()
            .filter(|(key, message)| {
                message.kind.media().is_some()
                    && !data.media_sha256.contains_key(*key)
                    && data.raw.contains_key(*key)
            })
            .map(|(key, _)| {
                let row_id = data.row_ids.get(key).copied().unwrap_or(0);
                (
                    row_id,
                    key.0.clone(),
                    key.1.clone(),
                    data.raw.get(key).cloned().unwrap_or_default(),
                )
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.0));
        Ok(rows
            .into_iter()
            .take(limit)
            .map(|(_, chat, id, raw)| (chat, id, raw))
            .collect())
    }
    fn list_unindexed_media_raw_after(
        &self,
        after_row_id: i64,
        limit: usize,
    ) -> Result<Vec<UnindexedMediaRawRow>> {
        let data = self.data();
        let mut rows: Vec<(i64, ChatId, MessageId, Vec<u8>)> = data
            .messages
            .iter()
            .filter(|(key, message)| {
                message.kind.media().is_some()
                    && !data.media_sha256.contains_key(*key)
                    && data.raw.contains_key(*key)
            })
            .filter_map(|(key, _)| {
                let row_id = data.row_ids.get(key).copied()?;
                (row_id > after_row_id).then(|| {
                    (
                        row_id,
                        key.0.clone(),
                        key.1.clone(),
                        data.raw.get(key).cloned().unwrap_or_default(),
                    )
                })
            })
            .collect();
        rows.sort_by_key(|row| row.0);
        rows.truncate(limit);
        Ok(rows)
    }
    fn upsert_status(&self, item: &StatusItem, raw_proto: Option<&[u8]>) -> Result<()> {
        let mut data = self.data();
        let mut stored = item.clone();
        if let Some(raw) = raw_proto.or(item.raw_proto.as_deref()) {
            data.status_raw.insert(item.id.clone(), raw.to_vec());
        }
        stored.raw_proto = None;
        if let Some(existing) = data.status_items.get(&item.id) {
            stored.viewed |= existing.viewed;
        }
        data.status_items.insert(item.id.clone(), stored);
        Ok(())
    }
    fn delete_status(&self, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        data.status_raw.remove(id);
        Ok(data.status_items.remove(id).is_some())
    }
    fn list_active_statuses(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        self.list_active_statuses_impl(since_ts)
    }
    fn mark_status_viewed(&self, id: &MessageId) -> Result<bool> {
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
    fn set_status_muted(&self, user: &UserId, muted: bool) -> Result<()> {
        let mut data = self.data();
        if muted {
            data.status_mutes.insert(user.clone());
        } else {
            data.status_mutes.remove(user);
        }
        Ok(())
    }
    fn list_muted_status_users(&self) -> Result<Vec<UserId>> {
        let mut users: Vec<UserId> = self.data().status_mutes.iter().cloned().collect();
        users.sort();
        Ok(users)
    }
    fn get_status_raw_proto(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self.data().status_raw.get(id).cloned())
    }
    fn update_status_media(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        self.update_status_media_impl(id, status, local_path)
    }
    fn clear_media_path(&self, path: &Path) -> Result<usize> {
        self.clear_media_path_impl(path)
    }
    fn load_settings(&self) -> Result<AppSettings> {
        Ok(self.data().settings.clone())
    }
    fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.data().settings = settings.clone();
        Ok(())
    }
    fn upsert_call_log(&self, record: &CallRecord) -> Result<()> {
        self.data()
            .call_logs
            .insert(record.call_id.clone(), record.clone());
        Ok(())
    }
    fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>> {
        let data = self.data();
        let mut list: Vec<CallRecord> = data.call_logs.values().cloned().collect();
        list.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.call_id.cmp(&b.call_id))
        });
        list.truncate(limit);
        Ok(list)
    }
    fn get_call_log(&self, call_id: &str) -> Result<Option<CallRecord>> {
        Ok(self.data().call_logs.get(call_id).cloned())
    }
    fn expire_stale_ongoing_calls(&self, older_than_ts: i64) -> Result<usize> {
        let mut data = self.data();
        let mut expired = 0;
        for record in data.call_logs.values_mut() {
            if record.outcome == CallOutcome::Ongoing && record.started_at < older_than_ts {
                record.outcome = CallOutcome::Missed;
                expired += 1;
            }
        }
        Ok(expired)
    }
    fn delete_call_log(&self, call_id: &str) -> Result<bool> {
        Ok(self.data().call_logs.remove(call_id).is_some())
    }
    fn clear_call_logs(&self) -> Result<()> {
        self.data().call_logs.clear();
        Ok(())
    }
    fn clear_account_data(&self) -> Result<()> {
        let mut data = self.data();
        *data = Data {
            settings: data.settings.clone(),
            ..Data::default()
        };
        Ok(())
    }
}
