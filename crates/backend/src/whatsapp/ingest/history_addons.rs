use super::*;

pub(super) struct HistoryExistingAddons {
    pub id: MessageId,
    pub poll_updates: Vec<wa::PollUpdate>,
    pub event_responses: Vec<wa::EventResponse>,
}

pub(super) fn entry_is_kept(entry: &wa::WebMessageInfo) -> bool {
    entry.keep_in_chat.as_option().and_then(|k| k.keep_type) == Some(wa::KeepType::KeepForAll)
}

pub(super) fn entry_ephemeral_fields(
    entry: &wa::WebMessageInfo,
    message: Option<&wa::Message>,
) -> (u32, i64) {
    let expiration = message
        .map(ephemeral_expiration_of)
        .filter(|&secs| secs > 0)
        .or(entry.ephemeral_duration)
        .unwrap_or(0);
    let start = if expiration > 0 {
        entry
            .ephemeral_start_timestamp
            .and_then(normalize_secs)
            .unwrap_or(0)
    } else {
        0
    };
    (expiration, start)
}

pub(super) fn is_ephemeral_expired(
    core: &Core,
    ephemeral_expiration: u32,
    ephemeral_start: i64,
    fallback_ts: i64,
) -> bool {
    if ephemeral_expiration == 0 || !core.has_server_clock() {
        return false;
    }
    let base = if ephemeral_start > 0 {
        ephemeral_start
    } else {
        fallback_ts
    };
    base > 0 && base.saturating_add(i64::from(ephemeral_expiration)) <= core.effective_now()
}

pub(super) fn dropped_by_history_cutoff(
    core: &Core,
    chat: &ChatId,
    ts: i64,
    is_offline: bool,
    recovered: bool,
) -> bool {
    let Some((cleared_before, deleted_at)) = core
        .checked(core.store.get_chat_history_cutoff(chat))
        .flatten()
    else {
        return false;
    };
    let cutoff_ts = cleared_before.max(deleted_at);
    cutoff_ts > 0 && ts > 0 && (ts < cutoff_ts || ((is_offline || recovered) && ts <= cutoff_ts))
}

pub(super) fn entry_view_once_opened(entry: &wa::WebMessageInfo) -> bool {
    entry.status == Some(wa::web_message_info::Status::PLAYED) || entry.clear_media == Some(true)
}

pub(super) fn sanitize_opened_view_once(item: &mut MessageItem) {
    item.view_once_opened = true;
    item.link_preview = None;
    match &mut item.kind {
        MessageKind::Text(text) => text.clear(),
        MessageKind::Image { caption, .. }
        | MessageKind::Video { caption, .. }
        | MessageKind::Document { caption, .. }
        | MessageKind::GroupInvite { caption, .. } => *caption = None,
        _ => {}
    }
    if let Some(media) = item.kind.media_mut() {
        media.status = crate::domain::MediaStatus::DeletedPermanently;
        media.local_path = None;
        media.thumbnail_path = None;
    }
}

pub(super) fn scrub_history_view_once_ids(
    core: &Core,
    chat: &ChatId,
    ids: &[MessageId],
) -> (Vec<MessageId>, Vec<(ChatId, MessageId)>) {
    let mut scrubbed_ids = Vec::new();
    let mut redacted_quotes = Vec::new();
    for id in ids {
        if scrubbed_ids.contains(id) {
            continue;
        }
        if let Some((scrubbed, quotes)) =
            core.checked(core.store.scrub_view_once_media_collecting_quotes(chat, id))
            && scrubbed
        {
            scrubbed_ids.push(id.clone());
            redacted_quotes.extend(quotes);
        }
    }
    (scrubbed_ids, redacted_quotes)
}

pub(super) fn emit_scrubbed_view_once(
    core: &Core,
    chat: &ChatId,
    scrubbed_ids: &[MessageId],
    redacted_quotes: Vec<(ChatId, MessageId)>,
    skip_ids: &[MessageId],
) {
    if scrubbed_ids.is_empty() {
        return;
    }
    actions::retry_pending_file_deletes(core);
    core.refresh_preview(chat);
    for id in scrubbed_ids {
        if !skip_ids.contains(id) {
            core.emit_message(chat, id);
        }
    }
    let mut seen = HashSet::new();
    for (q_chat, q_id) in redacted_quotes {
        if q_chat == *chat && (scrubbed_ids.contains(&q_id) || skip_ids.contains(&q_id)) {
            continue;
        }
        if seen.insert((q_chat.clone(), q_id.clone())) {
            core.emit_message(&q_chat, &q_id);
        }
    }
}

