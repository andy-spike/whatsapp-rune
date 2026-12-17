use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use whatsapp_rust::prelude::{MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::events::Event;
use whatsapp_rust::types::message::{MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::MessageField;

use super::core::{ChatFlags, Core};
use super::{WorkerConfig, actions, ingest, jid, outgoing, run_worker, spawn_worker};
use crate::bridge::{self, AppBridge, BackendEvent, UiCommand};
use crate::domain::*;
use crate::storage::{
    ChatStore, PendingMutation, Result, SqliteChatStore, StagedHistoryKey, StagedHistoryMeta,
};

type Key = (ChatId, MessageId);

#[derive(Default)]
struct Data {
    chats: BTreeMap<ChatId, ChatSummary>,
    messages: BTreeMap<Key, MessageItem>,
    raw: HashMap<Key, Vec<u8>>,
    message_secrets: HashMap<Key, Vec<u8>>,
    receipts: HashMap<(ChatId, MessageId, UserId), MessageReceiptEntry>,
    lid_pn: HashMap<String, String>,
    wire_senders: HashMap<Key, String>,
    contacts: HashMap<UserId, ContactInfo>,
    groups: HashMap<ChatId, GroupInfo>,
    pending_mutations: Vec<PendingMutation>,
    settings: AppSettings,
    labels: BTreeMap<String, ChatLabel>,
    chat_labels: HashMap<ChatId, Vec<String>>,
    status_items: BTreeMap<MessageId, StatusItem>,
    status_raw: HashMap<MessageId, Vec<u8>>,
    status_mutes: std::collections::HashSet<UserId>,
    call_logs: BTreeMap<String, CallRecord>,
}

#[derive(Default)]
struct MemStore(Mutex<Data>);

impl MemStore {
    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.0.lock().unwrap()
    }

    fn chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary)) -> Result<bool> {
        Ok(self.data().chats.get_mut(id).map(change).is_some())
    }

    fn message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        change: impl FnOnce(&mut MessageItem),
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        Ok(self.data().messages.get_mut(&key).map(change).is_some())
    }
}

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
        let mut data = self.data();
        let Some(old) = data.chats.remove(from) else {
            return Ok(None);
        };
        for mutation in &mut data.pending_mutations {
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
                let target_has_wire = data.wire_senders.contains_key(&target_key);
                let mut replace_raw = None;
                let mut replace_wire = None;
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
                } else {
                    data.messages.insert(target_key.clone(), msg);
                    moved_any = true;
                    replace_raw = raw;
                    replace_wire = wire;
                }
                if let Some(raw) = replace_raw {
                    data.raw.insert(target_key.clone(), raw);
                }
                if let Some(wire) = replace_wire {
                    data.wire_senders.insert(target_key, wire);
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
        merged.label_ids = data.chat_labels.get(into).cloned().unwrap_or_default();
        data.chats.insert(into.clone(), merged.clone());
        Ok(Some((merged, moved_any)))
    }
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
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
        Ok(before - data.messages.len())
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
    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        let key = (message.chat_id.clone(), message.id.clone());
        self.data().messages.insert(key, message.clone());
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
        let mut list: Vec<MessageItem> = self
            .data()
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
        Ok(list[start..end].to_vec())
    }
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        Ok(self
            .data()
            .messages
            .get(&(chat.clone(), id.clone()))
            .cloned())
    }
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        let mut data = self.data();
        data.receipts
            .retain(|(c, m, _), _| !(c == chat && m == id));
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
        let mut data = self.data();
        if !data.messages.contains_key(&(chat.clone(), id.clone())) {
            return Ok(false);
        }
        let wrote = matches!(receipt, ReceiptState::Delivered | ReceiptState::Read) || played;
        if !wrote {
            return Ok(false);
        }
        let key = (chat.clone(), id.clone(), user.clone());
        let entry = data.receipts.entry(key).or_insert_with(|| MessageReceiptEntry {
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
        self.data()
            .raw
            .insert((chat.clone(), id.clone()), raw.to_vec());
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
        if limit == 0 {
            return Ok(Vec::new());
        }
        let data = self.data();
        let needle = query.trim().to_lowercase();
        let mut list: Vec<MessageItem> = data
            .messages
            .values()
            .filter(|m| !m.deleted)
            .filter(|m| chat.is_none_or(|c| &m.chat_id == c))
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
        list.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));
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
    fn list_starred_messages(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let mut list: Vec<MessageItem> = self
            .data()
            .messages
            .values()
            .filter(|m| m.starred && !m.deleted && chat.is_none_or(|c| &m.chat_id == c))
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.timestamp
                .cmp(&a.timestamp)
                .then_with(|| b.id.cmp(&a.id))
        });
        list.truncate(limit);
        Ok(list)
    }
    fn list_chat_gallery(&self, chat: &ChatId, limit: usize) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut list: Vec<MessageItem> = self
            .data()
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
        list.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));
        list.truncate(limit);
        Ok(list)
    }
    fn find_message_on_or_after(
        &self,
        chat: &ChatId,
        timestamp: i64,
    ) -> Result<Option<MessageId>> {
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
    fn clear_media_path(&self, path: &Path) -> Result<usize> {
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

fn earliest_opt(existing: Option<i64>, next: Option<i64>) -> Option<i64> {
    match (existing, next) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

const ANA: &str = "15550001111@s.whatsapp.net";
const BOB: &str = "15550002222@s.whatsapp.net";
const GROUP: &str = "1203630000@g.us";

struct Rig {
    core: Arc<Core>,
    store: Arc<MemStore>,
    app: AppBridge,
}

impl Rig {
    fn new() -> Self {
        let store = Arc::new(MemStore::default());
        let (app, worker) = bridge::channel(None);
        static NEXT_DIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "whatsapp-rune-test-media-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&dir);
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        Self { core, store, app }
    }

    fn events(&self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        self.app.drain_events(&mut out);
        out
    }

    fn receive(&self, from: Incoming<'_>, message: wa::Message) {
        let source = MessageSource {
            chat: jid::parse(from.chat).unwrap(),
            sender: jid::parse(from.sender).unwrap(),
            sender_alt: from.sender_alt.and_then(jid::parse),
            is_from_me: from.from_me,
            is_group: from.chat.ends_with("@g.us"),
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: from.id.into(),
            push_name: "Ana".into(),
            ..MessageInfo::default()
        };
        let event = batch(message, info);
        ingest::handle(&self.core, &event);
    }

    fn stored(&self, chat: &str, id: &str) -> Option<MessageItem> {
        self.store
            .get_message(&ChatId::new(chat), &MessageId::new(id))
            .unwrap()
    }

    fn chat(&self, id: &str) -> ChatSummary {
        self.store.get_chat(&ChatId::new(id)).unwrap().unwrap()
    }
}

fn batch(message: wa::Message, info: MessageInfo) -> Event {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};
    let inbound = InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(info))
        .build();
    Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound]))
            .origin(BatchOrigin::Live)
            .build(),
    )
}

#[derive(Clone, Copy)]
struct Incoming<'a> {
    id: &'a str,
    chat: &'a str,
    sender: &'a str,
    sender_alt: Option<&'a str>,
    from_me: bool,
}

fn dm(id: &str) -> Incoming<'_> {
    Incoming {
        id,
        chat: ANA,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    }
}

fn key(id: &str) -> MessageField<wa::MessageKey> {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    MessageField::some(key)
}

fn revoke(id: &str) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.key = key(id);
    protocol.r#type = Some(wa::message::protocol_message::Type::REVOKE);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    message
}

fn edit(id: &str, body: &str) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.key = key(id);
    protocol.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    protocol.edited_message = MessageField::some(wa::Message::text(body));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    message
}

fn reaction(id: &str, emoji: &str) -> wa::Message {
    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key(id);
    reaction.text = Some(emoji.into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    message
}

fn from<'a>(id: &'a str, chat: &'a str, sender: &'a str) -> Incoming<'a> {
    Incoming {
        id,
        chat,
        sender,
        sender_alt: None,
        from_me: false,
    }
}

fn receipt_event(
    chat: &str,
    sender: &str,
    sender_alt: Option<&str>,
    from_me: bool,
    kind: whatsapp_rust::types::presence::ReceiptType,
    ids: &[&str],
    ts: i64,
) -> Event {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        sender_alt: sender_alt.and_then(jid::parse),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..MessageSource::default()
    };
    let message_ids: Vec<whatsapp_rust::wacore_binary::MessageId> =
        ids.iter().map(|id| (*id).into()).collect();
    Event::Receipt(
        whatsapp_rust::types::events::Receipt::builder()
            .source(source)
            .message_ids(message_ids)
            .timestamp(whatsapp_rust::Timestamp::from_secs(ts).unwrap())
            .r#type(kind)
            .offline(false)
            .build(),
    )
}

fn poll_message(secret: &[u8; 32]) -> wa::Message {
    let mut option_yes = wa::message::poll_creation_message::Option::default();
    option_yes.option_name = Some("Yes".into());
    let mut option_no = wa::message::poll_creation_message::Option::default();
    option_no.option_name = Some("No".into());
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some("Lunch?".into());
    poll.options = vec![option_yes, option_no];
    poll.selectable_options_count = Some(1);
    let mut message = wa::Message::default();
    message.poll_creation_message_v3 = MessageField::some(poll);
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(context);
    message
}

fn poll_update(
    target: &str,
    secret: &[u8; 32],
    creator: &str,
    voter: &str,
    selected: &[&str],
) -> wa::Message {
    let hashes: Vec<Vec<u8>> = selected
        .iter()
        .map(|name| whatsapp_rust::wacore::poll::compute_option_hash(name).to_vec())
        .collect();
    let (enc, iv) = whatsapp_rust::wacore::poll::encrypt_poll_vote_with_secret(
        &hashes, secret, target, creator, voter,
    )
    .unwrap();
    let mut update = wa::message::PollUpdateMessage::default();
    update.poll_creation_message_key = key(target);
    let mut vote = wa::message::PollEncValue::default();
    vote.enc_payload = Some(enc);
    vote.enc_iv = Some(iv.to_vec());
    update.vote = MessageField::some(vote);
    let mut message = wa::Message::default();
    message.poll_update_message = MessageField::some(update);
    message
}

fn event_message(secret: &[u8; 32]) -> wa::Message {
    let mut event = wa::message::EventMessage::default();
    event.name = Some("Launch".into());
    event.start_time = Some(1_700_000_000);
    let mut message = wa::Message::default();
    message.event_message = MessageField::some(event);
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(context);
    message
}

fn event_response(
    target: &str,
    secret: &[u8; 32],
    creator: &str,
    responder: &str,
    response: wa::message::event_response_message::EventResponseType,
    timestamp_ms: i64,
    guests: i32,
) -> wa::Message {
    let mut payload = wa::message::EventResponseMessage::default();
    payload.response = Some(response);
    payload.timestamp_ms = Some(timestamp_ms);
    payload.extra_guest_count = Some(guests);
    let (enc, iv) = whatsapp_rust::wacore::event::encrypt_event_response_with_secret(
        &payload,
        secret,
        target,
        creator,
        responder,
    )
    .unwrap();
    let mut outer = wa::message::EncEventResponseMessage::default();
    outer.event_creation_message_key = key(target);
    outer.enc_payload = Some(enc);
    outer.enc_iv = Some(iv.to_vec());
    let mut message = wa::Message::default();
    message.enc_event_response_message = MessageField::some(outer);
    message
}

#[test]
fn a_new_message_updates_the_chat_and_notifies_once() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let events = rig.events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.sender_name == "Ana"))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.body == "hi" && n.title == "Ana"
    )));
    let chat = rig.chat(ANA);
    assert_eq!((chat.unread_count, chat.title.as_str()), (1, "Ana"));
    assert!(
        rig.store
            .get_raw_message(&chat.id, &MessageId::new("M1"))
            .unwrap()
            .is_some()
    );

    rig.receive(dm("M1"), wa::Message::text("hi"));
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.core.set_flags(
        &ChatId::new(ANA),
        ChatFlags {
            muted_until: Some(Some(MUTED_FOREVER)),
            ..ChatFlags::default()
        },
    );
    rig.receive(dm("M2"), wa::Message::text("again"));
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
}

