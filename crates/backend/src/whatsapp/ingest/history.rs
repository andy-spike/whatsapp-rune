use super::*;
use std::collections::HashMap;
use whatsapp_rust::wacore_binary::JidExt;

pub fn apply_history_metadata(core: &Core, data: &wa::HistorySync) {
    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut pairs: Vec<(Jid, Jid)> = Vec::new();
    for mapping in &data.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (
            mapping.pn_jid.as_deref().and_then(jid::parse),
            mapping.lid_jid.as_deref().and_then(jid::parse),
        ) && seen_pairs.insert((pn.to_non_ad_string(), lid.to_non_ad_string()))
            && !core.knows_mapping(&pn, &lid)
        {
            pairs.push((pn, lid));
        }
    }
    core.learn_batch(&pairs);
    let mut pushnames: HashMap<String, String> = HashMap::new();
    for entry in &data.pushnames {
        if let (Some(id), Some(name)) = (&entry.id, &entry.pushname)
            && !name.is_empty()
        {
            pushnames.insert(core.canonical_str(id), name.clone());
        }
    }
    core.update_pushnames_batch(pushnames.into_iter().collect());
}

pub fn canonical_history_chats(core: &Core, synced: Vec<(ChatId, usize)>) -> Vec<(ChatId, usize)> {
    let mut merged: Vec<(ChatId, usize)> = Vec::new();
    for (chat, added) in synced {
        let chat = core.resolve_merged(&chat);
        if let Some((_, total)) = merged.iter_mut().find(|(existing, _)| *existing == chat) {
            *total = total.saturating_add(added);
        } else {
            merged.push((chat, added));
        }
    }
    merged
}

pub fn history_stream(
    core: &Core,
    compressed: &[u8],
    max_decompressed: u64,
) -> Result<Vec<(ChatId, usize)>, whatsapp_rust::wacore::history_sync::HistorySyncError> {
    let mut stream =
        whatsapp_rust::wacore::history_sync::HistorySyncStream::new(compressed, max_decompressed);
    let mut conversation = wa::Conversation::default();
    let mut synced = Vec::new();
    while stream.next_conversation_into(&mut conversation)? {
        if let Some(entry) = history_conversation(core, &conversation) {
            synced.push(entry);
        }
    }
    let skipped = stream.skipped_conversations();
    if skipped > 0 {
        tracing::warn!(
            skipped,
            "skipped undecodable conversations in a history sync chunk"
        );
    }
    let remainder = stream.remainder()?;
    apply_history_metadata(core, &remainder);
    Ok(canonical_history_chats(core, synced))
}

#[allow(dead_code)]
pub fn history(core: &Core, data: &wa::HistorySync) -> Vec<(ChatId, usize)> {
    apply_history_metadata(core, data);
    let mut synced = Vec::new();
    for conversation in &data.conversations {
        if let Some(entry) = history_conversation(core, conversation) {
            synced.push(entry);
        }
    }
    synced
}

pub fn history_existing_timestamp(existing: &MessageItem, entry_ts: i64) -> Option<i64> {
    if entry_ts <= 0 || existing.timestamp == entry_ts {
        return None;
    }
    match existing.kind {
        MessageKind::Unavailable => {
            let corrected = placeholder_timestamp(existing.timestamp, entry_ts);
            (corrected != existing.timestamp).then_some(corrected)
        }
        _ if existing.outgoing || existing.timestamp <= 0 || entry_ts < existing.timestamp => {
            Some(entry_ts)
        }
        _ => None,
    }
}

pub fn history_effective_timestamp(existing: Option<&MessageItem>, entry_ts: i64) -> i64 {
    let Some(existing) = existing else {
        return entry_ts;
    };
    if entry_ts <= 0 {
        return existing.timestamp;
    }
    match existing.kind {
        MessageKind::Unavailable => placeholder_timestamp(existing.timestamp, entry_ts),
        _ if existing.outgoing || existing.timestamp <= 0 => entry_ts,
        _ => entry_ts.min(existing.timestamp),
    }
}

pub fn history_receipt(status: Option<wa::web_message_info::Status>) -> ReceiptState {
    use wa::web_message_info::Status;
    match status {
        Some(Status::ERROR) => ReceiptState::Failed,
        Some(Status::PENDING) => ReceiptState::Pending,
        Some(Status::DELIVERY_ACK) => ReceiptState::Delivered,
        Some(Status::READ | Status::PLAYED) => ReceiptState::Read,
        _ => ReceiptState::Sent,
    }
}

