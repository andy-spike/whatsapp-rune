use super::*;
use whatsapp_rust::wacore_binary::JidExt;

pub fn history_stream(
    core: &Core,
    compressed: &[u8],
    max_decompressed: u64,
) -> Result<Vec<(ChatId, usize)>, whatsapp_rust::wacore::history_sync::HistorySyncError> {
    if core.is_quarantined() {
        return Ok(Vec::new());
    }
    let epoch = core.wipe_epoch();
    let mut meta_stream =
        whatsapp_rust::wacore::history_sync::HistorySyncStream::new(compressed, max_decompressed);
    while meta_stream.next_conversation_bytes()?.is_some() {
        if core.is_fenced(epoch) {
            return Ok(Vec::new());
        }
    }
    if core.is_fenced(epoch) {
        return Ok(Vec::new());
    }
    let remainder = meta_stream.remainder()?;
    apply_history_metadata(core, &remainder);
    let sync_type = Some(remainder.sync_type);

    let mut stream =
        whatsapp_rust::wacore::history_sync::HistorySyncStream::new(compressed, max_decompressed);
    let mut conversation = wa::Conversation::default();
    let mut synced = Vec::new();
    while stream.next_conversation_into(&mut conversation)? {
        if core.is_fenced(epoch) {
            return Ok(Vec::new());
        }
        if let Some(entry) = history_conversation_for_sync_at(core, &conversation, sync_type, epoch)
        {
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
    if core.is_fenced(epoch) {
        return Ok(Vec::new());
    }
    sweep_pending_mutations(core, epoch);
    Ok(canonical_history_chats(core, synced))
}

#[allow(dead_code)]
pub fn history(core: &Core, data: &wa::HistorySync) -> Vec<(ChatId, usize)> {
    if core.is_quarantined() {
        return Vec::new();
    }
    let epoch = core.wipe_epoch();
    apply_history_metadata(core, data);
    let sync_type = Some(data.sync_type);
    let mut synced = Vec::new();
    for conversation in &data.conversations {
        if core.is_fenced(epoch) {
            return Vec::new();
        }
        if let Some(entry) = history_conversation_for_sync_at(core, conversation, sync_type, epoch)
        {
            synced.push(entry);
        }
    }
    if core.is_fenced(epoch) {
        return Vec::new();
    }
    sweep_pending_mutations(core, epoch);
    synced
}

fn sweep_pending_mutations(core: &Core, epoch: u64) {
    let Some(targets) =
        core.checked(core.store.list_pending_mutation_targets_for_existing_messages())
    else {
        return;
    };
    for (chat, target) in targets {
        if core.is_fenced(epoch) {
            return;
        }
        apply_pending_mutations(core, &chat, &target);
    }
}

#[allow(dead_code)]
pub fn history_conversation(
    core: &Core,
    conversation: &wa::Conversation,
) -> Option<(ChatId, usize)> {
    history_conversation_for_sync(core, conversation, None)
}

pub fn history_conversation_for_sync(
    core: &Core,
    conversation: &wa::Conversation,
    sync_type: Option<wa::history_sync::HistorySyncType>,
) -> Option<(ChatId, usize)> {
    if core.is_quarantined() {
        return None;
    }
    history_conversation_for_sync_at(core, conversation, sync_type, core.wipe_epoch())
}

fn history_conversation_for_sync_at(
    core: &Core,
    conversation: &wa::Conversation,
    sync_type: Option<wa::history_sync::HistorySyncType>,
    epoch: u64,
) -> Option<(ChatId, usize)> {
    if core.is_fenced(epoch) {
        return None;
    }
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
    let conversation_timestamp = conversation
        .conversation_timestamp
        .or(conversation.last_msg_timestamp)
        .and_then(normalize_secs)
        .unwrap_or(0);
    let is_initial_bootstrap = is_initial_bootstrap_sync(sync_type);

    let (
        chat, summary, updated_ids, added, new_ids, secret_ids, existing_chat_existed,
        media_sha256, changes, scheduled_changed, any_ephemeral, scrubbed_vo_ids,
        redacted_vo_quotes,
    ) = {
        let _guard = super::core::lock(&core.writes);
        if core.is_fenced(epoch) {
            return None;
        }
        let chat = core.resolve_merged(&initial_chat);
        if super::core::lock(&core.deleted_chats).contains(&chat) {
            return None;
        }
        let existing_chat = core.checked(core.store.get_chat(&chat))?;
        let existing_chat_existed = existing_chat.is_some();
        let (history_cutoff, filtered_entries) = filter_history_entries_by_cutoff(
            core, &chat, existing_chat_existed, conversation_timestamp, &entries,
        )?;
        let PreparedHistory {
            new: mut new_items, raw, media_sha256, wire_senders, changes,
            existing_updates, existing_reactions, existing_kept, existing_addons,
            secrets, scrub_view_once, scheduled_changed, any_ephemeral,
        } = prepare_history_entries(
            core, &chat, group, filtered_entries.as_deref().unwrap_or(&entries),
            unread_count, is_initial_bootstrap, existing_chat.as_ref(), conversation_timestamp,
        )?;
        if history_cutoff > 0 && new_items.is_empty() && !existing_chat_existed
            && conversation_timestamp <= history_cutoff
        {
            return None;
        }
        let added = new_items.len();
        let new_ids: Vec<MessageId> = new_items
            .iter()
            .filter(|m| m.kind != MessageKind::Unavailable)
            .map(|m| m.id.clone())
            .collect();
        for msg in &mut new_items {
            msg.chat_id = chat.clone();
        }
        if core.is_fenced(epoch) {
            return None;
        }
        let secret_ids: Vec<MessageId> = secrets.iter().map(|(id, _)| id.clone()).collect();
        let mut updated_ids = core.checked(core.store.commit_history_conversation_with_secrets(
            &chat, &existing_updates, &new_items, &raw, &wire_senders, &secrets,
        ))?;
        let (scrubbed_vo_ids, redacted_vo_quotes) =
            scrub_history_view_once_ids(core, &chat, &scrub_view_once);
        apply_existing_history_kept_and_addons(
            core,
            &chat,
            existing_kept,
            existing_addons,
            &mut updated_ids,
            epoch,
        )?;
        for (id, reaction, ts) in existing_reactions {
            if core.is_fenced(epoch) {
                return None;
            }
            if core.checked(core.store.set_reaction_at(&chat, &id, &reaction, ts)) == Some(true)
                && !updated_ids.contains(&id)
            {
                updated_ids.push(id);
            }
        }
        if core.is_fenced(epoch) {
            return None;
        }
        let summary = write_history_summary_locked(
            core, &chat, group, conversation, is_initial_bootstrap, existing_chat,
        );
        (
            chat, summary, updated_ids, added, new_ids, secret_ids, existing_chat_existed,
            media_sha256, changes, scheduled_changed, any_ephemeral, scrubbed_vo_ids,
            redacted_vo_quotes,
        )
    };
    if core.is_fenced(epoch) {
        return None;
    }
    if any_ephemeral {
        core.wake_expiry();
    }
    emit_scrubbed_view_once(core, &chat, &scrubbed_vo_ids, redacted_vo_quotes, &updated_ids);
    if let Some(summary) = summary {
        core.emit_chat(summary);
    }
    if scheduled_changed {
        actions::emit_scheduled(core, None);
    }
    for id in &updated_ids {
        core.emit_message_and_preview(&chat, id);
    }
    if !media_sha256.is_empty() {
        let entries: Vec<(ChatId, MessageId, Vec<u8>)> = media_sha256
            .into_iter()
            .map(|(id, hash)| (chat.clone(), id, hash))
            .collect();
        let _ = core.checked(core.store.set_media_sha256_batch(&entries));
    }
    for id in &new_ids {
        if core.is_fenced(epoch) {
            return None;
        }
        apply_pending_mutations(core, &chat, id);
    }
    for id in &updated_ids {
        if core.is_fenced(epoch) {
            return None;
        }
        apply_pending_mutations(core, &chat, id);
    }
    for id in &secret_ids {
        if core.is_fenced(epoch) {
            return None;
        }
        if !new_ids.contains(id) && !updated_ids.contains(id) {
            apply_pending_mutations(core, &chat, id);
        }
    }
    for (author, change, admin, ts) in changes {
        if core.is_fenced(epoch) {
            return None;
        }
        match change {
            Content::Edit { target, body, .. } => edit_with_source(core, &chat, &MessageId::new(target), &author, &body, ts, MutationSource::Replay),
            Content::EventEdit { target, kind } => event_edit(core, &chat, &MessageId::new(target), &author, kind, ts),
            Content::Revoke { target } => revoke_with_source(core, &chat, &MessageId::new(target), &author, admin, ts, MutationSource::Replay),
            Content::Reaction { target, emoji } => react(core, &chat, &MessageId::new(target), &author, emoji, ts, false),
            Content::PollVote { target, enc_payload, enc_iv } => {
                poll_vote(core, &chat, &MessageId::new(target), &author, author.id.as_str(), &enc_payload, &enc_iv, ts);
            }
            Content::EventResponse { target, enc_payload, enc_iv } => {
                event_response(core, &chat, &MessageId::new(target), &author, author.id.as_str(), &enc_payload, &enc_iv, ts);
            }
            Content::Pin { target, pin, duration_secs } => {
                apply_pin_event_for(core, &chat, &MessageId::new(target), pin, duration_secs, ts, group, &author);
            }
            Content::Keep { target, keep } => keep_changed_at(core, &chat, &MessageId::new(target), keep, group, &author, ts),
            Content::EphemeralSetting { duration_secs } => {
                if existing_chat_existed && !is_initial_bootstrap {
                    continue;
                }
                if !group && matches!(duration_secs, 0 | 86_400 | 604_800 | 7_776_000) {
                    core.set_chat_ephemeral(&chat, duration_secs);
                }
            }
            Content::LiveLocationUpdate { target, latitude, longitude } => {
                if crate::domain::Coordinates::new(latitude, longitude).is_some() {
                    live_location_update(core, &chat, &MessageId::new(target), &author, latitude, longitude, ts);
                }
            }
            Content::LiveLocationEnded { target } => {
                live_location_ended_at(core, &chat, &MessageId::new(target), &author, ts);
            }
            Content::Message { .. } | Content::ScheduledEnvelope { .. } | Content::Ignore => {}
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
    pub existing_reactions: Vec<(MessageId, Reaction, i64)>,
    pub(super) existing_kept: Vec<MessageId>,
    pub(super) existing_addons: Vec<HistoryExistingAddons>,
    pub secrets: Vec<(MessageId, Vec<u8>)>,
    pub scrub_view_once: Vec<MessageId>,
    pub scheduled_changed: bool,
    pub any_ephemeral: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_history_entries(
    core: &Core,
    chat: &ChatId,
    group: bool,
    entries: &[(&wa::HistorySyncMsg, &wa::WebMessageInfo)],
    unread_count: usize,
    is_initial_bootstrap: bool,
    existing_chat: Option<&ChatSummary>,
    conversation_timestamp: i64,
) -> Option<PreparedHistory> {
    let own = core.own();
    let author_of = |from_me: bool, participant: Option<&str>| -> Author {
        history_author_of(core, &own, chat, from_me, participant)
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
    let deleted_tombstones = core.checked(core.store.list_deleted_tombstones(chat)).unwrap_or_default();
    let mut new: Vec<MessageItem> = Vec::new();
    let mut raw: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut media_sha256: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut wire_senders: Vec<(MessageId, String)> = Vec::new();
    let mut changes: Vec<(Author, Content, bool, i64)> = Vec::new();
    let mut existing_updates: Vec<HistoryExistingUpdate> = Vec::new();
    let mut existing_reactions: Vec<(MessageId, Reaction, i64)> = Vec::new();
    let mut existing_kept: Vec<MessageId> = Vec::new();
    let mut existing_addons: Vec<HistoryExistingAddons> = Vec::new();
    let mut secrets: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut scrub_view_once: Vec<MessageId> = Vec::new();
    let mut batch_authors: std::collections::HashMap<MessageId, Author> =
        std::collections::HashMap::new();
    let mut scheduled_changed = false;
    for (_, entry) in entries {
        let Some(key) = entry.key.as_option() else { continue };
        let Some(id) = key.id.as_deref().filter(|id| !id.is_empty()) else { continue };
        let id = MessageId::new(id);
        if deleted_tombstones.contains(&id)
            || core.checked(core.store.has_expired_message_tombstone(chat, &id)) == Some(true)
        {
            continue;
        }
        if let Some(existing) = existing_map.get(&id)
            && existing.kind != MessageKind::Unavailable
            && !existing.outgoing
            && existing.view_once
            && !existing.view_once_opened
            && entry_view_once_opened(entry)
        {
            scrub_view_once.push(id.clone());
        }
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
        if save_history_scheduled_if_missing(core, chat, &id, entry, message) {
            scheduled_changed = true;
        }
        let mut pushed_secret = false;
        if message.is_some()
            && let Some(secret) = entry_message_secret(entry, message)
        {
            let allow_secret = match existing_map.get(&id) {
                Some(existing) if existing.kind != MessageKind::Unavailable => {
                    author.wrote(core, existing)
                }
                _ => match batch_authors.get(&id) {
                    Some(first) => first.from_me == author.from_me && first.id == author.id,
                    None => true,
                },
            };
            if allow_secret {
                secrets.push((id.clone(), secret));
                pushed_secret = true;
            }
        }
        let revoked = message.is_none()
            && matches!(
                entry.message_stub_type,
                Some(
                    wa::web_message_info::StubType::REVOKE
                        | wa::web_message_info::StubType::ADMIN_REVOKE
                )
            );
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
            None => stub_content(core, entry),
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
                if let Some(existing) = existing_map.get(&id)
                    && existing.kind != MessageKind::Unavailable
                {
                    let timestamp = history_existing_timestamp(existing, entry_ts);
                    let mark_deleted = revoked && !existing.deleted;
                    let mark_starred = entry.starred == Some(true) && !existing.starred;
                    let receipt = if existing.outgoing {
                        let next = history_receipt(entry.status);
                        (existing.receipt.advance(next) != existing.receipt).then_some(next)
                    } else {
                        None
                    };
                    if existing.view_once
                        && receipt.is_some_and(|next| {
                            !matches!(next, ReceiptState::Pending | ReceiptState::Failed)
                        })
                    {
                        scrub_view_once.push(id.clone());
                    }
                    if timestamp.is_some() || mark_deleted || mark_starred || receipt.is_some() {
                        existing_updates.push(HistoryExistingUpdate {
                            id: id.clone(),
                            timestamp,
                            mark_deleted,
                            mark_starred,
                            receipt,
                        });
                    }
                    if entry_is_kept(entry)
                        && !existing.kept
                        && !existing.deleted
                        && !existing.view_once
                        && !mark_deleted
                    {
                        existing_kept.push(id.clone());
                    }
                    if !entry.poll_updates.is_empty() || !entry.event_responses.is_empty() {
                        existing_addons.push(HistoryExistingAddons {
                            id: id.clone(),
                            poll_updates: entry.poll_updates.clone(),
                            event_responses: entry.event_responses.clone(),
                        });
                    }
                    if !entry.reactions.is_empty() {
                        for (reaction, r_ts) in
                            build_history_reactions(core, &entry.reactions, &author_of)
                        {
                            existing_reactions.push((id.clone(), reaction, r_ts));
                        }
                    }
                    continue;
                }
                let effective_ts =
                    history_effective_timestamp(existing_map.get(&id), entry_ts);
                let (ephemeral_expiration, ephemeral_start) =
                    entry_ephemeral_fields(entry, message);
                let kept = entry_is_kept(entry) && !revoked && !view_once;
                if !kept && is_ephemeral_expired(core, ephemeral_expiration, ephemeral_start, effective_ts) {
                    if pushed_secret {
                        secrets.pop();
                    }
                    continue;
                }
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
                    kind,
                    message,
                    view_once,
                );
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
                    ) && crate::domain::Coordinates::new(lat, lng).is_some()
                    {
                        *latitude = lat;
                        *longitude = lng;
                    }
                    *live_ended = true;
                    *live_updated_at = Some(effective_ts);
                }
                new_item.ephemeral_expiration = ephemeral_expiration;
                new_item.ephemeral_start = ephemeral_start;
                new_item.receipt = if from_me {
                    history_receipt(entry.status)
                } else {
                    ReceiptState::Read
                };
                new_item.deleted = revoked;
                new_item.starred = entry.starred.unwrap_or(false);
                new_item.kept = kept;
                apply_history_poll_updates(core, &mut new_item.kind, &entry.poll_updates, &author_of);
                apply_history_event_responses(core, &mut new_item.kind, &entry.event_responses, &author_of);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if !entry.reactions.is_empty() {
                    for (reaction, r_ts) in
                        build_history_reactions(core, &entry.reactions, &author_of)
                    {
                        if r_ts > 0 {
                            existing_reactions.push((id.clone(), reaction, r_ts));
                        }
                    }
                }
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if !new_item.outgoing && new_item.view_once && entry_view_once_opened(entry) {
                    sanitize_opened_view_once(&mut new_item);
                } else {
                    sanitize_synced_outgoing_view_once(&mut new_item);
                }
                let omit_raw = (new_item.outgoing && new_item.view_once)
                    || (new_item.view_once && new_item.view_once_opened);
                if let Some(message) = message && !omit_raw {
                    let bytes = sanitize_raw_proto_for_ingest(message.get_base_message().encode_to_vec());
                    if let Some(hash) = actions::media_file_sha256(message) {
                        media_sha256.push((id.clone(), hash.to_vec()));
                    }
                    raw.push((id, bytes));
                }
                if new_item.kind != MessageKind::Unavailable {
                    batch_authors.entry(new_item.id.clone()).or_insert(author);
                }
                new.push(new_item);
            }
            Content::Ignore | Content::ScheduledEnvelope { .. } => {}
            Content::Edit {
                target,
                body,
                edited_kind,
            } if target == id.as_str()
                && existing_map
                    .get(&id)
                    .is_none_or(|m| m.kind == MessageKind::Unavailable) =>
            {
                let entry_ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                let effective_ts =
                    history_effective_timestamp(existing_map.get(&id), entry_ts);
                let edited_msg = message
                    .and_then(|m| m.get_base_message().protocol_message.as_option())
                    .and_then(|p| p.edited_message.as_option());
                let content_msg = edited_msg.or(message);
                let view_once = message.is_some_and(|m| m.is_view_once())
                    || content_msg.is_some_and(|m| m.is_view_once());
                let (ephemeral_expiration, ephemeral_start) =
                    entry_ephemeral_fields(entry, content_msg);
                let kept = entry_is_kept(entry) && !view_once;
                if !kept && is_ephemeral_expired(core, ephemeral_expiration, ephemeral_start, effective_ts) {
                    if pushed_secret {
                        secrets.pop();
                    }
                    continue;
                }
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let kind = edited_kind.unwrap_or(MessageKind::Text(body));
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    effective_ts,
                    kind,
                    content_msg,
                    view_once,
                );
                new_item.edited = true;
                new_item.ephemeral_expiration = ephemeral_expiration;
                new_item.ephemeral_start = ephemeral_start;
                new_item.receipt = if from_me {
                    history_receipt(entry.status)
                } else {
                    ReceiptState::Read
                };
                new_item.starred = entry.starred.unwrap_or(false);
                new_item.kept = kept;
                apply_history_poll_updates(core, &mut new_item.kind, &entry.poll_updates, &author_of);
                apply_history_event_responses(core, &mut new_item.kind, &entry.event_responses, &author_of);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if !entry.reactions.is_empty() {
                    for (reaction, r_ts) in
                        build_history_reactions(core, &entry.reactions, &author_of)
                    {
                        if r_ts > 0 {
                            existing_reactions.push((id.clone(), reaction, r_ts));
                        }
                    }
                }
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if !new_item.outgoing && new_item.view_once && entry_view_once_opened(entry) {
                    sanitize_opened_view_once(&mut new_item);
                } else {
                    sanitize_synced_outgoing_view_once(&mut new_item);
                }
                let omit_raw = (new_item.outgoing && new_item.view_once)
                    || (new_item.view_once && new_item.view_once_opened);
                if let Some(content_msg) = content_msg && !omit_raw {
                    let bytes = sanitize_raw_proto_for_ingest(content_msg.get_base_message().encode_to_vec());
                    if let Some(hash) = actions::media_file_sha256(content_msg) {
                        media_sha256.push((id.clone(), hash.to_vec()));
                    }
                    raw.push((id, bytes));
                }
                if new_item.kind != MessageKind::Unavailable {
                    batch_authors.entry(new_item.id.clone()).or_insert(author);
                }
                new.push(new_item);
            }
            change => {
                let admin = group
                    && matches!(change, Content::Revoke { .. })
                    && (entry.message_stub_type
                        == Some(wa::web_message_info::StubType::ADMIN_REVOKE)
                        || (message.is_some_and(|m| {
                            m.get_base_message()
                                .protocol_message
                                .as_option()
                                .and_then(|p| p.key.as_option())
                                .is_some_and(|k| history_revoke_targets_other(core, &author, &own, k))
                        }) && core
                            .get_group(chat)
                            .is_some_and(|info| is_group_admin(core, &info, &author))));
                let ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                changes.push((author, change, admin, ts));
            }
        }
    }
    let mark_unread_delivered = is_initial_bootstrap
        || existing_chat.is_none_or(|chat| conversation_timestamp >= chat.last_message_ts);
    if unread_count > 0 && mark_unread_delivered {
        let existing_unread = core
            .checked(core.store.count_unread_incoming_after(chat, 0))
            .unwrap_or(0) as usize;
        let to_mark = unread_count.saturating_sub(existing_unread);
        for item in new
            .iter_mut()
            .rev()
            .filter(|m| !m.outgoing)
            .take(to_mark)
        {
            item.receipt = ReceiptState::Delivered;
        }
    }
    let any_ephemeral = new.iter().any(|m| m.ephemeral_expiration > 0)
        || existing_updates.iter().any(|u| {
            existing_map
                .get(&u.id)
                .is_some_and(|m| m.ephemeral_expiration > 0)
        });

    Some(PreparedHistory {
        new,
        raw,
        media_sha256,
        wire_senders,
        changes,
        existing_updates,
        existing_reactions,
        existing_kept,
        existing_addons,
        secrets,
        scrub_view_once,
        scheduled_changed,
        any_ephemeral,
    })
}