#[test]
fn status_broadcast_ingests_statuses_without_creating_chats_and_handles_revoke_mute() {
    use whatsapp_rust::Timestamp;
    use whatsapp_rust::types::events::UserStatusMuteUpdate;

    let rig = Rig::new();
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some("Hello status".into());
    ext.background_argb = Some(0xFF1E6E4F);
    ext.font = Some(wa::message::extended_text_message::FontType::SYSTEM_BOLD);
    let mut text_status = wa::Message::default();
    text_status.extended_text_message = MessageField::some(ext);
    rig.receive(
        Incoming {
            id: "S1",
            chat: "status@broadcast",
            sender: "999@lid",
            sender_alt: Some(ANA),
            from_me: false,
        },
        text_status,
    );
    let events = rig.events();
    let groups = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups.clone()),
            _ => None,
        })
        .expect("statuses loaded");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].author.as_str(), ANA);
    assert_eq!(groups[0].author_name, "Ana");
    assert_eq!(groups[0].unviewed_count, 1);
    assert!(rig.store.list_chats(ChatFilter::All).unwrap().is_empty());
    assert!(
        rig.store
            .get_chat(&ChatId::new("status@broadcast"))
            .unwrap()
            .is_none()
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(_) | BackendEvent::MessageUpserted(_)
    )));
    let active = rig.store.list_active_statuses(0).unwrap();
    assert_eq!(active.len(), 1);
    let stored = &active[0];
    assert_eq!(stored.id, MessageId::new("S1"));
    assert_eq!(stored.wire_author.as_deref(), Some("999@lid"));
    assert!(!stored.outgoing && !stored.viewed);
    assert_eq!(
        stored.content,
        StatusContent::Text {
            text: "Hello status".into(),
            background_argb: 0xFF1E6E4F,
            font: 6,
        }
    );
    assert!(
        rig.store
            .get_status_raw_proto(&stored.id)
            .unwrap()
            .is_some()
    );

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.file_length = Some(1234);
    image.width = Some(800);
    image.height = Some(600);
    image.direct_path = Some("/direct/image".into());
    image.caption = Some("Sunset".into());
    image.jpeg_thumbnail = Some(vec![0xFF, 0xD8, 0xFF, 0xD9]);
    let mut image_status = wa::Message::default();
    image_status.image_message = MessageField::some(image);
    rig.receive(
        Incoming {
            id: "S2",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        image_status,
    );
    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    video.file_length = Some(5555);
    video.width = Some(640);
    video.height = Some(360);
    video.direct_path = Some("/direct/video".into());
    video.seconds = Some(12);
    video.caption = Some("Clip".into());
    let mut video_status = wa::Message::default();
    video_status.video_message = MessageField::some(video);
    rig.receive(
        Incoming {
            id: "S3",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        video_status,
    );
    let active = rig.store.list_active_statuses(0).unwrap();
    let image = active
        .iter()
        .find(|item| item.id.as_str() == "S2")
        .unwrap();
    let StatusContent::Image { media, caption } = &image.content else {
        panic!("image status");
    };
    assert_eq!(media.mime_type, "image/jpeg");
    assert_eq!(media.size_bytes, Some(1234));
    assert_eq!(media.width, Some(800));
    assert_eq!(media.height, Some(600));
    assert_eq!(media.remote_ref.as_deref(), Some("/direct/image"));
    assert_eq!(media.status, MediaStatus::NotDownloaded);
    assert!(media.thumbnail_path.as_ref().is_some_and(|path| path.is_file()));
    assert_eq!(caption.as_deref(), Some("Sunset"));
    let video = active
        .iter()
        .find(|item| item.id.as_str() == "S3")
        .unwrap();
    let StatusContent::Video {
        media,
        caption,
        duration_secs,
    } = &video.content
    else {
        panic!("video status");
    };
    assert_eq!(media.mime_type, "video/mp4");
    assert_eq!(*duration_secs, Some(12));
    assert_eq!(caption.as_deref(), Some("Clip"));
    rig.events();

    let mut mute_action = wa::sync_action_value::UserStatusMuteAction::default();
    mute_action.muted = Some(true);
    let muted_event = UserStatusMuteUpdate::builder()
        .jid(jid::parse(ANA).unwrap())
        .muted(true)
        .timestamp(Timestamp::from_secs(1_700_000_000).unwrap())
        .action(Box::new(mute_action))
        .from_full_sync(false)
        .build();
    ingest::handle(&rig.core, &Event::UserStatusMuteUpdate(muted_event));
    assert_eq!(
        rig.store.list_muted_status_users().unwrap(),
        vec![UserId::new(ANA)]
    );
    let groups = rig
        .events()
        .into_iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups),
            _ => None,
        })
        .expect("statuses reloaded after mute");
    assert!(groups.iter().all(|group| group.muted));
    let mut unmute_action = wa::sync_action_value::UserStatusMuteAction::default();
    unmute_action.muted = Some(false);
    let unmuted_event = UserStatusMuteUpdate::builder()
        .jid(jid::parse(ANA).unwrap())
        .muted(false)
        .timestamp(Timestamp::from_secs(1_700_000_010).unwrap())
        .action(Box::new(unmute_action))
        .from_full_sync(false)
        .build();
    ingest::handle(&rig.core, &Event::UserStatusMuteUpdate(unmuted_event));
    assert!(rig.store.list_muted_status_users().unwrap().is_empty());

    rig.receive(
        Incoming {
            id: "R1",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        revoke("S1"),
    );
    let active = rig.store.list_active_statuses(0).unwrap();
    assert!(active.iter().all(|item| item.id.as_str() != "S1"));
    assert_eq!(active.len(), 2);
}

#[test]
fn only_the_author_can_edit_or_revoke() {
    let rig = Rig::new();
    let from = |id, sender| Incoming {
        id,
        chat: GROUP,
        sender,
        sender_alt: None,
        from_me: false,
    };
    rig.receive(from("M1", ANA), wa::Message::text("original"));
    rig.receive(from("R1", BOB), revoke("M1"));
    assert!(!rig.stored(GROUP, "M1").unwrap().deleted);

    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key("M1");
    reaction.text = Some("👍".into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    rig.receive(from("X1", BOB), message);
    assert_eq!(rig.stored(GROUP, "M1").unwrap().reactions[0].emoji, "👍");

    let mut edit = wa::message::ProtocolMessage::default();
    edit.key = key("M1");
    edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit.edited_message = MessageField::some(wa::Message::text("edited"));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(edit);
    rig.receive(from("E1", ANA), message);
    let stored = rig.stored(GROUP, "M1").unwrap();
    assert!(stored.edited);
    assert_eq!(rig.chat(GROUP).last_message_preview, "edited");

    rig.receive(from("R2", ANA), revoke("M1"));
    assert!(rig.stored(GROUP, "M1").unwrap().deleted);
}

#[test]
fn out_of_order_edit_revoke_and_reaction_apply_when_target_arrives() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.receive(dm("E-LIVE"), edit("LIVE1", "edited live"));
    rig.receive(dm("X-LIVE"), reaction("LIVE1", "👍"));
    rig.receive(dm("R-LIVE"), revoke("LIVE2"));
    rig.receive(
        Incoming {
            id: "E-BOB",
            chat: ANA,
            sender: BOB,
            sender_alt: None,
            from_me: false,
        },
        edit("LIVE1", "bob hacked"),
    );
    assert_eq!(rig.store.data().pending_mutations.len(), 4);
    let _ = rig.events();

    rig.receive(dm("LIVE1"), wa::Message::text("original live"));
    let live = rig.stored(ANA, "LIVE1").unwrap();
    assert!(live.edited);
    assert_eq!(live.kind, MessageKind::Text("edited live".into()));
    assert_eq!(
        live.reactions
            .iter()
            .map(|r| r.emoji.as_str())
            .collect::<Vec<_>>(),
        vec!["👍"]
    );
    assert!(rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.message_id.as_str() == "LIVE1" && n.body == "edited live"
    )));
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("LIVE1"))
            .unwrap()
            .is_empty()
    );

    let _ = rig.events();
    rig.receive(dm("LIVE2"), wa::Message::text("to revoke"));
    assert!(rig.stored(ANA, "LIVE2").unwrap().deleted);
    assert!(!rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.message_id.as_str() == "LIVE2"
    )));
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("LIVE2"))
            .unwrap()
            .is_empty()
    );

    rig.receive(dm("E-H1"), edit("H1", "edited history"));
    rig.receive(dm("X-H1"), reaction("H1", "🎉"));
    rig.receive(dm("R-H2"), revoke("H2"));
    assert_eq!(rig.store.data().pending_mutations.len(), 3);

    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![
        entry("H2", 200, wa::Message::text("to revoke history")),
        entry("H1", 100, wa::Message::text("original history")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);

    let history = rig.stored(ANA, "H1").unwrap();
    assert!(history.edited);
    assert_eq!(history.kind, MessageKind::Text("edited history".into()));
    assert_eq!(
        history
            .reactions
            .iter()
            .map(|r| r.emoji.as_str())
            .collect::<Vec<_>>(),
        vec!["🎉"]
    );
    assert!(rig.stored(ANA, "H2").unwrap().deleted);
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("H1"))
            .unwrap()
            .is_empty()
    );
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("H2"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn pending_edit_waits_for_unavailable_placeholder_to_be_replaced() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "U-EDIT".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info)
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    assert_eq!(
        rig.stored(ANA, "U-EDIT").unwrap().kind,
        MessageKind::Unavailable
    );

    rig.receive(dm("E-U"), edit("U-EDIT", "edited after decrypt"));
    assert_eq!(
        rig.stored(ANA, "U-EDIT").unwrap().kind,
        MessageKind::Unavailable
    );
    assert_eq!(rig.store.data().pending_mutations.len(), 1);

    rig.receive(dm("U-EDIT"), wa::Message::text("original secret"));
    let stored = rig.stored(ANA, "U-EDIT").unwrap();
    assert_eq!(
        stored.kind,
        MessageKind::Text("edited after decrypt".into())
    );
    assert!(stored.edited);
    assert!(
        rig.store
            .take_pending_mutations(&ChatId::new(ANA), &MessageId::new("U-EDIT"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn lid_and_phone_addresses_share_one_chat() {
    let rig = Rig::new();
    let lid = "777000@lid";
    let by_lid = |id, alt| Incoming {
        id,
        chat: lid,
        sender: lid,
        sender_alt: alt,
        from_me: false,
    };
    rig.receive(by_lid("M1", None), wa::Message::text("one"));
    assert_eq!(rig.store.list_chats(ChatFilter::All).unwrap().len(), 1);
    rig.receive(by_lid("M2", Some(ANA)), wa::Message::text("two"));
    rig.receive(by_lid("M3", None), wa::Message::text("three"));
    let chats = rig.store.list_chats(ChatFilter::All).unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].id.as_str(), ANA);
    assert_eq!(chats[0].unread_count, 3);
    assert!(rig.stored(ANA, "M1").is_some() && rig.stored(ANA, "M3").is_some());
}

#[test]
fn history_sync_ingests_conversations_and_keeps_early_flags() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.core.set_flags(
        &chat,
        ChatFlags {
            pinned: Some(true),
            ..ChatFlags::default()
        },
    );
    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.name = Some("Ana Pérez".into());
    conversation.unread_count = Some(2);
    conversation.mute_end_time = Some(u64::MAX);
    conversation.messages = vec![
        entry("H3", 300, revoke("H2")),
        entry("H2", 200, wa::Message::text("second")),
        entry("H1", 100, wa::Message::text("first")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    assert_eq!(ingest::history(&rig.core, &sync), vec![(chat, 2)]);

    let summary = rig.chat(ANA);
    assert_eq!(summary.title, "Ana Pérez");
    assert_eq!(summary.unread_count, 2);
    assert_eq!(summary.last_message_ts, 200);
    assert_eq!(summary.last_message_preview, "This message was deleted");
    assert_eq!(summary.muted_until, Some(MUTED_FOREVER));
    assert!(summary.pinned);
    assert!(rig.stored(ANA, "H2").unwrap().deleted);
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
}

#[test]
fn history_conversation_batches_existing_updates_new_messages_and_wire_senders() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Core::new(store.clone(), worker.sink(), dir);
    let own_str = "15559999999@s.whatsapp.net";
    let own = jid::parse(own_str).unwrap();
    core.set_own(Some(&own), None);
    let chat = ChatId::new(GROUP);

    store
        .upsert_message(&MessageItem {
            id: MessageId::new("H1"),
            chat_id: chat.clone(),
            sender_id: UserId::new(own_str),
            sender_name: "You".into(),
            outgoing: true,
            timestamp: 100,
            kind: MessageKind::Text("existing".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Sent,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        })
        .unwrap();
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("H2"),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 150,
            kind: MessageKind::Unavailable,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        })
        .unwrap();

    let lid = "777111@lid";
    let pn = "15550003333@s.whatsapp.net";
    let info =
        |id: &str, ts: u64, from_me: bool, participant: Option<&str>, message: wa::Message| {
            let mut key = wa::MessageKey::default();
            key.id = Some(id.into());
            key.from_me = Some(from_me);
            key.participant = participant.map(str::to_owned);
            let mut info = wa::WebMessageInfo::default();
            info.key = MessageField::some(key);
            info.message = MessageField::some(message);
            info.message_timestamp = Some(ts);
            info
        };
    let wrap = |info: wa::WebMessageInfo| {
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };

    let mut h1 = info("H1", 100, true, None, wa::Message::text("existing"));
    h1.starred = Some(true);
    h1.status = Some(wa::web_message_info::Status::DELIVERY_ACK);
    let mut conversation = wa::Conversation::default();
    conversation.id = GROUP.into();
    conversation.name = Some("Team Sync".into());
    conversation.unread_count = Some(2);
    conversation.conversation_timestamp = Some(300);
    conversation.messages = vec![
        wrap(h1),
        wrap(info(
            "H2",
            200,
            false,
            Some(ANA),
            wa::Message::text("replaced placeholder"),
        )),
        wrap(info(
            "H3",
            300,
            false,
            Some(lid),
            wa::Message::text("fresh group message"),
        )),
    ];
    let mut mapping = wa::PhoneNumberToLIDMapping::default();
    mapping.pn_jid = Some(pn.into());
    mapping.lid_jid = Some(lid.into());
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    sync.phone_number_to_lid_mappings = vec![mapping];

    assert_eq!(ingest::history(&core, &sync), vec![(chat.clone(), 2)]);

    let h1 = store
        .get_message(&chat, &MessageId::new("H1"))
        .unwrap()
        .unwrap();
    assert!(h1.starred);
    assert_eq!(h1.receipt, ReceiptState::Delivered);
    assert_eq!(h1.kind, MessageKind::Text("existing".into()));

    let h2 = store
        .get_message(&chat, &MessageId::new("H2"))
        .unwrap()
        .unwrap();
    assert_eq!(h2.kind, MessageKind::Text("replaced placeholder".into()));
    assert_eq!(h2.timestamp, 200);

    let h3 = store
        .get_message(&chat, &MessageId::new("H3"))
        .unwrap()
        .unwrap();
    assert_eq!(h3.kind, MessageKind::Text("fresh group message".into()));
    assert_eq!(h3.sender_id, UserId::new(pn));
    assert_eq!(h3.timestamp, 300);
    assert!(
        store
            .get_raw_message(&chat, &MessageId::new("H3"))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.get_wire_sender(&chat, &MessageId::new("H3")).unwrap(),
        Some(lid.to_owned())
    );

    let summary = store.get_chat(&chat).unwrap().unwrap();
    assert_eq!(summary.title, "Team Sync");
    assert_eq!(summary.last_message_ts, 300);
    assert_eq!(summary.last_message_preview, "fresh group message");
    assert_eq!(summary.unread_count, 2);
}

fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65_535).collect()
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunks.len();
        out.push(u8::from(last));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

#[test]
fn on_demand_history_sync_reports_session_and_added_messages() {
    use whatsapp_rust::types::events::LazyHistorySync;
    use whatsapp_rust::waproto::protobuf::Message as _;

    let rig = Rig::new();
    let mut key = wa::MessageKey::default();
    key.id = Some("H1".into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text("older"));
    info.message_timestamp = Some(100);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);
    let event = Event::HistorySync(Box::new(
        LazyHistorySync::new(compressed.into(), raw.len(), 3, None, None)
            .with_peer_data_request_session_id(Some("session-1".into())),
    ));

    let signals = ingest::handle(&rig.core, &event);
    assert!(signals.contains(&ingest::Signal::OnDemandHistorySynced {
        session_id: "session-1".into(),
        chats: vec![(ChatId::new(ANA), 1)],
    }));
    assert_eq!(
        ingest::history(&rig.core, &sync),
        vec![(ChatId::new(ANA), 0)]
    );
}

#[test]
fn history_stream_ingests_conversations_applies_lid_mappings_and_marks_staged_chunk_ingested() {
    use whatsapp_rust::types::events::LazyHistorySync;
    use whatsapp_rust::waproto::protobuf::Message as _;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);

    let lid = "777123@lid";
    let mut key = wa::MessageKey::default();
    key.id = Some("LH1".into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text("hello from lid"));
    info.message_timestamp = Some(100);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = lid.into();
    conversation.messages = vec![entry];

    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let mut mapping = wa::PhoneNumberToLIDMapping::default();
    mapping.pn_jid = Some(ANA.into());
    mapping.lid_jid = Some(lid.into());
    sync.phone_number_to_lid_mappings = vec![mapping];
    let mut pushname = wa::Pushname::default();
    pushname.id = Some(ANA.into());
    pushname.pushname = Some("Ana Push".into());
    sync.pushnames = vec![pushname];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);

    let staged = StagedHistoryKey {
        chat: "15559999999@s.whatsapp.net".into(),
        sender: "15559999999@s.whatsapp.net".into(),
        id: "sync-chunk-1".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(100),
        progress: Some(100),
        session_id: Some("session-1".into()),
    };
    store
        .stage_history_chunk(&staged, &meta, &compressed, 50)
        .unwrap();

    let event = Event::HistorySync(Box::new(
        LazyHistorySync::new(compressed.into(), raw.len(), 0, Some(100), Some(100))
            .with_peer_data_request_session_id(Some("session-1".into())),
    ));
    let signals = ingest::handle(&core, &event);
    assert!(signals.contains(&ingest::Signal::OnDemandHistorySynced {
        session_id: "session-1".into(),
        chats: vec![(ChatId::new(ANA), 1)],
    }));
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    let chat = ChatId::new(ANA);
    assert_eq!(core.resolve_merged(&ChatId::new(lid)), chat);
    let stored = core.get_message(&chat, &MessageId::new("LH1")).unwrap();
    assert_eq!(stored.kind, MessageKind::Text("hello from lid".into()));
    assert_eq!(stored.sender_id, UserId::new(ANA));
    assert_eq!(
        core.contact(ANA).and_then(|contact| contact.push_name),
        Some("Ana Push".into())
    );
}

#[test]
fn recover_staged_chunks_ingests_persisted_chunk_on_startup() {
    use whatsapp_rust::waproto::protobuf::Message as _;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);

    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some("RS1".into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(wa::Message::text("recovered"));
    info.message_timestamp = Some(200);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);

    let key = StagedHistoryKey {
        chat: "15559999999@s.whatsapp.net".into(),
        sender: "15559999999@s.whatsapp.net".into(),
        id: "sync-recover-1".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(3),
        chunk_order: Some(0),
        progress: Some(100),
        session_id: None,
    };
    store
        .stage_history_chunk(&key, &meta, &compressed, super::core::now())
        .unwrap();

    super::worker::recover_staged_chunks(&core);
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    let stored = core
        .get_message(&ChatId::new(ANA), &MessageId::new("RS1"))
        .unwrap();
    assert_eq!(stored.kind, MessageKind::Text("recovered".into()));

    let bad_key = StagedHistoryKey {
        id: "sync-recover-2".into(),
        ..key
    };
    store
        .stage_history_chunk(&bad_key, &meta, b"not a zlib payload", super::core::now())
        .unwrap();
    super::worker::recover_staged_chunks(&core);
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_pending_staged_history_notifications(i64::MAX)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn group_ticks_turn_blue_only_when_everyone_read() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let member = |id: &str| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
    };
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "G".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![member("me"), member(ANA), member(BOB)],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        })
        .unwrap();
    let ids = [MessageId::new("M1")];
    assert!(
        rig.core
            .group_reads(&chat, &ids, &UserId::new(ANA))
            .0
            .is_empty()
    );
    assert_eq!(rig.core.group_reads(&chat, &ids, &UserId::new(BOB)).0, ids);
}

#[test]
fn paging_around_a_message() {
    let rig = Rig::new();
    for i in 0..450 {
        rig.receive(dm(&format!("M{i:03}")), wa::Message::text("x"));
    }
    rig.events();
    actions::load_around(&rig.core, ChatId::new(ANA), MessageId::new("M100"), 11);
    let Some(BackendEvent::MessagesAroundLoaded { messages, .. }) = rig.events().pop() else {
        panic!("no page");
    };
    let ids: Vec<_> = messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids.first(), Some(&"M095"));
    assert_eq!(ids.last(), Some(&"M105"));
    assert_eq!(ids.len(), 11);

    actions::load_messages(&rig.core, ChatId::new(ANA), None, 20);
    assert!(matches!(
        rig.events().pop(),
        Some(BackendEvent::MessagesLoaded { messages, has_more: true, .. }) if messages.len() == 20
    ));
}

#[tokio::test]
async fn sending_while_offline_fails_visibly_and_can_be_deleted() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&rig.core, &chat, "hello".into(), None, Vec::new()).unwrap();
    let id = delivery.id.clone();
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Pending
    );
    outgoing::deliver(rig.core.clone(), None, delivery).await;
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Failed
    );
    assert_eq!(rig.chat(ANA).last_receipt, Some(ReceiptState::Failed));
    actions::delete_message(rig.core.clone(), None, chat, id.clone(), true).await;
    assert!(rig.stored(ANA, id.as_str()).is_none());
}

#[tokio::test]
async fn worker_hydrates_offline_then_shuts_down() {
    let store = Arc::new(MemStore::default());
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-test-media"),
    };
    let settings = AppSettings {
        notification_preview: false,
        ..AppSettings::default()
    };
    assert!(app.send(UiCommand::UpdateSettings(settings.clone())));
    assert!(app.send(UiCommand::Shutdown));
    run_worker(config, store.clone(), worker).await;

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        events,
        [
            BackendEvent::SettingsLoaded(AppSettings::default()),
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::All,
                chats: Vec::new()
            },
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Archived,
                chats: Vec::new()
            },
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Locked,
                chats: Vec::new()
            },
            BackendEvent::LabelsLoaded(Vec::new()),
            BackendEvent::StatusesLoaded(Vec::new()),
            BackendEvent::CallLogsLoaded(Vec::new()),
            BackendEvent::SettingsLoaded(settings.clone()),
        ]
    );
    assert_eq!(store.load_settings().unwrap(), settings);
}

#[test]
fn worker_serves_message_loads_and_search_asynchronously() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let chat = ChatId::new(ANA);
    store
        .upsert_chat(&ChatSummary {
            id: chat.clone(),
            kind: ChatKind::Direct,
            title: "Ana".into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: "hello searchable world".into(),
            last_sender: None,
            last_media: None,
            last_message_ts: 100,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        })
        .unwrap();
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("M1"),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 100,
            kind: MessageKind::Text("hello searchable world".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        })
        .unwrap();
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-test-media"),
    };
    let handle = spawn_worker(config, store, worker);
    assert!(app.send(UiCommand::LoadMessages {
        chat: chat.clone(),
        before: None,
        limit: 50,
    }));
    assert!(app.send(UiCommand::LoadMessagesAround {
        chat: chat.clone(),
        message_id: MessageId::new("M1"),
        limit: 10,
    }));
    assert!(app.send(UiCommand::Search {
        request_id: 1,
        query: "searchable".into(),
        chat: None,
        filter: None,
        limit: 20,
    }));
    assert!(app.send(UiCommand::Search {
        request_id: 2,
        query: "world".into(),
        chat: None,
        filter: None,
        limit: 20,
    }));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    let mut loaded = false;
    let mut around = false;
    let mut latest_search = false;
    loop {
        app.drain_events(&mut events);
        for event in events.drain(..) {
            match event {
                BackendEvent::MessagesLoaded { messages, .. }
                    if messages.len() == 1 && messages[0].id.as_str() == "M1" =>
                {
                    loaded = true;
                }
                BackendEvent::MessagesAroundLoaded { messages, .. } if messages.len() == 1 => {
                    around = true;
                }
                BackendEvent::SearchResults {
                    request_id: 2,
                    hits,
                    ..
                } if hits.len() == 1 && hits[0].message_id.as_str() == "M1" => {
                    latest_search = true;
                }
                _ => {}
            }
        }
        if loaded && around && latest_search {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for async reads"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(app.send(UiCommand::Shutdown));
    let stop_deadline = Instant::now() + Duration::from_secs(5);
    while !handle.is_finished() {
        assert!(Instant::now() < stop_deadline, "worker did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
    handle.join().unwrap();
}

#[test]
fn set_avatar_persists_on_chat_and_contact() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let mut summary = rig.core.blank_chat(&chat);
    summary.title = "Ana".into();
    summary.initials = "A".into();
    rig.core.store.upsert_chat(&summary).unwrap();
    let _ = rig.events();

    let path = rig.core.avatar_path(&chat, "pic-1");
    rig.core.set_avatar(&chat, Some(path.clone()));
    assert_eq!(rig.chat(ANA).avatar_path, Some(path.clone()));
    assert_eq!(
        rig.core.contact(ANA).and_then(|c| c.avatar_path),
        Some(path.clone())
    );
    let events = rig.events();
    assert!(events.iter().any(
        |e| matches!(e, BackendEvent::ChatUpserted(c) if c.avatar_path == Some(path.clone()))
    ));
    assert!(events.iter().any(
        |e| matches!(e, BackendEvent::ContactInfoLoaded(c) if c.avatar_path == Some(path.clone()))
    ));

    assert_ne!(rig.core.avatar_path(&chat, "pic-2"), path);

    rig.core.set_avatar(&chat, None);
    assert_eq!(rig.chat(ANA).avatar_path, None);
    assert_eq!(rig.core.contact(ANA).and_then(|c| c.avatar_path), None);
}

#[test]
fn merge_chats_with_pending_reads_and_deferred_flags_does_not_deadlock() {
    let rig = Rig::new();
    let lid_jid = jid::parse("999001@lid").unwrap();
    let pn_jid = jid::parse(ANA).unwrap();
    let lid = ChatId::new("999001@lid");
    let pn = ChatId::new(ANA);

    rig.core.set_flags(&lid, ChatFlags::pinned(true));
    rig.core
        .store
        .upsert_chat(&rig.core.blank_chat(&lid))
        .unwrap();
    super::core::lock(&rig.core.pending_reads)
        .entry(lid.clone())
        .or_default()
        .push((None, vec!["m1".into()]));
    super::core::lock(&rig.core.pending_unreads).insert(lid.clone());

    rig.core.learn(&lid_jid, &pn_jid);

    assert_eq!(rig.core.resolve_merged(&lid), pn);
    assert!(
        super::core::lock(&rig.core.pending_reads)
            .get(&lid)
            .is_none()
    );
    assert_eq!(
        super::core::lock(&rig.core.pending_reads)
            .get(&pn)
            .map(Vec::len),
        Some(1)
    );
    assert!(!super::core::lock(&rig.core.pending_unreads).contains(&lid));
    assert!(super::core::lock(&rig.core.pending_unreads).contains(&pn));
    assert!(rig.chat(ANA).pinned);
}

#[test]
fn undecryptable_message_stores_placeholder_and_replaces_when_resent() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "u1".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info.clone())
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);

    let placeholder = rig.stored(ANA, "u1").unwrap();
    assert_eq!(placeholder.kind, MessageKind::Unavailable);
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.receive(dm("u1"), wa::Message::text("finally decrypted"));

    let replaced = rig.stored(ANA, "u1").unwrap();
    assert_eq!(replaced.kind, MessageKind::Text("finally decrypted".into()));
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