pub fn history_conversation(
    core: &Core,
    conversation: &wa::Conversation,
) -> Option<(ChatId, usize)> {
    let address = jid::parse(&conversation.id).filter(jid::is_chat)?;
    let pn = conversation.pn_jid.as_deref().and_then(jid::parse);
    let lid = conversation.lid_jid.as_deref().and_then(jid::parse);
    for alias in [&pn, &lid].into_iter().flatten() {
        core.learn(&address, alias);
    }
    let group = address.is_group();
    let initial_chat = core.resolve_merged(&ChatId::new(core.canonical(&address, pn.as_ref())));

    let mut entries: Vec<(&wa::HistorySyncMsg, &wa::WebMessageInfo)> = conversation
        .messages
        .iter()
        .filter_map(|outer| outer.message.as_option().map(|info| (outer, info)))
        .collect();
    entries.sort_by_key(|(_, info)| info.message_timestamp.unwrap_or(0));
    let mut start = 0usize;
    while start < entries.len() {
        let timestamp = entries[start].1.message_timestamp.unwrap_or(0);
        let mut end = start + 1;
        while end < entries.len() && entries[end].1.message_timestamp.unwrap_or(0) == timestamp {
            end += 1;
        }
        if end - start > 1 {
            if entries[start..end]
                .iter()
                .all(|(outer, _)| outer.msg_order_id.is_some())
            {
                entries[start..end].sort_by_key(|(outer, _)| outer.msg_order_id);
            } else {
                entries[start..end].reverse();
            }
        }
        start = end;
    }

    let unread_count = conversation.unread_count.unwrap_or(0) as usize;
    let prepared = prepare_history_entries(core, &initial_chat, group, &entries, unread_count)?;
    let PreparedHistory {
        new: new_items,
        raw,
        media_sha256,
        wire_senders,
        changes,
        existing_updates,
        secrets,
    } = prepared;
    let (chat, summary, updated_ids, added, new_ids) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(&initial_chat);
        if super::core::lock(&core.deleted_chats).contains(&chat) {
            return None;
        }
        let mut new = new_items;
        let added = new.len();
        let new_ids: Vec<MessageId> = new.iter().map(|m| m.id.clone()).collect();
        for msg in &mut new {
            msg.chat_id = chat.clone();
        }
        let updated_ids = core.checked(core.store.commit_history_conversation(
            &chat,
            &existing_updates,
            &new,
            &raw,
            &wire_senders,
        ))?;
        let summary = write_history_summary_locked(core, &chat, group, conversation);
        (chat, summary, updated_ids, added, new_ids)
    };
    if let Some(summary) = summary {
        core.emit_chat(summary);
    }
    for id in updated_ids {
        core.emit_message_and_preview(&chat, &id);
    }
    if !media_sha256.is_empty() {
        let entries: Vec<(ChatId, MessageId, Vec<u8>)> = media_sha256
            .into_iter()
            .map(|(id, hash)| (chat.clone(), id, hash))
            .collect();
        let _ = core.checked(core.store.set_media_sha256_batch(&entries));
    }
    for (id, secret) in secrets {
        let _ = core.checked(core.store.set_message_secret(&chat, &id, &secret));
    }
    for id in &new_ids {
        apply_pending_mutations(core, &chat, id);
    }
    for (author, change, admin, ts) in changes {
        match change {
            Content::Edit { target, body } => {
                edit(core, &chat, &MessageId::new(target), &author, &body, ts);
            }
            Content::Revoke { target } => {
                revoke(core, &chat, &MessageId::new(target), &author, admin, ts);
            }
            Content::Reaction { target, emoji } => {
                react(core, &chat, &MessageId::new(target), &author, emoji, ts, false);
            }
            Content::PollVote {
                target,
                enc_payload,
                enc_iv,
            } => {
                poll_vote(
                    core,
                    &chat,
                    &MessageId::new(target),
                    &author,
                    author.id.as_str(),
                    &enc_payload,
                    &enc_iv,
                    ts,
                );
            }
            Content::EventResponse {
                target,
                enc_payload,
                enc_iv,
            } => {
                event_response(
                    core,
                    &chat,
                    &MessageId::new(target),
                    &author,
                    author.id.as_str(),
                    &enc_payload,
                    &enc_iv,
                    ts,
                );
            }
            Content::Pin {
                target,
                pin,
                duration_secs,
            } => {
                pin_changed(core, &chat, &MessageId::new(target), pin, duration_secs);
            }
            Content::Keep { target, keep } => {
                keep_changed(core, &chat, &MessageId::new(target), keep);
            }
            Content::EphemeralSetting { duration_secs } => {
                core.set_chat_ephemeral(&chat, duration_secs);
            }
            Content::LiveLocationUpdate {
                target,
                latitude,
                longitude,
            } => {
                live_location_update(
                    core,
                    &chat,
                    &MessageId::new(target),
                    latitude,
                    longitude,
                    ts,
                );
            }
            Content::LiveLocationEnded { target } => {
                live_location_ended(core, &chat, &MessageId::new(target));
            }
            Content::Message { .. } | Content::Ignore => {}
        }
    }
    Some((chat, added))
}

