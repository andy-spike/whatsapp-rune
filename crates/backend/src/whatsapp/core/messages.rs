use super::*;

pub struct UploadingGuard<'a> {
    core: &'a Core,
    id: String,
}

impl Drop for UploadingGuard<'_> {
    fn drop(&mut self) {
        lock(&self.core.uploading).remove(&self.id);
    }
}

fn view_once_needs_scrub(message: &MessageItem, has_raw: bool) -> bool {
    if !message.outgoing || !message.view_once {
        return false;
    }
    if !message.view_once_opened || has_raw {
        return true;
    }
    let has_media_artifact = message.kind.media().is_some_and(|media| {
        media.local_path.is_some()
            || media.thumbnail_path.is_some()
            || media.status != crate::domain::MediaStatus::DeletedPermanently
    });
    let has_caption = match &message.kind {
        crate::domain::MessageKind::Image { caption, .. }
        | crate::domain::MessageKind::Video { caption, .. }
        | crate::domain::MessageKind::Document { caption, .. }
        | crate::domain::MessageKind::GroupInvite { caption, .. } => caption.is_some(),
        _ => false,
    };
    has_media_artifact || has_caption || message.link_preview.is_some()
}

impl Core {
    pub fn begin_uploading(&self, id: &MessageId) -> UploadingGuard<'_> {
        lock(&self.uploading).insert(id.0.clone());
        UploadingGuard {
            core: self,
            id: id.0.clone(),
        }
    }

    pub fn is_uploading(&self, id: &str) -> bool {
        lock(&self.uploading).contains(id)
    }

    pub fn resolve_merged(&self, chat: &ChatId) -> ChatId {
        let map = lock(&self.merged_to);
        let mut cur = chat.clone();
        for _ in 0..8 {
            if let Some(next) = map.get(&cur) {
                if next == &cur {
                    break;
                }
                cur = next.clone();
            } else {
                break;
            }
        }
        cur
    }

    pub fn record_read_inclusive(&self, chat: &ChatId, ts: i64) {
        if ts <= 0 {
            return;
        }
        let mut eph = lock(&self.ephemeral);
        let entry = eph.read_watermarks.entry(chat.clone()).or_default();
        entry.inclusive_ts = entry.inclusive_ts.max(ts);
    }

    pub fn record_read_strict_before(&self, chat: &ChatId, ts: i64) {
        if ts <= 0 {
            return;
        }
        let mut eph = lock(&self.ephemeral);
        let entry = eph.read_watermarks.entry(chat.clone()).or_default();
        entry.strict_before_ts = entry.strict_before_ts.max(ts);
    }

    pub fn is_read_at(&self, chat: &ChatId, ts: i64) -> bool {
        if ts <= 0 {
            return false;
        }
        lock(&self.ephemeral)
            .read_watermarks
            .get(chat)
            .is_some_and(|watermark| watermark.is_read(ts))
    }

    pub fn record_ack(&self, stanza_id: &str) -> Option<PendingAction> {
        let mut eph = lock(&self.ephemeral);
        if let Some(action) = eph.pending_actions.remove(stanza_id) {
            eph.pending_action_order.retain(|id| id != stanza_id);
            return Some(action);
        }
        if !eph.acked_ids.contains(stanza_id) {
            while eph.acked_ids.len() >= MAX_PENDING_EPHEMERAL_IDS {
                let Some(oldest) = eph.acked_id_order.pop_front() else {
                    break;
                };
                eph.acked_ids.remove(&oldest);
            }
            eph.acked_id_order.push_back(stanza_id.to_owned());
            eph.acked_ids.insert(stanza_id.to_owned());
        }
        None
    }

    pub fn record_nack(&self, stanza_id: &str, code: &str) -> Option<PendingAction> {
        let mut eph = lock(&self.ephemeral);
        if let Some(action) = eph.pending_actions.remove(stanza_id) {
            eph.pending_action_order.retain(|id| id != stanza_id);
            return Some(action);
        }
        if !eph.nacked_ids.contains_key(stanza_id) {
            while eph.nacked_ids.len() >= MAX_PENDING_EPHEMERAL_IDS {
                let Some(oldest) = eph.nacked_id_order.pop_front() else {
                    break;
                };
                eph.nacked_ids.remove(&oldest);
            }
            eph.nacked_id_order.push_back(stanza_id.to_owned());
        }
        eph.nacked_ids.insert(stanza_id.to_owned(), code.to_owned());
        None
    }

    pub fn take_ack_or_nack_or_register(
        &self,
        stanza_id: String,
        action: PendingAction,
    ) -> ActionAckState {
        let mut eph = lock(&self.ephemeral);
        if let Some(code) = eph.nacked_ids.remove(&stanza_id) {
            eph.nacked_id_order.retain(|id| id != &stanza_id);
            return ActionAckState::Nacked(code);
        }
        if eph.acked_ids.remove(&stanza_id) {
            eph.acked_id_order.retain(|id| id != &stanza_id);
            return ActionAckState::Acked;
        }
        if !eph.pending_actions.contains_key(&stanza_id) {
            while eph.pending_actions.len() >= MAX_PENDING_EPHEMERAL_IDS {
                let Some(oldest) = eph.pending_action_order.pop_front() else {
                    break;
                };
                eph.pending_actions.remove(&oldest);
            }
            eph.pending_action_order.push_back(stanza_id.clone());
        }
        eph.pending_actions.insert(stanza_id, action);
        ActionAckState::Pending
    }

    #[cfg(test)]
    pub fn take_nack_or_register(
        &self,
        stanza_id: String,
        action: PendingAction,
    ) -> Option<String> {
        match self.take_ack_or_nack_or_register(stanza_id, action) {
            ActionAckState::Nacked(code) => Some(code),
            ActionAckState::Pending | ActionAckState::Acked => None,
        }
    }

    #[cfg(test)]
    pub fn take_pending_action(&self, stanza_id: &str) -> Option<PendingAction> {
        let mut eph = lock(&self.ephemeral);
        let action = eph.pending_actions.remove(stanza_id)?;
        eph.pending_action_order.retain(|id| id != stanza_id);
        Some(action)
    }

    pub fn take_all_pending_actions(&self) -> Vec<PendingAction> {
        let mut eph = lock(&self.ephemeral);
        let mut actions = Vec::with_capacity(eph.pending_action_order.len());
        while let Some(stanza_id) = eph.pending_action_order.pop_front() {
            if let Some(action) = eph.pending_actions.remove(&stanza_id) {
                actions.push(action);
            }
        }
        for (_, action) in eph.pending_actions.drain() {
            actions.push(action);
        }
        actions
    }

    pub fn emit_messages(&self, pairs: impl IntoIterator<Item = (ChatId, MessageId)>) {
        self.emit_messages_except(pairs, None);
    }

    pub fn emit_messages_except(
        &self,
        pairs: impl IntoIterator<Item = (ChatId, MessageId)>,
        skip_chat: Option<&ChatId>,
    ) {
        let mut seen = HashSet::new();
        for (q_chat, q_id) in pairs {
            if skip_chat.is_some_and(|skip| skip == &q_chat) {
                continue;
            }
            if seen.insert((q_chat.clone(), q_id.clone())) {
                self.emit_message(&q_chat, &q_id);
            }
        }
    }

    pub fn insert_message_with_chat(
        &self,
        mut item: MessageItem,
        raw: Option<&[u8]>,
        track_sending: bool,
        change: impl FnOnce(&mut ChatSummary, &mut MessageItem),
    ) -> Option<(MessageItem, ChatSummary)> {
        let _guard = lock(&self.writes);
        let chat = self.resolve_merged(&item.chat_id);
        lock(&self.deleted_chats).remove(&chat);
        item.chat_id = chat.clone();
        self.canonicalize_message(&mut item);
        let existing_chat = self.checked(self.store.get_chat(&chat))?;
        let is_new_chat = existing_chat.is_none();
        let mut summary = existing_chat.unwrap_or_else(|| self.blank_chat(&chat));
        change(&mut summary, &mut item);
        self.checked(self.store.save_message_with_chat(&item, raw, &summary))?;
        if is_new_chat {
            let _ = self.checked(self.store.delete_deferred_chat_flags(&chat));
            lock(&self.deferred).remove(&chat);
        }
        let item = self
            .checked(self.store.get_message(&chat, &item.id))
            .flatten()
            .unwrap_or(item);
        self.wake_expiry();
        if track_sending {
            lock(&self.sending).insert(item.id.0.clone(), chat.clone());
        }
        self.emit(BackendEvent::MessageUpserted(item.clone()));
        self.emit_chat(summary.clone());
        drop(_guard);
        Some((item, summary))
    }

    pub fn canonical(&self, jid: &Jid, alt: Option<&Jid>) -> String {
        lock(&self.lids).canonical(jid, alt)
    }

    pub fn canonical_str(&self, jid: &str) -> String {
        lock(&self.lids).canonical_str(jid)
    }

    pub fn swap_user(&self, jid: &str) -> Option<String> {
        lock(&self.lids).swap(jid)
    }

    pub fn knows_lid(&self, lid: &str) -> bool {
        lock(&self.lids).pn_for(lid).is_some()
    }

    pub fn knows_mapping(&self, a: &Jid, b: &Jid) -> bool {
        lock(&self.lids).has_mapping(a, b)
    }

    pub fn learn(&self, a: &Jid, b: &Jid) {
        let learned = {
            let mut lids = lock(&self.lids);
            lids.learn(a, b)
                .and_then(|lid| lids.pn_for(&lid).map(|pn| (lid.clone(), pn.to_owned())))
        };
        if let Some((lid, pn)) = learned {
            let _ = self.checked(self.store.upsert_lid_pn(&lid, &pn));
            self.merge_chats(&ChatId::new(lid), &ChatId::new(pn));
        }
    }

    pub fn learn_if_unknown(&self, a: &Jid, b: &Jid) -> bool {
        let (newly_learned, compatible) = {
            let mut lids = lock(&self.lids);
            if let Some(lid) = lids.learn_if_unknown(a, b) {
                let learned = lids.pn_for(&lid).map(|pn| (lid.clone(), pn.to_owned()));
                (learned, true)
            } else {
                (None, lids.has_mapping(a, b))
            }
        };
        if let Some((lid, pn)) = newly_learned {
            let _ = self.checked(self.store.upsert_lid_pn(&lid, &pn));
            self.merge_chats(&ChatId::new(lid), &ChatId::new(pn));
        }
        compatible
    }

    pub fn merge_chats(&self, from: &ChatId, into: &ChatId) {
        if from == into {
            return;
        }
        let _guard = lock(&self.writes);
        let Some(outcome) = self.checked(self.store.merge_chat_atomic(from, into)) else {
            return;
        };
        lock(&self.merged_to).insert(from.clone(), into.clone());
        lock(&self.committed_live).migrate_chat(from, into);
        {
            let mut eph = lock(&self.ephemeral);
            if let Some(old_watermark) = eph.read_watermarks.remove(from) {
                let entry = eph.read_watermarks.entry(into.clone()).or_default();
                entry.inclusive_ts = entry.inclusive_ts.max(old_watermark.inclusive_ts);
                entry.strict_before_ts = entry.strict_before_ts.max(old_watermark.strict_before_ts);
            }
        }
        {
            let mut deferred = lock(&self.deferred);
            if let Some(old_flags) = deferred.remove(from) {
                let entry = deferred.entry(into.clone()).or_default();
                if entry.pinned.is_none() {
                    entry.pinned = old_flags.pinned;
                }
                if entry.muted_until.is_none() {
                    entry.muted_until = old_flags.muted_until;
                }
                if entry.archived.is_none() {
                    entry.archived = old_flags.archived;
                }
                if entry.favorite.is_none() {
                    entry.favorite = old_flags.favorite;
                }
                if entry.locked.is_none() {
                    entry.locked = old_flags.locked;
                }
            }
        }
        for chat in lock(&self.sending).values_mut() {
            if chat == from {
                *chat = into.clone();
            }
        }
        {
            let mut pending_reads = lock(&self.pending_reads);
            if let Some(batches) = pending_reads.remove(from) {
                pending_reads
                    .entry(into.clone())
                    .or_default()
                    .extend(batches);
            }
        }
        {
            let mut pending_unreads = lock(&self.pending_unreads);
            if pending_unreads.remove(from) {
                pending_unreads.insert(into.clone());
            }
        }
        {
            let mut eph = lock(&self.ephemeral);
            let moved: Vec<(MessageId, String)> = eph
                .wire_senders
                .iter()
                .filter(|((chat, _), _)| chat == from)
                .map(|((_, id), sender)| (id.clone(), sender.clone()))
                .collect();
            for (id, sender) in moved {
                eph.wire_senders.remove(&(from.clone(), id.clone()));
                eph.wire_senders.entry((into.clone(), id)).or_insert(sender);
            }
            let from_user = UserId::new(from.as_str());
            eph.readers
                .retain(|(c, _), seen| c != from && !seen.contains(&from_user));
        }
        drop(_guard);
        crate::whatsapp::actions::retry_pending_file_deletes(self);
        if let Some((chat, moved_any)) = outcome {
            self.emit(BackendEvent::ChatMerged {
                from: from.clone(),
                into: chat,
            });
            self.refresh_preview(into);
            if moved_any
                && let Some(mut messages) = self.checked(self.store.list_messages(into, None, 51))
            {
                let has_more = messages.len() > 50;
                if has_more {
                    messages.drain(..messages.len() - 50);
                }
                for message in &mut messages {
                    self.canonicalize_message(message);
                }
                self.emit(BackendEvent::MessagesLoaded {
                    chat: into.clone(),
                    before: None,
                    messages,
                    has_more,
                });
            }
        }
    }

    pub fn receipts(&self, chat: &ChatId, ids: &[MessageId], receipt: ReceiptState) {
        let mut changed = Vec::new();
        let mut scrubbed = Vec::new();
        let mut newest = 0;
        let should_scrub = matches!(
            receipt,
            ReceiptState::Sent | ReceiptState::Delivered | ReceiptState::Read
        );
        for id in ids {
            let Some(message) = self.get_message(chat, id) else {
                continue;
            };
            if !message.outgoing {
                continue;
            }
            if message.receipt.advance(receipt) != message.receipt
                && self
                    .checked(self.store.update_receipt(chat, id, receipt))
                    .is_some()
            {
                newest = newest.max(message.timestamp);
                changed.push(id.clone());
            }
            if should_scrub && message.view_once {
                let needs_scrub = !message.view_once_opened
                    || view_once_needs_scrub(
                        &message,
                        self.checked(self.store.get_raw_message(chat, id))
                            .flatten()
                            .is_some(),
                    );
                if needs_scrub
                    && self
                        .checked(self.store.scrub_view_once_media(chat, id))
                        .is_some_and(|(scrubbed, _)| scrubbed)
                {
                    scrubbed.push(id.clone());
                }
            } else if should_scrub && message.outgoing {
                let _ = self.checked(self.store.strip_raw_message_quote(chat, id));
            }
        }
        if !scrubbed.is_empty() {
            crate::whatsapp::actions::retry_pending_file_deletes(self);
            self.refresh_preview(chat);
            for id in &scrubbed {
                self.emit_message(chat, id);
            }
        }
        if changed.is_empty() {
            return;
        }
        self.emit(BackendEvent::ReceiptChanged {
            chat: chat.clone(),
            message_ids: changed,
            receipt,
        });
        if newest < self.get_chat(chat).map_or(0, |c| c.last_message_ts) {
            return;
        }
        self.update_chat(chat, |summary| {
            let latest = self
                .checked(self.store.list_messages(chat, None, 1))
                .and_then(|mut page| page.pop());
            let Some(latest) = latest.filter(|m| m.outgoing) else {
                return false;
            };
            let changed = summary.last_receipt != Some(latest.receipt);
            summary.last_receipt = Some(latest.receipt);
            changed
        });
    }

    pub fn group_reads(
        &self,
        chat: &ChatId,
        ids: &[MessageId],
        reader: &UserId,
    ) -> (Vec<MessageId>, bool) {
        let chat = self.resolve_merged(chat);
        let group = self.get_group(&chat);
        let missing: Vec<MessageId> = {
            let eph = lock(&self.ephemeral);
            ids.iter()
                .filter(|id| !eph.readers.contains_key(&(chat.clone(), (*id).clone())))
                .cloned()
                .collect()
        };
        let hydrated: Vec<(MessageId, Vec<UserId>)> = missing
            .into_iter()
            .map(|id| {
                let users = self
                    .checked(self.store.list_message_receipts(&chat, &id))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|entry| entry.read_at.is_some())
                    .map(|entry| entry.user_id)
                    .collect();
                (id, users)
            })
            .collect();
        let mut eph = lock(&self.ephemeral);
        if eph.readers.len() > 2048 {
            eph.readers.retain(|(c, _), _| c == &chat);
        }
        for (id, users) in hydrated {
            eph.readers
                .entry((chat.clone(), id))
                .or_default()
                .extend(users);
        }
        for id in ids {
            eph.readers
                .entry((chat.clone(), id.clone()))
                .or_default()
                .insert(reader.clone());
        }
        let Some(group) = group else {
            return (Vec::new(), true);
        };
        let needed = group.participants.len().saturating_sub(1).max(1);
        let ready = ids
            .iter()
            .filter(|id| {
                eph.readers
                    .get(&(chat.clone(), (*id).clone()))
                    .is_some_and(|seen| seen.len() >= needed)
            })
            .cloned()
            .collect();
        (ready, false)
    }

    pub fn evaluate_group_reads(&self, chat: &ChatId) {
        let Some(group) = self.get_group(chat) else {
            return;
        };
        let needed = group.participants.len().saturating_sub(1).max(1);
        let ready: Vec<MessageId> = {
            let eph = lock(&self.ephemeral);
            eph.readers
                .iter()
                .filter(|((c, _), seen)| c == chat && seen.len() >= needed)
                .map(|((_, id), _)| id.clone())
                .collect()
        };
        if !ready.is_empty() {
            self.receipts(chat, &ready, ReceiptState::Read);
        }
    }

    pub fn remember_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &Jid) {
        let wire = sender.to_non_ad_string();
        {
            let mut eph = lock(&self.ephemeral);
            if eph.wire_senders.len() >= 4096 {
                eph.wire_senders.retain(|(c, _), _| c == chat);
            }
            eph.wire_senders
                .insert((chat.clone(), id.clone()), wire.clone());
        }
        let _ = self.checked(self.store.set_wire_sender(chat, id, &wire));
    }

    pub fn wire_sender(&self, message: &MessageItem) -> String {
        let key = (message.chat_id.clone(), message.id.clone());
        let cached = {
            let eph = lock(&self.ephemeral);
            eph.wire_senders.get(&key).cloned()
        };
        if let Some(sender) = cached {
            return sender;
        }
        if let Some(sender) = self
            .checked(self.store.get_wire_sender(&message.chat_id, &message.id))
            .flatten()
        {
            {
                let mut eph = lock(&self.ephemeral);
                if eph.wire_senders.len() >= 4096 {
                    eph.wire_senders.retain(|(c, _), _| c == &message.chat_id);
                }
                eph.wire_senders.insert(key, sender.clone());
            }
            return sender;
        }
        message.sender_id.0.clone()
    }
}