#[test]
fn group_undecryptable_placeholder_remembers_wire_sender_for_retry() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let group = "120363000000000001@g.us";
    let lid = "203040904720543@lid";
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(group).unwrap(),
            sender: jid::parse(lid).unwrap(),
            is_group: true,
            ..MessageSource::default()
        },
        id: "U-GROUP".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info)
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    let placeholder = rig.stored(group, "U-GROUP").unwrap();
    assert_eq!(placeholder.kind, MessageKind::Unavailable);
    assert_eq!(rig.core.wire_sender(&placeholder), lid);
}

#[test]
fn durability_hook_persists_once_and_announces_on_live_batch() {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};

    let rig = Rig::new();
    let info = MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "d1".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    };
    let msg = InboundMessage::builder()
        .message(Arc::new(wa::Message::text("durable hello")))
        .info(Arc::new(info))
        .build();
    ingest::persist_batch(&rig.core, std::slice::from_ref(&msg));
    let _ = rig.events();

    let signals = ingest::handle(
        &rig.core,
        &Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from(vec![msg]))
                .origin(BatchOrigin::Live)
                .hook_committed(true)
                .build(),
        ),
    );
    assert!(signals.is_empty());
    assert_eq!(rig.chat(ANA).unread_count, 1);
    assert!(
        rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.message_id.as_str() == "d1"))
    );
}

#[test]
fn announcement_comments_attach_to_parent_and_stay_out_of_main_timeline() {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};

    let rig = Rig::new();
    rig.receive(from("POST1", GROUP, ANA), wa::Message::text("Community post"));
    let _ = rig.events();
    let source = MessageSource {
        chat: jid::parse(GROUP).unwrap(),
        sender: jid::parse(BOB).unwrap(),
        is_group: true,
        ..MessageSource::default()
    };
    let info = MessageInfo {
        source,
        id: "C1".into(),
        push_name: "Bob".into(),
        ..MessageInfo::default()
    };
    let mut parent_key = wa::MessageKey::default();
    parent_key.id = Some("POST1".into());
    let inbound = InboundMessage::builder()
        .message(Arc::new(wa::Message::text("Nice post!")))
        .info(Arc::new(info))
        .comment_target(Box::new(parent_key))
        .build();
    let event = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound.clone()]))
            .origin(BatchOrigin::Live)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST1");
    assert!(rig.stored(GROUP, "C1").is_none());
    assert_eq!(rig.store.list_messages(&chat, None, 10).unwrap().len(), 1);
    let comments = rig.core.comments(&chat, &parent);
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "Nice post!");
    assert_eq!(comments[0].sender_name, "Bob");
    assert!(!comments[0].outgoing);
    assert_eq!(comments[0].parent_message_id, parent);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageCommentsLoaded {
            chat: event_chat,
            parent_message_id,
            comments,
        } if event_chat == &chat && parent_message_id == &parent && comments.len() == 1
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CommentCountsUpdated { chat: event_chat, counts }
            if event_chat == &chat && counts == &vec![(parent.clone(), 1)]
    )));
    assert_eq!(rig.chat(GROUP).unread_count, 1);
    assert_eq!(rig.chat(GROUP).last_message_preview, "Community post");

    let duplicate = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound]))
            .origin(BatchOrigin::Live)
            .build(),
    );
    ingest::handle(&rig.core, &duplicate);
    assert_eq!(rig.core.comments(&chat, &parent).len(), 1);
    assert!(!rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::MessageCommentsLoaded { .. }
    )));
}

#[tokio::test]
async fn offline_comment_send_reports_clean_error_and_persists_nothing() {
    let rig = Rig::new();
    rig.receive(from("POST1", GROUP, ANA), wa::Message::text("Community post"));
    let _ = rig.events();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST1");
    actions::send_message_comment(
        rig.core.clone(),
        None,
        chat.clone(),
        parent.clone(),
        "Nice post!".into(),
    )
    .await;
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("Not connected")
    )));
    assert!(rig.core.comments(&chat, &parent).is_empty());
}

#[test]
fn contact_removed_and_number_changed_update_and_merge_chats() {
    use whatsapp_rust::types::events::{ContactNumberChanged, ContactRemoved};
    use whatsapp_rust::wacore::time::Timestamp;

    let rig = Rig::new();
    rig.core
        .update_contact(ANA, Some("Ana Saved"), Some("AnaPush"));
    let mut chat = rig.core.blank_chat(&ChatId::new(ANA));
    chat.title = "Ana Saved".into();
    rig.core.store.upsert_chat(&chat).unwrap();

    ingest::handle(
        &rig.core,
        &Event::ContactRemoved(
            ContactRemoved::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(Timestamp::from_secs(4_000).unwrap())
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.core.contact(ANA).and_then(|c| c.name), None);
    assert_eq!(rig.chat(ANA).title, "AnaPush");

    let new_pn = "573009999999@s.whatsapp.net";
    ingest::handle(
        &rig.core,
        &Event::ContactNumberChanged(
            ContactNumberChanged::builder()
                .old_jid(jid::parse(ANA).unwrap())
                .new_jid(jid::parse(new_pn).unwrap())
                .timestamp(Timestamp::from_secs(4_100).unwrap())
                .build(),
        ),
    );
    assert_eq!(
        rig.core.resolve_merged(&ChatId::new(ANA)),
        ChatId::new(new_pn)
    );
    assert!(rig.core.get_chat(&ChatId::new(new_pn)).is_some());
}

#[test]
fn unarchive_chats_setting_update_inverts_keep_chats_archived_and_persists() {
    use whatsapp_rust::types::events::UnarchiveChatsSettingUpdate;
    let rig = Rig::new();
    for unarchive in [true, false] {
        let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
        action.unarchive_chats = Some(unarchive);
        let update = UnarchiveChatsSettingUpdate::builder()
            .unarchive_chats(unarchive)
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
            .action(Box::new(action))
            .from_full_sync(false)
            .build();
        ingest::handle(&rig.core, &Event::UnarchiveChatsSettingUpdate(update));
        assert_eq!(rig.core.settings().keep_chats_archived, !unarchive);
        assert_eq!(
            rig.store.load_settings().unwrap().keep_chats_archived,
            !unarchive
        );
        assert!(rig.events().iter().any(|event| matches!(
            event,
            BackendEvent::SettingsLoaded(settings)
                if settings.keep_chats_archived == !unarchive
        )));
    }
}

#[test]
fn contacts_and_starred_loads_return_sorted_and_scoped_results() {
    let rig = Rig::new();
    let zoe = ContactInfo {
        id: UserId::new(ANA),
        name: Some("Zoe".into()),
        push_name: None,
        phone: Some("15550001111".into()),
        about: None,
        avatar_path: None,
    };
    let ana = ContactInfo {
        id: UserId::new(BOB),
        name: Some("Ana".into()),
        push_name: None,
        phone: Some("15550002222".into()),
        about: None,
        avatar_path: None,
    };
    rig.store.upsert_contact(&zoe).unwrap();
    rig.store.upsert_contact(&ana).unwrap();
    actions::load_contacts(&rig.core);
    let events = rig.events();
    let contacts = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::ContactsLoaded(contacts) => Some(contacts.clone()),
            _ => None,
        })
        .expect("contacts event");
    assert_eq!(
        contacts
            .iter()
            .map(|c| c.display_name())
            .collect::<Vec<_>>(),
        ["Ana", "Zoe"]
    );

    let make = |id: &str, chat: &str, ts: i64, starred: bool| MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new(chat),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    };
    let mut deleted = make("deleted", ANA, 90, true);
    deleted.deleted = true;
    rig.store
        .upsert_messages(&[
            make("old", ANA, 10, true),
            make("other", BOB, 20, true),
            make("new", ANA, 30, true),
            make("plain", ANA, 40, false),
            deleted,
        ])
        .unwrap();
    actions::load_starred(&rig.core, None, 10);
    let events = rig.events();
    let all = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StarredMessagesLoaded {
                chat: None,
                messages,
            } => Some(messages.clone()),
            _ => None,
        })
        .expect("global starred event");
    assert_eq!(
        all.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["new", "other", "old"]
    );
    actions::load_starred(&rig.core, Some(ChatId::new(ANA)), 10);
    let events = rig.events();
    let scoped = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StarredMessagesLoaded {
                chat: Some(chat),
                messages,
            } if chat.as_str() == ANA => Some(messages.clone()),
            _ => None,
        })
        .expect("chat starred event");
    assert_eq!(
        scoped.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["new", "old"]
    );
}

#[tokio::test]
async fn save_and_remove_contact_update_local_contact_and_chat() {
    let rig = Rig::new();
    actions::save_contact(
        rig.core.clone(),
        None,
        UserId::new(ANA),
        "Ana Saved".into(),
        "Ana".into(),
    )
    .await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(info)
            if info.id.as_str() == ANA && info.name.as_deref() == Some("Ana Saved")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id.as_str() == ANA && chat.title == "Ana Saved"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("Not connected")
    )));
    assert_eq!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .as_deref(),
        Some("Ana Saved")
    );
    assert_eq!(rig.chat(ANA).title, "Ana Saved");

    let lid = "123456789@lid";
    rig.core
        .learn(&jid::parse(ANA).unwrap(), &jid::parse(lid).unwrap());
    actions::save_contact(
        rig.core.clone(),
        None,
        UserId::new(lid),
        "Ana Via Lid".into(),
        "Ana".into(),
    )
    .await;
    rig.events();
    assert_eq!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .as_deref(),
        Some("Ana Via Lid")
    );
    assert!(
        rig.store
            .get_contact(&UserId::new(lid))
            .unwrap()
            .is_none()
    );

    let unknown_lid = UserId::new("999999@lid");
    actions::save_contact(
        rig.core.clone(),
        None,
        unknown_lid.clone(),
        "Nobody".into(),
        "Nobody".into(),
    )
    .await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("phone number")
    )));
    assert!(rig.store.get_contact(&unknown_lid).unwrap().is_none());

    actions::remove_contact(rig.core.clone(), None, UserId::new(ANA)).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(info)
            if info.id.as_str() == ANA && info.name.is_none()
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id.as_str() == ANA && chat.title == "+15550001111"
    )));
    assert_eq!(rig.chat(ANA).title, "+15550001111");
    assert!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .is_none()
    );
}