pub struct PreparedHistory {
    pub new: Vec<MessageItem>,
    pub raw: Vec<(MessageId, Vec<u8>)>,
    pub media_sha256: Vec<(MessageId, Vec<u8>)>,
    pub wire_senders: Vec<(MessageId, String)>,
    pub changes: Vec<(Author, Content, bool, i64)>,
    pub existing_updates: Vec<HistoryExistingUpdate>,
    pub secrets: Vec<(MessageId, Vec<u8>)>,
}

pub fn prepare_history_entries(
    core: &Core,
    chat: &ChatId,
    group: bool,
    entries: &[(&wa::HistorySyncMsg, &wa::WebMessageInfo)],
    unread_count: usize,
) -> Option<PreparedHistory> {
    let own = core.own();
    let author_of = |from_me: bool, participant: Option<&str>| -> Author {
        let id = if from_me {
            own.id()
        } else {
            participant
                .filter(|p| !p.is_empty())
                .map_or_else(|| chat.0.clone(), |p| core.canonical_str(p))
        };
        Author { id, from_me }
    };
    let candidate_ids: Vec<MessageId> = {
        let mut seen: HashSet<MessageId> = HashSet::new();
        let mut ids: Vec<MessageId> = Vec::new();
        for (_, entry) in entries {
            let Some(id) = entry
                .key
                .as_option()
                .and_then(|key| key.id.as_deref())
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let id = MessageId::new(id);
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
        ids
    };
    let existing_map = core.checked(core.store.get_messages_by_ids(chat, &candidate_ids))?;

    let mut new: Vec<MessageItem> = Vec::new();
    let mut raw: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut media_sha256: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut wire_senders: Vec<(MessageId, String)> = Vec::new();
    let mut changes: Vec<(Author, Content, bool, i64)> = Vec::new();
    let mut existing_updates: Vec<HistoryExistingUpdate> = Vec::new();
    let mut secrets: Vec<(MessageId, Vec<u8>)> = Vec::new();
    for (_, entry) in entries {
        let Some(key) = entry.key.as_option() else {
            continue;
        };
        let Some(id) = key.id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let id = MessageId::new(id);
        let from_me = key.from_me.unwrap_or(false);
        let author = author_of(
            from_me,
            key.participant.as_deref().or(entry.participant.as_deref()),
        );
        let wire_participant = key
            .participant
            .as_deref()
            .or(entry.participant.as_deref())
            .and_then(jid::parse)
            .map(|jid| jid.to_non_ad_string());
        let message = entry.message.as_option();
        if let Some(message) = message
            && let Some(secret) = convert::message_secret(message)
        {
            secrets.push((id.clone(), secret));
        }
        let revoked = message.is_none()
            && entry.message_stub_type == Some(wa::web_message_info::StubType::REVOKE);
        let content = match message {
            Some(message) => convert::classify(message),
            None if revoked => Content::Message {
                kind: MessageKind::System(String::new()),
                view_once: false,
            },
            None if entry.message_stub_type == Some(wa::web_message_info::StubType::CIPHERTEXT) => {
                Content::Message {
                    kind: MessageKind::Unavailable,
                    view_once: false,
                }
            }
            None => stub_content(entry.message_stub_type),
        };
        match content {
            Content::Message {
                mut kind,
                view_once,
            } => {
                if group
                    && let MessageKind::Call { is_group, .. } = &mut kind
                {
                    *is_group = true;
                }
                let entry_ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                let mut carried_receipt = None;
                if let Some(existing) = existing_map.get(&id) {
                    if existing.kind != MessageKind::Unavailable && entry.reactions.is_empty() {
                        let timestamp = history_existing_timestamp(existing, entry_ts);
                        let mark_deleted = revoked && !existing.deleted;
                        let mark_starred = entry.starred == Some(true) && !existing.starred;
                        let receipt = if existing.outgoing {
                            let next = history_receipt(entry.status);
                            (existing.receipt.advance(next) != existing.receipt).then_some(next)
                        } else {
                            None
                        };
                        if timestamp.is_some() || mark_deleted || mark_starred || receipt.is_some()
                        {
                            existing_updates.push(HistoryExistingUpdate {
                                id,
                                timestamp,
                                mark_deleted,
                                mark_starred,
                                receipt,
                            });
                        }
                        continue;
                    }
                    if existing.kind != MessageKind::Unavailable {
                        carried_receipt = Some(existing.receipt);
                    }
                }
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let effective_ts =
                    history_effective_timestamp(existing_map.get(&id), entry_ts);
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    effective_ts,
                    kind,
                    message,
                );
                new_item.view_once = view_once;
                if let Some(final_live) = entry.final_live_location.as_option()
                    && let MessageKind::Location {
                        live: true,
                        latitude,
                        longitude,
                        live_ended,
                        live_updated_at,
                        ..
                    } = &mut new_item.kind
                {
                    if let (Some(lat), Some(lng)) = (
                        final_live.degrees_latitude,
                        final_live.degrees_longitude,
                    ) {
                        *latitude = lat;
                        *longitude = lng;
                    }
                    *live_ended = true;
                    *live_updated_at = Some(effective_ts);
                }
                if new_item.ephemeral_expiration == 0 {
                    new_item.ephemeral_expiration = entry.ephemeral_duration.unwrap_or(0);
                }
                if new_item.ephemeral_expiration > 0 {
                    new_item.ephemeral_start = entry
                        .ephemeral_start_timestamp
                        .and_then(normalize_secs)
                        .unwrap_or(0);
                }
                new_item.receipt = match carried_receipt {
                    Some(receipt) if from_me => receipt.advance(history_receipt(entry.status)),
                    Some(receipt) => receipt,
                    None if from_me => history_receipt(entry.status),
                    None => ReceiptState::Read,
                };
                new_item.deleted = revoked;
                new_item.starred = entry.starred.unwrap_or(false);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if let Some(message) = message {
                    let bytes = message.get_base_message().encode_to_vec();
                    if let Some(hash) = actions::media_file_sha256(message) {
                        media_sha256.push((id.clone(), hash.to_vec()));
                    }
                    raw.push((id, bytes));
                }
                new.push(new_item);
            }
            Content::Ignore => {}
            Content::Edit { target, body }
                if target == id.as_str() && !existing_map.contains_key(&id) =>
            {
                let entry_ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                let effective_ts =
                    history_effective_timestamp(existing_map.get(&id), entry_ts);
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    effective_ts,
                    MessageKind::Text(body),
                    message,
                );
                new_item.edited = true;
                new_item.view_once = message.is_some_and(|m| m.is_view_once());
                if new_item.ephemeral_expiration == 0 {
                    new_item.ephemeral_expiration = entry.ephemeral_duration.unwrap_or(0);
                }
                if new_item.ephemeral_expiration > 0 {
                    new_item.ephemeral_start = entry
                        .ephemeral_start_timestamp
                        .and_then(normalize_secs)
                        .unwrap_or(0);
                }
                new_item.receipt = if from_me {
                    history_receipt(entry.status)
                } else {
                    ReceiptState::Read
                };
                new_item.starred = entry.starred.unwrap_or(false);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if let Some(message) = message {
                    let bytes = message.get_base_message().encode_to_vec();
                    if let Some(hash) = actions::media_file_sha256(message) {
                        media_sha256.push((id.clone(), hash.to_vec()));
                    }
                    raw.push((id, bytes));
                }
                new.push(new_item);
            }
            change => {
                let admin = message.is_some_and(|m| {
                    m.get_base_message()
                        .protocol_message
                        .as_option()
                        .and_then(|p| p.key.as_option())
                        .is_some_and(|k| group && k.from_me == Some(false))
                });
                let ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                changes.push((author, change, admin, ts));
            }
        }
    }
    if unread_count > 0 {
        for item in new
            .iter_mut()
            .rev()
            .filter(|m| !m.outgoing)
            .take(unread_count)
        {
            item.receipt = ReceiptState::Delivered;
        }
    }

    Some(PreparedHistory {
        new,
        raw,
        media_sha256,
        wire_senders,
        changes,
        existing_updates,
        secrets,
    })
}

