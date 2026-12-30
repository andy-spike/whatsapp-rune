#![allow(unused_imports)]
use std::path::Path;

use crate::bridge;
use crate::domain::*;
use crate::storage::*;

use super::store_data::{Data, MemStore};

fn earliest_opt(existing: Option<i64>, next: Option<i64>) -> Option<i64> {
    match (existing, next) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl MemStore {
    pub(crate) fn merge_chat_atomic_impl(
        &self,
        from: &ChatId,
        into: &ChatId,
    ) -> Result<Option<(ChatSummary, bool)>> {
        let now = self.effective_now_impl();
        let mut data = self.data();
        if from != into {
            super::store_data::merge_drafts_in_mem(&mut data, from, into);
        }
        let Some(old) = data.chats.remove(from) else {
            super::store_data::remap_remote_quotes_in_mem(&mut data, from, into);
            return Ok(None);
        };
        for (_, mutation) in &mut data.pending_mutations {
            if &mutation.chat_id == from {
                mutation.chat_id = into.clone();
            }
            if mutation.author_id.as_str() == from.as_str() {
                mutation.author_id = UserId::new(into.as_str());
            }
        }
        let moved_labels = data.chat_labels.remove(from).unwrap_or_default();
        let target_labels = data.chat_labels.entry(into.clone()).or_default();
        for label in moved_labels {
            if !target_labels.contains(&label) {
                target_labels.push(label);
            }
        }
        target_labels.sort();
        if data.favorite_chats.remove(from) {
            data.favorite_chats.insert(into.clone());
        }
        if let Some(from_flags) = data.deferred_chat_flags.remove(from) {
            let mut merged_flags = from_flags;
            if let Some(into_flags) = data.deferred_chat_flags.get(into).copied() {
                merged_flags.merge_with(into_flags);
            }
            if !merged_flags.is_empty() {
                data.deferred_chat_flags.insert(into.clone(), merged_flags);
            }
        }
        let moved_msg_labels: Vec<(MessageId, String)> = data
            .message_labels
            .iter()
            .filter(|(c, _, _)| c == from)
            .map(|(_, id, label)| (id.clone(), label.clone()))
            .collect();
        data.message_labels.retain(|(c, _, _)| c != from);
        for (id, label) in moved_msg_labels {
            data.message_labels.insert((into.clone(), id, label));
        }
        let moved_secrets: Vec<(MessageId, Vec<u8>)> = data
            .message_secrets
            .iter()
            .filter(|((c, _), _)| c == from)
            .map(|((_, id), secret)| (id.clone(), secret.clone()))
            .collect();
        data.message_secrets.retain(|(c, _), _| c != from);
        for (id, secret) in moved_secrets {
            data.message_secrets.insert((into.clone(), id), secret);
        }
        let keys: Vec<(ChatId, MessageId)> = data
            .messages
            .keys()
            .filter(|(c, _)| c == from)
            .cloned()
            .collect();
        let mut moved_any = false;
        let mut dup_unread: u32 = 0;
        for key in keys {
            if let Some(mut msg) = data.messages.remove(&key) {
                let raw = data.raw.remove(&key);
                let wire = data.wire_senders.remove(&key);
                let sha256 = data.media_sha256.remove(&key);
                let row_id = data.row_ids.remove(&key);
                msg.chat_id = into.clone();
                if msg.sender_id.as_str() == from.as_str() {
                    msg.sender_id = UserId::new(into.as_str());
                }
                for reaction in &mut msg.reactions {
                    if reaction.sender_id.as_str() == from.as_str() {
                        reaction.sender_id = UserId::new(into.as_str());
                    }
                }
                let target_key = (into.clone(), msg.id.clone());
                if data.deleted_tombstones.contains_key(&target_key)
                    || data.expired_tombstones.contains_key(&target_key)
                    || super::store_data::message_is_expired(&msg, now)
                {
                    continue;
                }
                let target_has_wire = data.wire_senders.contains_key(&target_key);
                let mut replace_raw = None;
                let mut replace_wire = None;
                let mut replace_sha256 = None;
                if row_id.is_some() && !data.row_ids.contains_key(&target_key) {
                    let next = data.next_row_id.saturating_add(1);
                    data.next_row_id = next;
                    data.row_ids.insert(target_key.clone(), next);
                }
                if let Some(existing) = data.messages.get_mut(&target_key) {
                    if !msg.outgoing && msg.receipt != ReceiptState::Read {
                        dup_unread = dup_unread.saturating_add(1);
                    }
                    existing.starred |= msg.starred;
                    existing.deleted |= msg.deleted;
                    if msg.edited && !existing.edited && !existing.deleted {
                        existing.kind = msg.kind;
                        existing.edited = true;
                        replace_raw = raw;
                    }
                    for reaction in msg.reactions {
                        if !reaction.emoji.is_empty()
                            && !existing
                                .reactions
                                .iter()
                                .any(|r| r.sender_id == reaction.sender_id)
                        {
                            existing.reactions.push(reaction);
                        }
                    }
                    existing.receipt = existing.receipt.advance(msg.receipt);
                    if !target_has_wire {
                        replace_wire = wire;
                    }
                    if !data.media_sha256.contains_key(&target_key) {
                        replace_sha256 = sha256;
                    }
                } else {
                    data.next_seq = data.next_seq.max(msg.seq);
                    data.messages.insert(target_key.clone(), msg);
                    moved_any = true;
                    replace_raw = raw;
                    replace_wire = wire;
                    replace_sha256 = sha256;
                }
                if let Some(raw) = replace_raw {
                    data.raw.insert(target_key.clone(), raw);
                }
                if let Some(wire) = replace_wire {
                    data.wire_senders.insert(target_key.clone(), wire);
                }
                if let Some(sha256) = replace_sha256 {
                    data.media_sha256.insert(target_key, sha256);
                }
            }
        }
        let receipt_keys: Vec<_> = data
            .receipts
            .keys()
            .filter(|(chat, _, _)| chat == from)
            .cloned()
            .collect();
        for key in receipt_keys {
            let Some(entry) = data.receipts.remove(&key) else {
                continue;
            };
            let target_key = (into.clone(), key.1.clone(), key.2.clone());
            if let Some(existing) = data.receipts.get_mut(&target_key) {
                existing.delivered_at = earliest_opt(existing.delivered_at, entry.delivered_at);
                existing.read_at = earliest_opt(existing.read_at, entry.read_at);
                existing.played_at = earliest_opt(existing.played_at, entry.played_at);
            } else {
                data.receipts.insert(target_key, entry);
            }
        }
        let merged = match data.chats.get(into).cloned() {
            Some(mut chat) => {
                if old.last_message_ts > chat.last_message_ts {
                    chat.last_message_ts = old.last_message_ts;
                    chat.last_message_preview = old.last_message_preview.clone();
                    chat.last_mentions = old.last_mentions.clone();
                    chat.last_message_outgoing = old.last_message_outgoing;
                    chat.last_receipt = old.last_receipt;
                }
                chat.pinned |= old.pinned;
                chat.muted_until = match (chat.muted_until, old.muted_until) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                if chat.avatar_path.is_none() {
                    chat.avatar_path = old.avatar_path.clone();
                }
                if chat.ephemeral_expiration == 0 {
                    chat.ephemeral_expiration = old.ephemeral_expiration;
                }
                if chat.pinned_message_id.is_none() {
                    chat.pinned_message_id = old.pinned_message_id.clone();
                    chat.pinned_until = old.pinned_until;
                }
                chat.favorite |= old.favorite;
                chat.locked |= old.locked;
                chat.unread_count = chat
                    .unread_count
                    .saturating_add(old.unread_count.saturating_sub(dup_unread));
                chat
            }
            None => ChatSummary {
                id: into.clone(),
                ..old
            },
        };
        let mut merged = merged;
        if let Some(newest) = data
            .messages
            .values()
            .filter(|m| &m.chat_id == into && !super::store_data::message_is_expired(m, now))
            .max_by_key(|m| m.cursor())
        {
            merged.last_message_preview = if newest.deleted {
                "This message was deleted".to_owned()
            } else {
                newest.preview()
            };
            merged.last_mentions = if newest.deleted {
                Vec::new()
            } else {
                newest.mentions.clone()
            };
            merged.last_sender = last_sender_of(newest);
            merged.last_media = MediaPreview::of(newest);
            merged.last_message_ts = newest.timestamp;
            merged.last_message_outgoing = newest.outgoing;
            merged.last_receipt = newest.outgoing.then_some(newest.receipt);
        } else {
            merged.last_message_preview.clear();
            merged.last_message_ts = 0;
            merged.last_mentions.clear();
            merged.last_sender = None;
            merged.last_media = None;
            merged.last_message_outgoing = false;
            merged.last_receipt = None;
        }
        merged.label_ids = data.chat_labels.get(into).cloned().unwrap_or_default();
        data.chats.insert(into.clone(), merged.clone());
        super::store_data::remap_remote_quotes_in_mem(&mut data, from, into);
        Ok(Some((merged, moved_any)))
    }

    pub(crate) fn clear_messages_before_impl(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        self.clear_messages_before_collecting_quotes_impl(chat, up_to_ts, delete_starred)
            .map(|(count, _)| count)
    }

    pub(crate) fn list_messages_around_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let now = self.effective_now_impl();
        let data = self.data();
        let mut list: Vec<MessageItem> = data
            .messages
            .values()
            .filter(|m| &m.chat_id == chat)
            .cloned()
            .collect();
        list.sort_by_key(MessageItem::cursor);
        let Some(pos) = list.iter().position(|m| &m.id == id) else {
            return Ok(Vec::new());
        };
        if limit == 0 {
            return Ok(Vec::new());
        }
        let half = (limit - 1) / 2;
        let newer_avail = list.len().saturating_sub(pos + 1);
        let take_older = pos.min(half.max((limit - 1).saturating_sub(newer_avail)));
        let start = pos - take_older;
        let end = (start + limit).min(list.len());
        let mut page = list[start..end].to_vec();
        for msg in &mut page {
            super::store_data::hide_expired_quote_in_mem(&data, msg, now);
        }
        Ok(page)
    }

    pub(crate) fn record_message_receipt_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool> {
        let mut data = self.data();
        if !data.messages.contains_key(&(chat.clone(), id.clone())) {
            return Ok(false);
        }
        let wrote = matches!(receipt, ReceiptState::Delivered | ReceiptState::Read) || played;
        if !wrote {
            return Ok(false);
        }
        let key = (chat.clone(), id.clone(), user.clone());
        let entry = data
            .receipts
            .entry(key)
            .or_insert_with(|| MessageReceiptEntry {
                user_id: user.clone(),
                user_name: None,
                delivered_at: None,
                read_at: None,
                played_at: None,
            });
        match receipt {
            ReceiptState::Delivered => {
                entry.delivered_at = earliest_opt(entry.delivered_at, Some(at));
            }
            ReceiptState::Read => {
                entry.read_at = earliest_opt(entry.read_at, Some(at));
            }
            _ => {}
        }
        if played {
            entry.played_at = earliest_opt(entry.played_at, Some(at));
        }
        Ok(true)
    }

    pub(crate) fn search_messages_filtered_impl(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let data = self.data();
        let needle = query.trim().to_lowercase();
        let mut list: Vec<MessageItem> = data
            .messages
            .values()
            .filter(|m| !m.deleted && !m.view_once)
            .filter(|m| match chat {
                Some(c) => &m.chat_id == c,
                None => data.chats.get(&m.chat_id).is_none_or(|c| !c.locked),
            })
            .filter(|m| filter.is_none_or(|f| f.matches(m)))
            .filter(|m| {
                needle.is_empty()
                    || m.kind
                        .searchable_text()
                        .unwrap_or_else(|| m.kind.preview())
                        .to_lowercase()
                        .contains(&needle)
            })
            .cloned()
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
        list.truncate(limit);
        Ok(list
            .into_iter()
            .map(|m| SearchHit {
                chat_title: data
                    .chats
                    .get(&m.chat_id)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| m.chat_id.0.clone()),
                chat_id: m.chat_id,
                message_id: m.id,
                sender_name: m.sender_name,
                timestamp: m.timestamp,
                snippet: m.kind.preview(),
                highlights: Vec::new(),
            })
            .collect())
    }

    pub(crate) fn list_starred_messages_impl(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let now = self.effective_now_impl();
        let data = self.data();
        let mut list: Vec<MessageItem> = data
            .messages
            .values()
            .filter(|m| {
                m.starred
                    && !m.deleted
                    && match chat {
                        Some(c) => &m.chat_id == c,
                        None => data.chats.get(&m.chat_id).is_none_or(|c| !c.locked),
                    }
            })
            .cloned()
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
        list.truncate(limit);
        for msg in &mut list {
            super::store_data::hide_expired_quote_in_mem(&data, msg, now);
        }
        Ok(list)
    }

    pub(crate) fn list_chat_gallery_impl(
        &self,
        chat: &ChatId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now = self.effective_now_impl();
        let data = self.data();
        let mut list: Vec<MessageItem> = data
            .messages
            .values()
            .filter(|m| &m.chat_id == chat && !m.deleted)
            .filter(|m| {
                matches!(
                    m.kind,
                    MessageKind::Image { .. }
                        | MessageKind::Video { .. }
                        | MessageKind::Document { .. }
                ) || m.link_preview.is_some()
                    || !crate::domain::message_urls(m).is_empty()
            })
            .cloned()
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
        list.truncate(limit);
        for msg in &mut list {
            super::store_data::hide_expired_quote_in_mem(&data, msg, now);
        }
        Ok(list)
    }

    pub(crate) fn list_active_statuses_impl(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        let mut data = self.data();
        let expired: Vec<MessageId> = data
            .status_items
            .iter()
            .filter(|(_, item)| item.timestamp < since_ts)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            data.status_items.remove(&id);
            data.status_raw.remove(&id);
        }
        let mut items: Vec<StatusItem> = data.status_items.values().cloned().collect();
        items.sort_by(|a, b| {
            a.author
                .cmp(&b.author)
                .then_with(|| a.timestamp.cmp(&b.timestamp))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(items)
    }

    pub(crate) fn update_status_media_impl(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        let mut data = self.data();
        let Some(item) = data.status_items.get_mut(id) else {
            return Ok(false);
        };
        let Some(media) = item.content.media_mut() else {
            return Ok(false);
        };
        media.status = status;
        if let Some(path) = local_path {
            media.local_path = Some(path.into());
        }
        Ok(true)
    }

    pub(crate) fn clear_media_path_impl(&self, path: &Path) -> Result<usize> {
        let mut count = 0;
        for msg in self.data().messages.values_mut() {
            if let Some(media) = msg.kind.media_mut()
                && media.local_path.as_deref() == Some(path)
            {
                media.local_path = None;
                media.status = MediaStatus::NotDownloaded;
                count += 1;
            }
        }
        Ok(count)
    }
}