#[tokio::test]
async fn start_chat_by_phone_validates_number_and_requires_connection() {
    let rig = Rig::new();
    actions::start_chat_by_phone(rig.core.clone(), None, "123".into()).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("country code")
    )));
    actions::start_chat_by_phone(rig.core.clone(), None, "+57 300 123 4567".into()).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("Not connected")
    )));
    assert!(
        rig.store
            .get_chat(&ChatId::new("573001234567@s.whatsapp.net"))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn clear_chat_keeps_row_and_respects_starred_policy() {
    let rig = Rig::new();
    let chat_id = ChatId::new(ANA);
    let now = super::core::now();
    let mut summary = rig.core.blank_chat(&chat_id);
    summary.title = "Ana".into();
    summary.last_message_ts = now - 10;
    summary.last_message_preview = "newer".into();
    summary.unread_count = 2;
    rig.store.upsert_chat(&summary).unwrap();
    let make = |id: &str, ts: i64, starred: bool| MessageItem {
        id: MessageId::new(id),
        chat_id: chat_id.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    };
    rig.store
        .upsert_messages(&[make("keep", now - 20, true), make("plain", now - 10, false)])
        .unwrap();

    actions::clear_chat(rig.core.clone(), None, chat_id.clone(), false).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessagesLoaded { chat, messages, .. }
            if chat == &chat_id
                && messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>() == ["keep"]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id == chat_id && chat.last_message_preview == "keep" && chat.unread_count == 1
    )));
    assert!(rig.stored(ANA, "plain").is_none());
    assert!(rig.stored(ANA, "keep").is_some());
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("Not connected")
    )));

    actions::clear_chat(rig.core.clone(), None, chat_id.clone(), true).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessagesLoaded { chat, messages, .. }
            if chat == &chat_id && messages.is_empty()
    )));
    let chat = rig.chat(ANA);
    assert_eq!(chat.last_message_preview, "");
    assert_eq!(chat.last_message_ts, 0);
    assert_eq!(chat.unread_count, 0);
    assert!(rig.store.get_chat(&chat_id).unwrap().is_some());
}

#[test]
fn lid_mappings_and_wire_senders_survive_core_restart() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let lid_str = "888000@lid";
    let pn_str = "15550009999@s.whatsapp.net";
    let lid_jid = jid::parse(lid_str).unwrap();
    let pn_jid = jid::parse(pn_str).unwrap();
    let group = "1203639999@g.us";
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    let stored_msg = {
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(store.clone(), worker.sink(), dir.clone());
        core.set_own(Some(&own), None);
        core.learn(&lid_jid, &pn_jid);
        assert!(core.knows_lid(lid_str));
        assert_eq!(core.canonical(&lid_jid, None), pn_str);

        let source = MessageSource {
            chat: jid::parse(group).unwrap(),
            sender: lid_jid.clone(),
            is_group: true,
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: "GM1".into(),
            push_name: "Lid User".into(),
            ..MessageInfo::default()
        };
        let event = batch(wa::Message::text("group hello"), info);
        ingest::handle(&core, &event);
        let stored = core
            .get_message(&ChatId::new(group), &MessageId::new("GM1"))
            .unwrap();
        assert_eq!(stored.sender_id.as_str(), pn_str);
        assert_eq!(core.wire_sender(&stored), lid_str);
        stored
    };

    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir);
    assert!(core.knows_lid(lid_str));
    assert_eq!(core.canonical(&lid_jid, None), pn_str);
    assert_eq!(core.wire_sender(&stored_msg), lid_str);
}

#[test]
fn joined_groups_without_messages_appear_once_and_a_backlog_stays_below_real_chats() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let community = ChatId::new("1203631111@g.us");
    let existing = ChatId::new(GROUP);
    rig.core
        .add_joined_groups(vec![(existing.clone(), Some("Group".into()))]);
    let added = rig.core.add_joined_groups(vec![
        (community.clone(), Some("Book Club Community".into())),
        (existing.clone(), Some("Renamed".into())),
    ]);
    assert_eq!(added, 1);
    let joined = rig.store.get_chat(&community).unwrap().unwrap();
    assert_eq!(joined.title, "Book Club Community");
    assert!(joined.last_message_ts > 0);
    assert_eq!(
        rig.store.get_chat(&existing).unwrap().unwrap().title,
        "Group"
    );
    assert_eq!(
        rig.core
            .add_joined_groups(vec![(community.clone(), Some("Again".into()))]),
        0
    );

    let backlog: Vec<(ChatId, Option<String>)> = (0..10)
        .map(|n| (ChatId::new(format!("12036300{n}@g.us")), None))
        .collect();
    assert_eq!(rig.core.add_joined_groups(backlog.clone()), 10);
    for (id, _) in backlog {
        assert_eq!(rig.store.get_chat(&id).unwrap().unwrap().last_message_ts, 0);
    }
}

#[test]
fn updates_from_unknown_groups_add_the_chat_unless_we_left() {
    use whatsapp_rust::types::events::GroupUpdate;
    use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
    let rig = Rig::new();
    let update = |group: &str, action: GroupNotificationAction| {
        Event::GroupUpdate(
            GroupUpdate::builder()
                .group_jid(jid::parse(group).unwrap())
                .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
                .is_lid_addressing_mode(false)
                .action(Box::new(action))
                .build(),
        )
    };
    let me = || {
        GroupParticipantInfo::builder()
            .jid(jid::parse("15559999999@s.whatsapp.net").unwrap())
            .build()
    };
    let joined = ChatId::new("1203632222@g.us");
    let added = || {
        update(
            joined.as_str(),
            GroupNotificationAction::add()
                .participants(vec![me()])
                .build(),
        )
    };
    assert_eq!(
        ingest::handle(&rig.core, &added()),
        vec![ingest::Signal::JoinedGroup {
            chat: joined.clone(),
            at: 1_700_000_000
        }]
    );
    let removed = update(
        "1203633333@g.us",
        GroupNotificationAction::remove()
            .participants(vec![me()])
            .build(),
    );
    assert!(ingest::handle(&rig.core, &removed).is_empty());
    assert!(rig.core.add_joined_group(&joined, None, 1_700_000_000));
    assert!(ingest::handle(&rig.core, &added()).is_empty());
    assert_eq!(
        rig.store
            .get_chat(&joined)
            .unwrap()
            .unwrap()
            .last_message_ts,
        1_700_000_000
    );
}

#[test]
fn cached_participant_avatars_reach_the_ui_without_refetching() {
    let rig = Rig::new();
    let cached = ChatId::new(ANA);
    let missing = ChatId::new("15550009999@s.whatsapp.net");
    let path = rig.core.avatar_path(&cached, "pic-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"jpeg").unwrap();
    rig.core.set_avatar(&cached, Some(path.clone()));
    let _ = rig.events();

    let to_fetch = rig
        .core
        .emit_cached_avatars(vec![cached.clone(), missing.clone()]);

    assert_eq!(to_fetch, [missing]);
    assert!(rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::ContactInfoLoaded(c) if c.id.as_str() == ANA && c.avatar_path == Some(path.clone())
    )));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn incoming_mentions_resolve_lids_and_everyone() {
    let rig = Rig::new();
    rig.core
        .learn(&jid::parse("888000@lid").unwrap(), &jid::parse(BOB).unwrap());
    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec!["888000@lid".into(), ANA.into()];
    context.non_jid_mentions = Some(1);
    let message = wa::Message::text_with_context("@888000 and @15550001111, @all hi", context);
    let from = Incoming {
        id: "G1",
        chat: GROUP,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    };
    rig.receive(from, message);

    let stored = rig.stored(GROUP, "G1").unwrap();
    assert_eq!(
        stored.mentions,
        vec![
            Mention {
                token: "888000".into(),
                user: Some(UserId::new(BOB)),
                wire: Some("888000@lid".into()),
            },
            Mention {
                token: "15550001111".into(),
                user: Some(UserId::new(ANA)),
                wire: Some(ANA.into()),
            },
            Mention::everyone("all"),
        ]
    );
}

#[test]
fn ingests_pins_keeps_ephemeral_view_once_and_link_previews() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hello"));

    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = key("M1");
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(pin);
    let mut info = wa::MessageContextInfo::default();
    info.message_add_on_duration_in_secs = Some(86_400);
    message.message_context_info = MessageField::some(info);
    rig.receive(dm("PIN1"), message);
    let summary = rig.chat(ANA);
    assert_eq!(summary.pinned_message_id, Some(MessageId::new("M1")));
    let until = summary.pinned_until.unwrap();
    assert!(until > super::core::now());

    let mut unpin = wa::message::PinInChatMessage::default();
    unpin.key = key("M1");
    unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(unpin);
    rig.receive(dm("PIN2"), message);
    assert_eq!(rig.chat(ANA).pinned_message_id, None);

    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key("M1");
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(keep);
    rig.receive(dm("KEEP1"), message);
    assert!(rig.stored(ANA, "M1").unwrap().kept);

    let mut undo = wa::message::KeepInChatMessage::default();
    undo.key = key("M1");
    undo.keep_type = Some(wa::KeepType::UndoKeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(undo);
    rig.receive(dm("KEEP2"), message);
    assert!(!rig.stored(ANA, "M1").unwrap().kept);

    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
    protocol.ephemeral_expiration = Some(604_800);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    rig.receive(dm("EPH1"), message);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 604_800);

    let mut context = wa::ContextInfo::default();
    context.expiration = Some(86_400);
    rig.receive(
        dm("EPH2"),
        wa::Message::text_with_context("disappearing", context),
    );
    assert_eq!(
        rig.stored(ANA, "EPH2")
            .unwrap()
            .ephemeral_expiration,
        86_400
    );

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.view_once = Some(true);
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut view_once = wa::Message::default();
    view_once.view_once_message_v2 = MessageField::some(wrapper);
    rig.receive(dm("VO1"), view_once);
    let stored = rig.stored(ANA, "VO1").unwrap();
    assert!(stored.view_once);
    assert!(matches!(stored.kind, MessageKind::Image { .. }));

    let mut extended = wa::message::ExtendedTextMessage::default();
    extended.text = Some("see https://example.com".into());
    extended.matched_text = Some("https://example.com".into());
    extended.title = Some("Example".into());
    extended.description = Some("An example page".into());
    extended.jpeg_thumbnail = Some(vec![1, 2, 3]);
    let mut link = wa::Message::default();
    link.extended_text_message = MessageField::some(extended);
    rig.receive(dm("LP1"), link);
    let stored = rig.stored(ANA, "LP1").unwrap();
    let preview = stored.link_preview.unwrap();
    assert_eq!(preview.url, "https://example.com");
    assert_eq!(preview.title.as_deref(), Some("Example"));
    assert_eq!(preview.description.as_deref(), Some("An example page"));
    let thumbnail = preview.thumbnail_path.unwrap();
    assert_eq!(std::fs::read(&thumbnail).unwrap(), [1, 2, 3]);
    let _ = std::fs::remove_file(thumbnail);
}

#[test]
fn history_sync_ingests_ephemeral_timers_and_pin_keep_actions() {
    let rig = Rig::new();
    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = key("H1");
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut pin_message = wa::Message::default();
    pin_message.pin_in_chat_message = MessageField::some(pin);
    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key("H1");
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    let mut keep_message = wa::Message::default();
    keep_message.keep_in_chat_message = MessageField::some(keep);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.ephemeral_expiration = Some(86_400);
    conversation.messages = vec![
        entry("H1", 100, wa::Message::text("first")),
        entry("H2", 150, pin_message),
        entry("H3", 160, keep_message),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 86_400);
    assert_eq!(
        rig.chat(ANA).pinned_message_id,
        Some(MessageId::new("H1"))
    );
    assert!(rig.stored(ANA, "H1").unwrap().kept);
}

#[test]
fn outgoing_messages_inherit_chat_disappearing_timer() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.core.set_chat_ephemeral(&chat, 604_800);
    let delivery = outgoing::text(&rig.core, &chat, "hi".into(), None, Vec::new()).unwrap();
    assert_eq!(
        rig.stored(ANA, delivery.id.as_str())
            .unwrap()
            .ephemeral_expiration,
        604_800
    );
}

#[test]
fn outgoing_mentions_reach_the_wire_and_the_local_copy() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let bob = Mention {
        token: "888000".into(),
        user: Some(UserId::new(BOB)),
        wire: Some("888000@lid".into()),
    };
    let delivery =
        outgoing::text(&rig.core, &chat, "@888000 hi".into(), None, vec![bob.clone()]).unwrap();
    let context = delivery.message.context_info().unwrap();
    assert_eq!(context.mentioned_jid, vec!["888000@lid".to_owned()]);
    assert_eq!(
        rig.stored(GROUP, delivery.id.as_str()).unwrap().mentions,
        vec![bob]
    );

    let plain = outgoing::text(&rig.core, &chat, "hi".into(), None, Vec::new()).unwrap();
    assert!(plain.message.context_info().is_none());
}