fn stub_content(stub: Option<wa::web_message_info::StubType>) -> Content {
    use wa::web_message_info::StubType;
    let (kind, view_once) = match stub {
        Some(StubType::CALL_MISSED_VOICE) => (
            MessageKind::Call {
                call_id: None,
                is_video: false,
                is_group: false,
                outcome: CallOutcome::Missed,
                duration_secs: None,
            },
            false,
        ),
        Some(StubType::CALL_MISSED_VIDEO) => (
            MessageKind::Call {
                call_id: None,
                is_video: true,
                is_group: false,
                outcome: CallOutcome::Missed,
                duration_secs: None,
            },
            false,
        ),
        Some(StubType::CALL_MISSED_GROUP_VOICE) => (
            MessageKind::Call {
                call_id: None,
                is_video: false,
                is_group: true,
                outcome: CallOutcome::Missed,
                duration_secs: None,
            },
            false,
        ),
        Some(StubType::CALL_MISSED_GROUP_VIDEO) => (
            MessageKind::Call {
                call_id: None,
                is_video: true,
                is_group: true,
                outcome: CallOutcome::Missed,
                duration_secs: None,
            },
            false,
        ),
        Some(StubType::SCHEDULED_CALL_START_MESSAGE) => {
            (MessageKind::System("Scheduled call started".to_owned()), false)
        }
        Some(StubType::LINKED_GROUP_CALL_START) => {
            (MessageKind::System("Group call started".to_owned()), false)
        }
        Some(StubType::SCHEDULED_CALL_CANCEL) => {
            (MessageKind::System("Scheduled call canceled".to_owned()), false)
        }
        _ => return Content::Ignore,
    };
    Content::Message { kind, view_once }
}