pub(super) fn entry_message_secret(
    entry: &wa::WebMessageInfo,
    message: Option<&wa::Message>,
) -> Option<Vec<u8>> {
    message.and_then(convert::message_secret).or_else(|| {
        entry
            .message_secret
            .as_ref()
            .filter(|secret| secret.len() == 32)
            .cloned()
    })
}

pub(super) fn sanitize_raw_proto_for_ingest(raw: Vec<u8>) -> Vec<u8> {
    crate::storage::sqlite::strip_quoted_message_from_raw_proto(&raw).unwrap_or(raw)
}

pub(super) fn history_author_of(
    core: &Core,
    own: &core::Own,
    chat: &ChatId,
    from_me: bool,
    participant: Option<&str>,
) -> Author {
    let id = if from_me {
        own.id()
    } else {
        participant
            .filter(|p| !p.is_empty())
            .map_or_else(|| chat.0.clone(), |p| core.canonical_str(p))
    };
    Author { id, from_me }
}

pub(super) fn event_rsvp_status_of(
    response: wa::message::event_response_message::EventResponseType,
) -> Option<EventRsvpStatus> {
    match response {
        wa::message::event_response_message::EventResponseType::Going => {
            Some(EventRsvpStatus::Going)
        }
        wa::message::event_response_message::EventResponseType::NotGoing => {
            Some(EventRsvpStatus::NotGoing)
        }
        wa::message::event_response_message::EventResponseType::Maybe => {
            Some(EventRsvpStatus::Maybe)
        }
        _ => None,
    }
}

pub(super) fn apply_history_poll_updates(
    core: &Core,
    kind: &mut MessageKind,
    updates: &[wa::PollUpdate],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) -> bool {
    if updates.is_empty() {
        return false;
    }
    let option_hashes: Vec<(Vec<u8>, String)> = match kind {
        MessageKind::Poll { options, .. } => options
            .iter()
            .map(|option| (compute_option_hash(&option.name).to_vec(), option.name.clone()))
            .collect(),
        _ => return false,
    };
    let mut votes: Vec<PollVote> = Vec::new();
    for update in updates {
        let Some(key) = update.poll_update_message_key.as_option() else {
            continue;
        };
        let Some(vote_msg) = update.vote.as_option() else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let selected = vote_msg
            .selected_options
            .iter()
            .filter_map(|hash| {
                option_hashes
                    .iter()
                    .find(|(opt_hash, _)| opt_hash.as_slice() == hash.as_slice())
                    .map(|(_, name)| name.clone())
            })
            .collect();
        let ts = update
            .sender_timestamp_ms
            .or(update.server_timestamp_ms)
            .filter(|&ms| ms > 0)
            .and_then(|ms| normalize_secs(ms as u64))
            .unwrap_or(0);
        let voter_name = if who.from_me {
            Some("You".to_owned())
        } else {
            Some(sender_name(core, &who.id, false, ""))
        };
        votes.push(PollVote {
            voter_id: UserId::new(who.id.as_str()),
            voter_name,
            selected,
            timestamp: ts,
        });
    }
    votes.sort_by_key(|vote| vote.timestamp);
    let mut changed = false;
    for vote in votes {
        changed |= kind.apply_poll_vote(vote);
    }
    changed
}

pub(super) fn save_history_scheduled_if_missing(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    entry: &wa::WebMessageInfo,
    message: Option<&wa::Message>,
) -> bool {
    let Some(meta) = whatsapp_rust::wacore::scheduled::ScheduledMessageMetadata::from_history(entry)
    else {
        return false;
    };
    if core
        .checked(
            core.store
                .get_scheduled_by_reveal(meta.reveal_key_id.as_str()),
        )
        .flatten()
        .is_some()
    {
        return false;
    }
    let preview = message
        .and_then(|msg| match convert::classify(msg) {
            Content::Message { kind, .. } => Some(kind.preview()),
            Content::ScheduledEnvelope { .. } => {
                let key = meta.reveal_key.as_ref()?;
                let env = whatsapp_rust::wacore::scheduled::ScheduledMessage::from_message(msg)?;
                let opened = env.open(key).ok()?;
                match convert::classify(&opened) {
                    Content::Message { kind, .. } => Some(kind.preview()),
                    _ => None,
                }
            }
            _ => None,
        })
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "Scheduled message".to_owned());
    let scheduled = crate::domain::ScheduledMessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        preview,
        send_at: meta.scheduled_at as i64,
        reveal_key_id: meta.reveal_key_id.to_string(),
        reveal_key: meta
            .reveal_key
            .as_ref()
            .map(|k| k.as_bytes().to_vec())
            .unwrap_or_default(),
        created_at: entry
            .message_timestamp
            .and_then(normalize_secs)
            .unwrap_or_else(now),
        state: crate::domain::ScheduledState::Scheduled,
        ephemeral_expiration: 0,
    };
    core.checked(core.store.save_scheduled_message(&scheduled))
        .is_some()
}