#[test]
fn poll_votes_decrypt_and_last_vote_wins_and_pending_votes_apply() {
    let rig = Rig::new();
    let secret = [0x44u8; 32];
    rig.receive(from("POLL1", GROUP, ANA), poll_message(&secret));
    let group = ChatId::new(GROUP);
    assert_eq!(
        rig.store
            .get_message_secret(&group, &MessageId::new("POLL1"))
            .unwrap(),
        Some(secret.to_vec())
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    assert!(matches!(
        &stored.kind,
        MessageKind::Poll { question, options, votes, .. }
            if question == "Lunch?"
                && options.len() == 2
                && votes.is_empty()
    ));

    rig.receive(
        from("V1", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &["Yes"]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].voter_id, UserId::new(BOB));
    assert_eq!(votes[0].voter_name.as_deref(), Some("Ana"));
    assert_eq!(votes[0].selected, vec!["Yes".to_owned()]);

    rig.receive(
        from("V2", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &["No"]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].selected, vec!["No".to_owned()]);

    rig.receive(
        from("V3", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &[]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    assert!(matches!(&stored.kind, MessageKind::Poll { votes, .. } if votes.is_empty()));

    rig.receive(
        from("V-PENDING", GROUP, BOB),
        poll_update("POLL2", &secret, ANA, BOB, &["Yes"]),
    );
    assert!(rig.stored(GROUP, "POLL2").is_none());
    assert_eq!(rig.store.data().pending_mutations.len(), 1);
    rig.receive(from("POLL2", GROUP, ANA), poll_message(&secret));
    let stored = rig.stored(GROUP, "POLL2").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].voter_id, UserId::new(BOB));
    assert!(rig.store.data().pending_mutations.is_empty());
}

#[test]
fn event_responses_decrypt_and_last_response_wins_and_pending_applies() {
    use wa::message::event_response_message::EventResponseType;
    let rig = Rig::new();
    let secret = [0x66u8; 32];
    rig.receive(from("EV1", GROUP, ANA), event_message(&secret));
    let group = ChatId::new(GROUP);
    assert_eq!(
        rig.store
            .get_message_secret(&group, &MessageId::new("EV1"))
            .unwrap(),
        Some(secret.to_vec())
    );
    rig.receive(
        from("R1", GROUP, BOB),
        event_response(
            "EV1",
            &secret,
            ANA,
            BOB,
            EventResponseType::Going,
            1_700_000_000_000,
            2,
        ),
    );
    let stored = rig.stored(GROUP, "EV1").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].user_id, UserId::new(BOB));
    assert_eq!(responses[0].status, EventRsvpStatus::Going);
    assert_eq!(responses[0].extra_guests, 2);
    assert_eq!(responses[0].timestamp, 1_700_000_000);

    rig.receive(
        from("R2", GROUP, BOB),
        event_response(
            "EV1",
            &secret,
            ANA,
            BOB,
            EventResponseType::Maybe,
            1_700_000_010_000,
            0,
        ),
    );
    let stored = rig.stored(GROUP, "EV1").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, EventRsvpStatus::Maybe);
    assert_eq!(responses[0].timestamp, 1_700_000_010);

    rig.receive(
        from("R-PENDING", GROUP, BOB),
        event_response(
            "EV2",
            &secret,
            ANA,
            BOB,
            EventResponseType::NotGoing,
            1_700_000_020_000,
            0,
        ),
    );
    assert!(rig.stored(GROUP, "EV2").is_none());
    rig.receive(from("EV2", GROUP, ANA), event_message(&secret));
    let stored = rig.stored(GROUP, "EV2").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, EventRsvpStatus::NotGoing);
    assert!(rig.store.data().pending_mutations.is_empty());
}

#[test]
fn outgoing_contact_card_builds_vcard_and_saves_locally() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::contact_card(
        &rig.core,
        &chat,
        "Ada Lovelace".into(),
        "+1 (555) 123-4567".into(),
    )
    .unwrap();
    let contact_message = delivery
        .message
        .contact_message
        .as_option()
        .expect("contact message");
    assert_eq!(contact_message.display_name.as_deref(), Some("Ada Lovelace"));
    assert!(
        contact_message
            .vcard
            .as_deref()
            .is_some_and(|vcard| vcard.contains("VERSION:3.0")
                && vcard.contains("TEL;TYPE=CELL:+15551234567"))
    );
    let stored = rig.stored(ANA, delivery.id.as_str()).unwrap();
    let MessageKind::ContactCard { contacts } = &stored.kind else {
        panic!("contact card");
    };
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].display_name, "Ada Lovelace");
    assert_eq!(contacts[0].phones, vec!["15551234567"]);
}

fn test_webp_bytes() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        6,
        4,
        image::Rgba([30, 180, 120, 255]),
    ))
    .write_to(&mut cursor, image::ImageFormat::WebP)
    .unwrap();
    cursor.into_inner()
}

fn sticker_test_core() -> (Arc<Core>, AppBridge, crate::media::test_dir::TestDir, PathBuf) {
    let dir = crate::media::test_dir::TestDir::new();
    let cache = dir.path().join("media");
    let store = Arc::new(MemStore::default());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, worker.sink(), cache.clone()));
    (core, app, dir, cache)
}

#[test]
fn sticker_sync_events_update_the_local_catalog() {
    use crate::media::{sticker_filehash, StickerCatalog};
    use whatsapp_rust::types::events::{FavoriteStickerUpdate, RemoveRecentStickerUpdate};
    let (core, app, _dir, cache) = sticker_test_core();
    let bytes = test_webp_bytes();
    let filehash = sticker_filehash(&bytes);
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let path = core.media_dir.join("known.webp");
    std::fs::write(&path, &bytes).unwrap();
    let timestamp = whatsapp_rust::time::from_secs_or_now(1_700_000_000);
    let mut action = wa::sync_action_value::StickerAction::default();
    action.is_favorite = Some(true);
    action.width = Some(6);
    action.height = Some(4);
    let favorite_event = Event::FavoriteStickerUpdate(
        FavoriteStickerUpdate::builder()
            .filehash(filehash.clone())
            .timestamp(timestamp)
            .action(Box::new(action.clone()))
            .from_full_sync(false)
            .build(),
    );
    ingest::handle(&core, &favorite_event);
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite);
    assert_eq!(entries[0].filehash, filehash);
    assert_eq!(entries[0].path, path);
    assert_eq!((entries[0].width, entries[0].height), (Some(6), Some(4)));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::StickersLoaded(entries) if entries.len() == 1
    )));
    let saved = StickerCatalog::load(&cache);
    assert_eq!(saved.favorites().len(), 1);
    assert_eq!(StickerCatalog::file_path(&cache), cache.join("stickers.json"));

    core.update_sticker_catalog(|catalog| {
        catalog.record_sent(
            filehash.clone(),
            path.clone(),
            1_700_000_100,
            Some(6),
            Some(4),
        )
    });
    let mut remove_recent = wa::sync_action_value::RemoveRecentStickerAction::default();
    remove_recent.last_sticker_sent_ts = Some(1_700_000_000_000);
    ingest::handle(
        &core,
        &Event::RemoveRecentStickerUpdate(
            RemoveRecentStickerUpdate::builder()
                .filehash(filehash.clone())
                .timestamp(timestamp)
                .action(Box::new(remove_recent))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(core.sticker_entries()[0].recent);
    let remove_recent = wa::sync_action_value::RemoveRecentStickerAction::default();
    ingest::handle(
        &core,
        &Event::RemoveRecentStickerUpdate(
            RemoveRecentStickerUpdate::builder()
                .filehash(filehash.clone())
                .timestamp(timestamp)
                .action(Box::new(remove_recent))
                .from_full_sync(false)
                .build(),
        ),
    );
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite && !entries[0].recent);

    action.is_favorite = Some(false);
    ingest::handle(
        &core,
        &Event::FavoriteStickerUpdate(
            FavoriteStickerUpdate::builder()
                .filehash(filehash)
                .timestamp(timestamp)
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(core.sticker_entries().is_empty());
}

#[tokio::test]
async fn set_favorite_sticker_and_sent_sticker_update_catalog() {
    use crate::media::{sticker_filehash, StickerCatalog};
    let (core, app, dir, cache) = sticker_test_core();
    let chat = ChatId::new(ANA);
    core.store
        .upsert_chat(&core.blank_chat(&chat))
        .unwrap();
    let bytes = test_webp_bytes();
    let filehash = sticker_filehash(&bytes);
    let source = dir.path().join("sticker.webp");
    std::fs::write(&source, &bytes).unwrap();
    let local = core.media_dir.join("local.webp");
    std::fs::create_dir_all(&core.media_dir).unwrap();
    std::fs::write(&local, &bytes).unwrap();
    let message = MessageItem {
        id: MessageId::new("S1"),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        kind: MessageKind::Sticker {
            media: MediaMeta {
                mime_type: "image/webp".into(),
                size_bytes: Some(bytes.len() as u64),
                width: Some(6),
                height: Some(4),
                local_path: Some(local.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            sound: None,
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    };
    core.store.upsert_message(&message).unwrap();
    actions::set_sticker_favorite(core.clone(), None, chat.clone(), message.id.clone(), true)
        .await;
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite);
    assert_eq!(entries[0].path, local);
    assert_eq!(entries[0].filehash, filehash);

    let delivery = outgoing::attachment(
        core.clone(),
        None,
        outgoing::Attachment {
            chat,
            path: source.clone(),
            kind: crate::bridge::OutgoingMediaKind::Sticker,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: false,
            gif_playback: false,
        },
    )
    .await;
    assert!(delivery.is_none());
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite && entries[0].recent);
    assert!(entries[0].path.is_file());
    assert_ne!(entries[0].path, source);

    let bad = dir.path().join("bad.webp");
    std::fs::write(&bad, b"not a webp").unwrap();
    actions::import_sticker(&core, &bad);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("WebP stickers")
    )));

    let imported = StickerCatalog::import_webp(&cache, &source, 1_700_000_100).unwrap();
    assert!(imported.path.starts_with(cache.join("stickers")));
    assert!(imported.favorite && imported.recent);
}

#[test]
fn outgoing_receipts_record_per_recipient_timestamps_for_dm_and_group() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    let dm = ChatId::new(ANA);
    let direct = outgoing::text(&rig.core, &dm, "hello".into(), None, Vec::new()).unwrap();
    let lid = "999000111@lid";
    for (kind, ts) in [
        (ReceiptType::Delivered, 1_000),
        (ReceiptType::Read, 1_100),
        (ReceiptType::Played, 1_200),
        (ReceiptType::Delivered, 900),
    ] {
        ingest::handle(
            &rig.core,
            &receipt_event(ANA, lid, Some(ANA), false, kind, &[direct.id.as_str()], ts),
        );
    }
    let direct_receipts = rig
        .store
        .list_message_receipts(&dm, &direct.id)
        .unwrap();
    assert_eq!(direct_receipts.len(), 1);
    assert_eq!(direct_receipts[0].user_id, UserId::new(ANA));
    assert_eq!(direct_receipts[0].delivered_at, Some(900));
    assert_eq!(direct_receipts[0].read_at, Some(1_100));
    assert_eq!(direct_receipts[0].played_at, Some(1_200));
    assert_eq!(
        rig.stored(ANA, direct.id.as_str()).unwrap().receipt,
        ReceiptState::Read
    );

    let group = ChatId::new(GROUP);
    let grouped = outgoing::text(&rig.core, &group, "hi team".into(), None, Vec::new()).unwrap();
    let bob_lid = "203040904720543:2@lid";
    for (kind, ts) in [
        (ReceiptType::Delivered, 2_000),
        (ReceiptType::Read, 2_100),
        (ReceiptType::Played, 2_200),
    ] {
        ingest::handle(
            &rig.core,
            &receipt_event(
                GROUP,
                bob_lid,
                Some(BOB),
                false,
                kind,
                &[grouped.id.as_str()],
                ts,
            ),
        );
    }
    ingest::handle(
        &rig.core,
        &receipt_event(
            GROUP,
            "15550003333:5@s.whatsapp.net",
            None,
            false,
            ReceiptType::Delivered,
            &[grouped.id.as_str()],
            2_300,
        ),
    );
    let group_receipts = rig
        .store
        .list_message_receipts(&group, &grouped.id)
        .unwrap();
    assert_eq!(group_receipts.len(), 2);
    let bob = group_receipts
        .iter()
        .find(|entry| entry.user_id == UserId::new(BOB))
        .unwrap();
    assert_eq!(bob.delivered_at, Some(2_000));
    assert_eq!(bob.read_at, Some(2_100));
    assert_eq!(bob.played_at, Some(2_200));
    let carol = group_receipts
        .iter()
        .find(|entry| entry.user_id == UserId::new("15550003333@s.whatsapp.net"))
        .unwrap();
    assert_eq!(carol.delivered_at, Some(2_300));
    assert_eq!(carol.read_at, None);
    assert_eq!(carol.played_at, None);
}