pub fn apply_history_reactions(
    core: &Core,
    item: &mut MessageItem,
    reactions: &[wa::Reaction],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) {
    for reaction in reactions {
        let Some(key) = reaction.key.as_option() else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let emoji = reaction.text.clone().unwrap_or_default();
        let sender_id = UserId::new(who.id.as_str());
        item.reactions.retain(|r| r.sender_id != sender_id);
        if !emoji.is_empty() {
            item.reactions.push(Reaction {
                emoji,
                sender_name: Some(sender_name(core, &who.id, who.from_me, "")),
                sender_id,
            });
        }
    }
}

pub fn normalize_secs(raw: u64) -> Option<i64> {
    if raw == 0 {
        return None;
    }
    let secs = if raw >= 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    let secs = i64::try_from(secs).ok()?;
    let ceiling = now().saturating_add(86_400);
    Some(secs.min(ceiling))
}

pub fn write_history_summary_locked(
    core: &Core,
    chat: &ChatId,
    group: bool,
    conversation: &wa::Conversation,
) -> Option<ChatSummary> {
    let newest = core
        .checked(core.store.list_messages(chat, None, 1))
        .and_then(|mut page| page.pop());
    let newest = newest.as_ref();
    let timestamp = conversation
        .conversation_timestamp
        .or(conversation.last_msg_timestamp)
        .and_then(normalize_secs)
        .unwrap_or(0);
    let has_state = conversation.pinned.is_some_and(|p| p > 0)
        || conversation.archived == Some(true)
        || conversation.mute_end_time.is_some()
        || conversation.unread_count.is_some_and(|u| u > 0)
        || conversation.marked_as_unread == Some(true)
        || conversation.ephemeral_expiration.is_some_and(|e| e > 0);
    let existing = core.checked(core.store.get_chat(chat))?;
    if existing.is_none() && newest.is_none() && !has_state {
        return None;
    }
    let name = conversation
        .name
        .as_deref()
        .or(conversation.display_name.as_deref())
        .filter(|n| !n.is_empty());
    let has_address_book_name = !group && core.contact(&chat.0).is_some_and(|c| c.name.is_some());
    let mut summary = existing.unwrap_or_else(|| core.blank_chat(chat));
    if let Some(name) = name.filter(|_| !has_address_book_name) {
        summary.title = name.to_owned();
        summary.initials = jid::initials(name);
    }
    if timestamp >= summary.last_message_ts
        && let Some(unread) = conversation.unread_count
    {
        if timestamp > summary.last_message_ts || summary.last_message_ts == 0 {
            summary.unread_count = unread;
        } else {
            summary.unread_count = summary.unread_count.max(unread);
        }
    }
    if conversation.marked_as_unread == Some(true) {
        summary.unread_count = summary.unread_count.max(1);
    }
    if let Some(newest) = newest {
        set_last(&mut summary, newest);
    } else {
        summary.last_message_ts = 0;
    }
    if let Some(pinned) = conversation.pinned {
        summary.pinned = pinned > 0;
    }
    if let Some(archived) = conversation.archived {
        summary.archived = archived;
    }
    if conversation.mute_end_time.is_some() {
        summary.muted_until = convert::history_muted_until(conversation.mute_end_time);
    }
    if let Some(expiration) = conversation.ephemeral_expiration {
        summary.ephemeral_expiration = expiration;
    }
    core.checked(core.store.upsert_chat(&summary))?;
    Some(summary)
}