impl MemStore {
    pub(crate) fn set_chat_favorite_impl(&self, chat: &ChatId, favorite: bool) -> Result<bool> {
        let mut data = self.data();
        if favorite {
            data.favorite_chats.insert(chat.clone());
        } else {
            data.favorite_chats.remove(chat);
        }
        Ok(data
            .chats
            .get_mut(chat)
            .map(|c| c.favorite = favorite)
            .is_some())
    }
    pub(crate) fn replace_favorite_chats_impl(&self, chats: &[ChatId]) -> Result<()> {
        let mut data = self.data();
        data.favorite_chats.clear();
        for chat in data.chats.values_mut() {
            chat.favorite = false;
        }
        let mut empty_deferred = Vec::new();
        for (chat_id, flags) in &mut data.deferred_chat_flags {
            flags.favorite = None;
            if flags.is_empty() {
                empty_deferred.push(chat_id.clone());
            }
        }
        for chat_id in empty_deferred {
            data.deferred_chat_flags.remove(&chat_id);
        }
        for id in chats {
            data.favorite_chats.insert(id.clone());
            if let Some(chat) = data.chats.get_mut(id) {
                chat.favorite = true;
            }
        }
        Ok(())
    }
    pub(crate) fn list_favorite_chat_ids_impl(&self) -> Result<Vec<ChatId>> {
        Ok(self.data().favorite_chats.iter().cloned().collect())
    }
    pub(crate) fn save_deferred_chat_flags_impl(
        &self,
        chat: &ChatId,
        flags: &StoredChatFlags,
    ) -> Result<()> {
        if flags.is_empty() {
            return Ok(());
        }
        let mut data = self.data();
        let entry = data.deferred_chat_flags.entry(chat.clone()).or_default();
        entry.merge_with(*flags);
        Ok(())
    }
    pub(crate) fn take_deferred_chat_flags_impl(
        &self,
        chat: &ChatId,
    ) -> Result<Option<StoredChatFlags>> {
        Ok(self.data().deferred_chat_flags.remove(chat))
    }
    pub(crate) fn delete_deferred_chat_flags_impl(&self, chat: &ChatId) -> Result<()> {
        self.data().deferred_chat_flags.remove(chat);
        Ok(())
    }
    pub(crate) fn delete_label_impl(&self, label_id: &str) -> Result<()> {
        let mut data = self.data();
        data.labels.remove(label_id);
        for labels in data.chat_labels.values_mut() {
            labels.retain(|id| id != label_id);
        }
        data.message_labels.retain(|(_, _, id)| id != label_id);
        Ok(())
    }
    pub(crate) fn replace_labels_snapshot_impl(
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
        let valid: std::collections::HashSet<String> = data.labels.keys().cloned().collect();
        data.message_labels.retain(|(_, _, id)| valid.contains(id));
        Ok(())
    }
    pub(crate) fn set_message_label_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        label_id: &str,
        labeled: bool,
    ) -> Result<bool> {
        let mut data = self.data();
        let entry = (chat.clone(), id.clone(), label_id.to_owned());
        Ok(if labeled {
            data.message_labels.insert(entry)
        } else {
            data.message_labels.remove(&entry)
        })
    }
    pub(crate) fn attach_message_labels_mem(data: &Data, msg: &mut MessageItem) {
        let mut labels: Vec<String> = data
            .message_labels
            .iter()
            .filter(|(c, m, _)| c == &msg.chat_id && m == &msg.id)
            .map(|(_, _, label)| label.clone())
            .collect();
        labels.sort();
        msg.label_ids = labels;
    }
    pub(crate) fn quick_reply_list(&self) -> Result<Vec<QuickReply>> {
        Ok(self.data().quick_replies.values().cloned().collect())
    }
    pub(crate) fn quick_reply_upsert(&self, reply: &QuickReply) -> Result<()> {
        self.data()
            .quick_replies
            .insert(reply.id.clone(), reply.clone());
        Ok(())
    }
    pub(crate) fn quick_reply_delete(&self, id: &str) -> Result<()> {
        self.data().quick_replies.remove(id);
        Ok(())
    }
    pub(crate) fn restore_message_body_impl(
        &self,
        chat: &ChatId,
        id: &MessageId,
        body: &str,
        edited: bool,
        edited_at: i64,
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(msg) = data.messages.get_mut(&key) else {
            return Ok(false);
        };
        match &mut msg.kind {
            MessageKind::Text(text) => body.clone_into(text),
            MessageKind::Image { caption, .. }
            | MessageKind::Video { caption, .. }
            | MessageKind::Document { caption, .. } => {
                *caption = (!body.is_empty()).then(|| body.to_owned());
            }
            _ => return Ok(true),
        }
        msg.edited = edited;
        data.edited_at.insert(key, edited_at);
        Ok(true)
    }
    pub(crate) fn mark_view_once_opened_impl(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        let Some(msg) = data.messages.get_mut(&key) else {
            return Ok(false);
        };
        msg.view_once_opened = true;
        msg.link_preview = None;
        match &mut msg.kind {
            MessageKind::Image { caption, .. }
            | MessageKind::Video { caption, .. }
            | MessageKind::Document { caption, .. }
            | MessageKind::GroupInvite { caption, .. } => {
                *caption = None;
            }
            _ => {}
        }
        if let Some(media) = msg.kind.media_mut() {
            media.local_path = None;
            media.thumbnail_path = None;
            media.status = MediaStatus::DeletedPermanently;
        }
        data.raw.remove(&key);
        data.media_sha256.remove(&key);
        Ok(true)
    }
    pub(crate) fn scrub_opened_view_once_messages_impl(&self) -> Result<usize> {
        let mut data = self.data();
        let super::store_data::Data {
            messages,
            raw,
            media_sha256,
            ..
        } = &mut *data;
        let mut keys = Vec::new();
        for (key, msg) in messages.iter_mut() {
            let sent_outgoing = msg.outgoing
                && !matches!(msg.receipt, ReceiptState::Pending | ReceiptState::Failed);
            if !(msg.view_once && (msg.view_once_opened || sent_outgoing)) {
                continue;
            }
            let caption_dirty = match &msg.kind {
                MessageKind::Image { caption, .. }
                | MessageKind::Video { caption, .. }
                | MessageKind::Document { caption, .. }
                | MessageKind::GroupInvite { caption, .. } => caption.is_some(),
                _ => false,
            };
            let media_dirty = msg.kind.media().is_some_and(|media| {
                media.local_path.is_some()
                    || media.thumbnail_path.is_some()
                    || media.status != MediaStatus::DeletedPermanently
            });
            let dirty = media_dirty
                || caption_dirty
                || msg.link_preview.is_some()
                || raw.contains_key(key)
                || media_sha256.contains_key(key);
            if dirty {
                msg.view_once_opened = true;
                msg.link_preview = None;
                match &mut msg.kind {
                    MessageKind::Image { caption, .. }
                    | MessageKind::Video { caption, .. }
                    | MessageKind::Document { caption, .. }
                    | MessageKind::GroupInvite { caption, .. } => {
                        *caption = None;
                    }
                    _ => {}
                }
                if let Some(media) = msg.kind.media_mut() {
                    media.local_path = None;
                    media.thumbnail_path = None;
                    media.status = MediaStatus::DeletedPermanently;
                }
                keys.push(key.clone());
            }
        }
        for key in &keys {
            raw.remove(key);
            media_sha256.remove(key);
        }
        Ok(keys.len())
    }
    pub(crate) fn effective_now_impl(&self) -> i64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        now.saturating_add(self.data().clock_offset_secs).max(0)
    }
}