#[test]
fn load_message_info_resolves_group_participant_and_contact_names() {
    let rig = Rig::new();
    let group = ChatId::new(GROUP);
    rig.store
        .upsert_group(&GroupInfo {
            id: group.clone(),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![GroupParticipant {
                id: UserId::new(BOB),
                name: Some("Bob Group".into()),
                is_admin: false,
                is_super_admin: false,
                wire: None,
            }],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        })
        .unwrap();
    let grouped = outgoing::text(&rig.core, &group, "hi team".into(), None, Vec::new()).unwrap();
    let dm = ChatId::new(ANA);
    let direct = outgoing::text(&rig.core, &dm, "hello".into(), None, Vec::new()).unwrap();
    rig.store
        .record_message_receipt(
            &group,
            &grouped.id,
            &UserId::new(BOB),
            ReceiptState::Read,
            true,
            2_100,
        )
        .unwrap();
    rig.store
        .record_message_receipt(
            &dm,
            &direct.id,
            &UserId::new(ANA),
            ReceiptState::Delivered,
            false,
            1_000,
        )
        .unwrap();
    rig.core.update_contact(ANA, Some("Ada Contact"), None);
    let _ = rig.events();

    actions::load_message_info(&rig.core, group.clone(), grouped.id.clone());
    let events = rig.events();
    let loaded = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } if chat == &group && message_id == &grouped.id => Some(receipts.clone()),
            _ => None,
        })
        .expect("group message info event");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_name.as_deref(), Some("Bob Group"));
    assert_eq!(loaded[0].read_at, Some(2_100));
    assert_eq!(loaded[0].played_at, Some(2_100));

    actions::load_message_info(&rig.core, dm.clone(), direct.id.clone());
    let events = rig.events();
    let loaded = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } if chat == &dm && message_id == &direct.id => Some(receipts.clone()),
            _ => None,
        })
        .expect("direct message info event");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_name.as_deref(), Some("Ada Contact"));
    assert_eq!(loaded[0].delivered_at, Some(1_000));
}

#[test]
fn group_settings_and_participant_notifications_update_cached_metadata() {
    use whatsapp_rust::types::events::GroupUpdate;
    use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let admin = GroupParticipant {
        id: UserId::new(ANA),
        name: Some("Ana".into()),
        is_admin: true,
        is_super_admin: false,
        wire: Some(ANA.into()),
    };
    let bob = GroupParticipant {
        id: UserId::new(BOB),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
    };
    rig.store
        .upsert_chat(&rig.core.blank_chat(&chat))
        .unwrap();
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "G".into(),
            description: None,
            owner: Some(UserId::new(ANA)),
            created_at: None,
            participants: vec![admin, bob],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        })
        .unwrap();
    let update = |action: GroupNotificationAction| {
        Event::GroupUpdate(
            GroupUpdate::builder()
                .group_jid(jid::parse(GROUP).unwrap())
                .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
                .is_lid_addressing_mode(false)
                .action(Box::new(action))
                .build(),
        )
    };
    let group = || rig.store.get_group(&chat).unwrap().unwrap();
    let last_loaded = |rig: &Rig| {
        rig.events().into_iter().rev().find_map(|event| match event {
            BackendEvent::GroupInfoLoaded(group) => Some(group),
            _ => None,
        })
    };

    ingest::handle(&rig.core, &update(GroupNotificationAction::locked().build()));
    assert!(group().locked);
    let loaded = last_loaded(&rig).expect("locked update emitted");
    assert!(loaded.locked);

    ingest::handle(&rig.core, &update(GroupNotificationAction::Unlocked));
    assert!(!group().locked);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::membership_approval_mode()
                .enabled(true)
                .build(),
        ),
    );
    assert!(group().membership_approval);
    assert!(last_loaded(&rig).unwrap().membership_approval);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::member_add_mode()
                .mode("all_member_add".into())
                .build(),
        ),
    );
    assert!(group().member_add_mode_all);
    assert!(last_loaded(&rig).unwrap().member_add_mode_all);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::member_add_mode()
                .mode("admin_add".into())
                .build(),
        ),
    );
    assert!(!group().member_add_mode_all);

    let lid = jid::parse("999000111@lid").unwrap();
    let lid_pn = jid::parse("15550004444@s.whatsapp.net").unwrap();
    let added = GroupParticipantInfo::builder()
        .jid(lid)
        .phone_number(lid_pn.clone())
        .build();
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::add()
                .participants(vec![added.clone()])
                .build(),
        ),
    );
    let added_user = UserId::new(lid_pn.to_non_ad_string());
    let stored = group();
    assert!(
        stored
            .participants
            .iter()
            .any(|p| p.id == added_user && !p.is_admin)
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::promote()
                .participants(vec![added])
                .build(),
        ),
    );
    assert!(
        group()
            .participants
            .iter()
            .any(|p| p.id == added_user && p.is_admin)
    );

    let bob_info = GroupParticipantInfo::builder()
        .jid(jid::parse(BOB).unwrap())
        .build();
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::demote()
                .participants(vec![bob_info.clone()])
                .build(),
        ),
    );
    assert!(
        group()
            .participants
            .iter()
            .any(|p| p.id == UserId::new(BOB) && !p.is_admin)
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::remove()
                .participants(vec![bob_info])
                .build(),
        ),
    );
    assert!(
        !group()
            .participants
            .iter()
            .any(|p| p.id == UserId::new(BOB))
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::subject()
                .subject("Renamed".into())
                .build(),
        ),
    );
    assert_eq!(group().subject, "Renamed");
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::description()
                .id("d1".into())
                .description("Notes".into())
                .build(),
        ),
    );
    assert_eq!(group().description.as_deref(), Some("Notes"));
}

#[test]
fn favorites_labels_and_lock_events_ingest_into_the_store_and_refresh_ui() {
    use whatsapp_rust::types::events::{
        FavoritesUpdate, LabelAssociationUpdate, LabelEditUpdate, LockChatUpdate,
    };
    let rig = Rig::new();
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    let group = ChatId::new(GROUP);
    for chat in [&ana, &bob, &group] {
        rig.store.upsert_chat(&rig.core.blank_chat(chat)).unwrap();
    }
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_000);

    let mut favorites = wa::sync_action_value::FavoritesAction::default();
    for raw in [ANA, GROUP, "not a jid"] {
        let mut entry = wa::sync_action_value::favorites_action::Favorite::default();
        entry.id = Some(raw.to_owned());
        favorites.favorites.push(entry);
    }
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::FavoritesUpdate(
            FavoritesUpdate::builder()
                .timestamp(ts)
                .action(Box::new(favorites))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).favorite);
    assert!(rig.chat(GROUP).favorite);
    assert!(!rig.chat(BOB).favorite);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.favorite
    )));

    ingest::handle(
        &rig.core,
        &Event::FavoritesUpdate(
            FavoritesUpdate::builder()
                .timestamp(ts)
                .action(Box::new(wa::sync_action_value::FavoritesAction::default()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(!rig.chat(ANA).favorite);
    assert!(!rig.chat(GROUP).favorite);

    let mut action = wa::sync_action_value::LabelEditAction::default();
    action.name = Some("Work".into());
    action.color = Some(3);
    action.order_index = Some(1);
    action.deleted = Some(false);
    action.r#type = Some(wa::sync_action_value::label_edit_action::ListType::CUSTOM);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("work".into())
                .timestamp(ts)
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        ),
    );
    let labels = rig.store.list_labels().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].id, "work");
    assert_eq!(labels[0].name, "Work");
    assert_eq!(labels[0].color, 3);
    assert_eq!(labels[0].order_index, 1);
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::LabelsLoaded(labels)] if labels.len() == 1
    ));

    let mut legacy = wa::sync_action_value::LabelEditAction::default();
    legacy.name = Some("Legacy".into());
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("legacy".into())
                .timestamp(ts)
                .action(Box::new(legacy))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.store.list_labels().unwrap().len(), 2);

    let mut predefined = wa::sync_action_value::LabelEditAction::default();
    predefined.name = Some("Unread".into());
    predefined.predefined_id = Some(1);
    predefined.r#type = Some(wa::sync_action_value::label_edit_action::ListType::UNREAD);
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("1".into())
                .timestamp(ts)
                .action(Box::new(predefined))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.store.list_labels().unwrap().len(), 2);

    let mut association = wa::sync_action_value::LabelAssociationAction::default();
    association.labeled = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(association.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.chat(ANA).label_ids, vec!["work".to_owned()]);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.label_ids == ["work"]
    )));

    rig.core.learn(
        jid::parse(BOB).as_ref().unwrap(),
        jid::parse("888888@lid").as_ref().unwrap(),
    );
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse("888888@lid").unwrap())
                .timestamp(ts)
                .action(Box::new(association.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.chat(BOB).label_ids, vec!["work".to_owned()]);

    association.labeled = Some(false);
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(association))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).label_ids.is_empty());

    let mut lock = wa::sync_action_value::LockChatAction::default();
    lock.locked = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LockChatUpdate(
            LockChatUpdate::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(lock.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).locked);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.locked
    )));
    lock.locked = Some(false);
    ingest::handle(
        &rig.core,
        &Event::LockChatUpdate(
            LockChatUpdate::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(lock))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(!rig.chat(ANA).locked);

    let mut deleted = wa::sync_action_value::LabelEditAction::default();
    deleted.deleted = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("work".into())
                .timestamp(ts)
                .action(Box::new(deleted))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.store.list_labels().unwrap().iter().all(|l| l.id != "work"));
    assert!(rig.chat(BOB).label_ids.is_empty());
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == bob && chat.label_ids.is_empty()
    )));
}

#[test]
fn newsletter_live_updates_merge_into_cached_channel_posts() {
    use whatsapp_rust::types::events::{
        NewsletterLiveUpdate, NewsletterLiveUpdateMessage, NewsletterLiveUpdatePollVote,
        NewsletterLiveUpdateReaction,
    };

    let rig = Rig::new();
    let channel = "120363000000000001@newsletter";
    let channel_id = ChatId::new(channel);
    rig.core.set_channel_posts(
        &channel_id,
        vec![ChannelPost {
            server_id: 77,
            message_id: "POST1".to_owned(),
            timestamp: 1_700_000_000,
            views_count: 10,
            kind: ChannelPostKind::Poll {
                question: "Lunch?".to_owned(),
                options: vec![
                    ChannelPollOption {
                        name: "Yes".to_owned(),
                        vote_count: 4,
                    },
                    ChannelPollOption {
                        name: "No".to_owned(),
                        vote_count: 1,
                    },
                ],
                my_votes: vec!["Yes".to_owned()],
            },
            reactions: Vec::new(),
            my_reaction: Some("❤️".to_owned()),
            edited: false,
        }],
    );
    let update = NewsletterLiveUpdate::builder()
        .newsletter_jid(jid::parse(channel).unwrap())
        .messages(vec![
            NewsletterLiveUpdateMessage::builder()
                .server_id(77)
                .reactions(vec![
                    NewsletterLiveUpdateReaction::builder()
                        .code("👍".to_owned())
                        .count(3)
                        .build(),
                ])
                .votes(vec![
                    NewsletterLiveUpdatePollVote::builder()
                        .option_hash(whatsapp_rust::wacore::poll::compute_option_hash("Yes"))
                        .count(9)
                        .build(),
                    NewsletterLiveUpdatePollVote::builder()
                        .option_hash(whatsapp_rust::wacore::poll::compute_option_hash("No"))
                        .count(2)
                        .build(),
                ])
                .build(),
        ])
        .build();
    ingest::handle(&rig.core, &Event::NewsletterLiveUpdate(update));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChannelLiveUpdated { channel: updated_channel, posts }
            if updated_channel == &channel_id
                && posts.len() == 1
                && posts[0].reactions
                    == [ChannelReactionCount {
                        emoji: "👍".to_owned(),
                        count: 3,
                    }]
                && posts[0].my_reaction.as_deref() == Some("❤️")
                && matches!(
                    &posts[0].kind,
                    ChannelPostKind::Poll { options, .. }
                        if options[0].vote_count == 9 && options[1].vote_count == 2
                )
    )));
    let cached = rig.core.channel_posts(&channel_id);
    assert_eq!(cached[0].reactions[0].count, 3);
    assert!(matches!(
        &cached[0].kind,
        ChannelPostKind::Poll { options, .. }
            if options[0].vote_count == 9 && options[1].vote_count == 2
    ));
}

#[test]
fn newsletter_messages_never_enter_regular_chats() {
    let rig = Rig::new();
    rig.events();
    rig.receive(
        Incoming {
            id: "N1",
            chat: "120363000000000001@newsletter",
            sender: "120363000000000001@newsletter",
            sender_alt: None,
            from_me: false,
        },
        wa::Message::text("Channel update"),
    );
    assert!(rig.store.data().chats.is_empty());
    assert!(rig.events().is_empty());
}