pub(super) fn apply_existing_history_kept_and_addons(
    core: &Core,
    chat: &ChatId,
    existing_kept: Vec<MessageId>,
    existing_addons: Vec<HistoryExistingAddons>,
    updated_ids: &mut Vec<MessageId>,
    epoch: u64,
) -> Option<()> {
    for id in existing_kept {
        if core.is_fenced(epoch) {
            return None;
        }
        if core.checked(core.store.set_message_kept(chat, &id, true)) == Some(true)
            && !updated_ids.contains(&id)
        {
            updated_ids.push(id);
        }
    }
    if !existing_addons.is_empty() {
        let own = core.own();
        let addon_author_of = |from_me: bool, participant: Option<&str>| {
            history_author_of(core, &own, chat, from_me, participant)
        };
        for addon in existing_addons {
            if core.is_fenced(epoch) {
                return None;
            }
            let Some(mut latest) = core.get_message(chat, &addon.id) else {
                continue;
            };
            if latest.deleted || latest.kind == MessageKind::Unavailable {
                continue;
            }
            let mut changed =
                apply_history_poll_updates(core, &mut latest.kind, &addon.poll_updates, &addon_author_of);
            changed |= apply_history_event_responses(
                core,
                &mut latest.kind,
                &addon.event_responses,
                &addon_author_of,
            );
            if changed
                && core.checked(core.store.update_message_kind(chat, &addon.id, &latest.kind))
                    == Some(true)
                && !updated_ids.contains(&addon.id)
            {
                updated_ids.push(addon.id);
            }
        }
    }
    Some(())
}

pub(super) fn prepare_comment(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    author: &Author,
    parent: &str,
    ts: i64,
) -> Option<CommentItem> {
    let Content::Message { kind, .. } = convert::classify(&inbound.message) else {
        return None;
    };
    let text = match &kind {
        MessageKind::Text(body) => body.trim().to_owned(),
        _ => kind.searchable_text().unwrap_or_else(|| kind.preview()),
    };
    if text.trim().is_empty() {
        return None;
    }
    let comment_id = MessageId::new(inbound.info.id.as_str());
    if core.checked(core.store.has_expired_message_tombstone(chat, &comment_id)) == Some(true) {
        return None;
    }
    let ephemeral_expiration = Some(ephemeral_expiration_of(&inbound.message))
        .filter(|&secs| secs > 0)
        .or(inbound.ephemeral_expiration)
        .unwrap_or(0);
    if is_ephemeral_expired(core, ephemeral_expiration, 0, ts) {
        return None;
    }
    let recovered = inbound.info.unavailable_request_id.is_some();
    if dropped_by_history_cutoff(core, chat, ts, inbound.info.is_offline, recovered) {
        return None;
    }
    let name = sender_name(core, &author.id, author.from_me, inbound.info.push_name.as_str());
    Some(CommentItem {
        id: comment_id,
        chat_id: chat.clone(),
        parent_message_id: MessageId::new(parent),
        sender_id: UserId::new(author.id.as_str()),
        sender_name: name,
        outgoing: author.from_me,
        timestamp: ts,
        text,
        ephemeral_expiration,
        ephemeral_start: if ephemeral_expiration > 0 { ts } else { 0 },
    })
}

pub(super) fn apply_history_event_responses(
    core: &Core,
    kind: &mut MessageKind,
    responses: &[wa::EventResponse],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) -> bool {
    if responses.is_empty() || !matches!(kind, MessageKind::Event { .. }) {
        return false;
    }
    let mut rsvps: Vec<EventRsvp> = Vec::new();
    for response in responses {
        let Some(key) = response.event_response_message_key.as_option() else {
            continue;
        };
        let Some(payload) = response.event_response_message.as_option() else {
            continue;
        };
        let Some(status) = payload.response.and_then(event_rsvp_status_of) else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let ts = payload
            .timestamp_ms
            .or(response.timestamp_ms)
            .filter(|&ms| ms > 0)
            .and_then(|ms| normalize_secs(ms as u64))
            .unwrap_or(0);
        let user_name = if who.from_me {
            Some("You".to_owned())
        } else {
            Some(sender_name(core, &who.id, false, ""))
        };
        rsvps.push(EventRsvp {
            user_id: UserId::new(who.id.as_str()),
            user_name,
            status,
            extra_guests: payload.extra_guest_count.unwrap_or(0).max(0) as u32,
            timestamp: ts,
        });
    }
    rsvps.sort_by_key(|rsvp| rsvp.timestamp);
    let mut changed = false;
    for rsvp in rsvps {
        changed |= kind.apply_event_rsvp(rsvp);
    }
    changed
}