#[allow(clippy::too_many_arguments)]
fn call_proto_record(
    call_id: &str,
    creator: &str,
    result: wa::call_log_record::CallResult,
    start_time: i64,
    duration: Option<i64>,
    is_video: bool,
    group: Option<&str>,
    participants: &[&str],
) -> wa::CallLogRecord {
    let mut record = wa::CallLogRecord::default();
    record.call_id = Some(call_id.to_owned());
    record.call_creator_jid = Some(creator.to_owned());
    record.call_result = Some(result);
    record.start_time = Some(start_time);
    record.duration = duration;
    record.is_video = Some(is_video);
    record.group_jid = group.map(str::to_owned);
    record.participants = participants
        .iter()
        .map(|raw| {
            let mut info = wa::call_log_record::ParticipantInfo::default();
            info.user_jid = Some((*raw).to_owned());
            info
        })
        .collect();
    record
}

fn call_sync_event(
    call_id: &str,
    creator: &str,
    from_me: bool,
    record: wa::CallLogRecord,
) -> Event {
    use whatsapp_rust::types::events::CallLogSync;
    Event::CallLogSync(
        CallLogSync::builder()
            .call_creator_jid(jid::parse(creator).unwrap())
            .call_id(call_id.to_owned())
            .from_me(from_me)
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_100).unwrap())
            .record(Box::new(record))
            .from_full_sync(false)
            .build(),
    )
}

fn call_history_event(
    creator: Option<&str>,
    from_me: Option<bool>,
    record: wa::CallLogRecord,
) -> Event {
    use whatsapp_rust::types::events::CallLogHistory;
    let timestamp = record
        .start_time
        .and_then(whatsapp_rust::Timestamp::from_secs);
    Event::CallLogHistory(
        CallLogHistory::builder()
            .maybe_call_creator_jid(creator.map(|raw| jid::parse(raw).unwrap()))
            .maybe_from_me(from_me)
            .maybe_timestamp(timestamp)
            .record(Box::new(record))
            .maybe_sync_type(None)
            .maybe_chunk_order(None)
            .build(),
    )
}

fn incoming_call_event(
    call_id: &str,
    from: &str,
    notify: Option<&str>,
    is_video: bool,
    group_jid: Option<&str>,
    timestamp: i64,
) -> Event {
    use whatsapp_rust::types::call::{CallAction, IncomingCall};
    let from_jid = jid::parse(from).unwrap();
    let action = CallAction::Offer {
        call_id: call_id.to_owned(),
        call_creator: from_jid.clone(),
        caller_pn: None,
        caller_country_code: None,
        device_class: None,
        joinable: false,
        is_video,
        audio: Vec::new(),
        group_jid: group_jid.map(|raw| jid::parse(raw).unwrap()),
    };
    let incoming = IncomingCall::builder()
        .from(from_jid)
        .stanza_id(format!("stanza-{call_id}"))
        .maybe_notify(notify.map(str::to_owned))
        .maybe_timestamp(whatsapp_rust::Timestamp::from_secs(timestamp))
        .offline(false)
        .action(action)
        .build();
    Event::IncomingCall(Box::new(incoming))
}

#[test]
fn call_log_sync_uses_from_me_for_direction_and_resolves_peer() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), Some("Ana"));
    rig.events();
    let own = "15559999999@s.whatsapp.net";
    let mut outgoing = call_proto_record(
        "call-out",
        own,
        wa::call_log_record::CallResult::CONNECTED,
        1_700_000_000,
        Some(91),
        true,
        None,
        &[own, ANA],
    );
    outgoing.is_incoming = Some(true);
    ingest::handle(
        &rig.core,
        &call_sync_event("call-out", own, true, outgoing),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 1);
    let record = &stored[0];
    assert_eq!(record.call_id, "call-out");
    assert_eq!(record.direction, CallDirection::Outgoing);
    assert_eq!(record.peer_id, UserId::new(ANA));
    assert_eq!(record.peer_name, "Ana Lovelace");
    assert_eq!(record.chat_id, Some(ChatId::new(ANA)));
    assert!(!record.is_group);
    assert!(record.is_video);
    assert_eq!(record.outcome, CallOutcome::Connected);
    assert_eq!(record.started_at, 1_700_000_000);
    assert_eq!(record.duration_secs, Some(91));
    assert_eq!(
        record.participants,
        vec![UserId::new(own), UserId::new(ANA)]
    );
    let events = rig.events();
    assert!(matches!(
        events.as_slice(),
        [BackendEvent::CallLogsLoaded(list)] if list.len() == 1
    ));

    let mut incoming = call_proto_record(
        "call-in",
        ANA,
        wa::call_log_record::CallResult::MISSED,
        1_700_000_200,
        None,
        false,
        None,
        &[ANA, own],
    );
    incoming.is_incoming = Some(false);
    ingest::handle(
        &rig.core,
        &call_sync_event("call-in", ANA, false, incoming),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 2);
    let record = stored
        .iter()
        .find(|record| record.call_id == "call-in")
        .unwrap();
    assert_eq!(record.direction, CallDirection::Incoming);
    assert_eq!(record.peer_id, UserId::new(ANA));
    assert_eq!(record.peer_name, "Ana Lovelace");
    assert_eq!(record.outcome, CallOutcome::Missed);
    assert_eq!(record.duration_secs, None);
}

#[test]
fn call_log_history_maps_direct_and_group_records() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.core
        .add_joined_groups(vec![(ChatId::new(GROUP), Some("Design Team".into()))]);
    rig.events();
    let group_record = call_proto_record(
        "hist-group",
        ANA,
        wa::call_log_record::CallResult::CONNECTED,
        1_700_000_000,
        Some(120),
        true,
        Some(GROUP),
        &[ANA, BOB],
    );
    ingest::handle(
        &rig.core,
        &call_history_event(Some(ANA), Some(false), group_record),
    );
    let direct_record = call_proto_record(
        "hist-direct",
        ANA,
        wa::call_log_record::CallResult::MISSED,
        1_700_000_500,
        None,
        false,
        None,
        &[ANA],
    );
    ingest::handle(
        &rig.core,
        &call_history_event(Some(ANA), Some(false), direct_record),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 2);
    let group = stored
        .iter()
        .find(|record| record.call_id == "hist-group")
        .unwrap();
    assert!(group.is_group);
    assert!(group.is_video);
    assert_eq!(group.chat_id, Some(ChatId::new(GROUP)));
    assert_eq!(group.peer_id, UserId::new(ANA));
    assert_eq!(group.peer_name, "Design Team");
    assert_eq!(group.direction, CallDirection::Incoming);
    assert_eq!(group.duration_secs, Some(120));
    assert_eq!(
        group.participants,
        vec![UserId::new(ANA), UserId::new(BOB)]
    );
    let direct = stored
        .iter()
        .find(|record| record.call_id == "hist-direct")
        .unwrap();
    assert!(!direct.is_group);
    assert_eq!(direct.peer_id, UserId::new(ANA));
    assert_eq!(direct.peer_name, "Ana Lovelace");
    assert_eq!(direct.chat_id, Some(ChatId::new(ANA)));
    assert_eq!(direct.outcome, CallOutcome::Missed);
    let events = rig.events();
    assert!(matches!(
        events.last(),
        Some(BackendEvent::CallLogsLoaded(list)) if list.len() == 2
    ));
}

#[test]
fn incoming_call_alert_missed_and_ended_elsewhere_update_log_and_core() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("ring-1", ANA, Some("Ana"), true, None, 1_700_001_000),
    );
    assert!(rig.core.get_incoming_call("ring-1").is_some());
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert.clone()),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.call_id, "ring-1");
    assert_eq!(alert.caller, UserId::new(ANA));
    assert_eq!(alert.caller_name, "Ana Lovelace");
    assert!(alert.is_video);
    assert!(!alert.is_group);
    assert_eq!(alert.received_at, 1_700_001_000);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload) if payload.body == "Incoming video call"
    )));
    let initial = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(initial.outcome, CallOutcome::Ongoing);
    assert_eq!(initial.direction, CallDirection::Incoming);
    assert!(initial.is_video);

    let missed = whatsapp_rust::types::call::MissedCall::new(
        jid::parse(ANA).unwrap(),
        "ring-1".into(),
        whatsapp_rust::Timestamp::from_secs(1_700_001_020).unwrap(),
        whatsapp_rust::types::call::MissedReason::Remote,
    );
    ingest::handle(&rig.core, &Event::MissedCall(missed));
    assert!(rig.core.get_incoming_call("ring-1").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "ring-1")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Missed);
    assert_eq!(record.started_at, 1_700_001_000);
    assert_eq!(record.duration_secs, None);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "ring-1" && reason == "missed"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload) if payload.body == "Missed video call"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list)
            if list
                .iter()
                .any(|record| record.call_id == "ring-1" && record.outcome == CallOutcome::Missed)
    )));

    let mut settings = rig.core.settings();
    settings.notifications_enabled = false;
    rig.core.set_settings(settings);
    ingest::handle(
        &rig.core,
        &incoming_call_event("ring-2", ANA, None, false, None, 1_700_002_000),
    );
    assert!(rig.core.get_incoming_call("ring-2").is_some());
    let events = rig.events();
    assert!(!events
        .iter()
        .any(|event| matches!(event, BackendEvent::Notify(_))));
    let ended = whatsapp_rust::types::call::CallEndedElsewhere::new(
        jid::parse(ANA).unwrap(),
        "ring-2".into(),
        whatsapp_rust::Timestamp::from_secs(1_700_002_010).unwrap(),
        whatsapp_rust::types::call::ElsewhereOutcome::Accepted,
    );
    ingest::handle(&rig.core, &Event::CallEndedElsewhere(ended));
    assert!(rig.core.get_incoming_call("ring-2").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "ring-2")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Connected);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "ring-2" && reason == "accepted_elsewhere"
    )));
}

#[tokio::test]
async fn call_actions_decline_silence_delete_clear_and_resolve_names() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("decline-1", ANA, None, false, None, 1_700_003_000),
    );
    assert!(rig.core.get_incoming_call("decline-1").is_some());
    rig.events();
    actions::decline_incoming_call(rig.core.clone(), None, "decline-1".into()).await;
    assert!(rig.core.get_incoming_call("decline-1").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "decline-1")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Declined);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "decline-1" && reason == "declined"
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, BackendEvent::CallLogsLoaded(_))));

    ingest::handle(
        &rig.core,
        &incoming_call_event("silence-1", ANA, None, false, None, 1_700_003_100),
    );
    assert!(rig.core.get_incoming_call("silence-1").is_some());
    rig.events();
    actions::silence_incoming_call(&rig.core, "silence-1".into());
    assert!(rig.core.get_incoming_call("silence-1").is_none());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "silence-1" && reason == "silenced"
    )));
    assert!(!events
        .iter()
        .any(|event| matches!(event, BackendEvent::CallLogsLoaded(_))));
    let ongoing = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "silence-1")
        .unwrap();
    assert_eq!(ongoing.outcome, CallOutcome::Ongoing);

    let mut renamed = ongoing;
    renamed.peer_name = "Old".into();
    rig.store.upsert_call_log(&renamed).unwrap();
    actions::load_call_logs(&rig.core);
    let events = rig.events();
    let loaded = events
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::CallLogsLoaded(records) => Some(records),
            _ => None,
        })
        .expect("loaded call logs");
    assert!(loaded
        .iter()
        .any(|record| record.call_id == "silence-1" && record.peer_name == "Ana Lovelace"));

    actions::delete_call_log(&rig.core, "silence-1".into());
    assert!(rig
        .store
        .list_call_logs(10)
        .unwrap()
        .iter()
        .all(|record| record.call_id != "silence-1"));
    rig.events();
    actions::clear_call_logs(&rig.core);
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list) if list.is_empty()
    )));
}

#[test]
fn voip_manager_emits_offline_toasts_and_ignores_controls_without_active_call() {
    let rig = Rig::new();
    rig.events();
    let manager = super::voip::VoipManager::new();
    manager.start_voice_call(&rig.core, None, ChatId::new(ANA));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));
    assert!(!events
        .iter()
        .any(|event| matches!(event, BackendEvent::ActiveCallUpdated(_))));

    manager.create_call_link(&rig.core, None, false);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(
        &rig.core,
        None,
        "https://call.whatsapp.com/voice/Token123".into(),
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(&rig.core, None, "not a valid link".into());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Enter a valid WhatsApp call link"
    )));

    manager.set_call_muted(&rig.core, true);
    manager.set_call_speaker_muted(&rig.core, true);
    manager.hang_up(&rig.core);
    assert!(rig.events().is_empty());
}
