use super::*;

pub struct Author {
    pub id: String,
    pub from_me: bool,
}

impl Author {
    pub fn matches_sender(&self, core: &Core, outgoing: bool, sender_id: &str) -> bool {
        if self.from_me {
            outgoing
        } else {
            !outgoing && core.canonical_str(sender_id) == self.id
        }
    }

    pub fn wrote(&self, core: &Core, target: &MessageItem) -> bool {
        self.matches_sender(core, target.outgoing, target.sender_id.as_str())
    }
}

pub const EVERYONE_TOKENS: [&str; 2] = ["all", "everyone"];

pub fn mentions(core: &Core, message: &wa::Message, body: &str) -> Vec<Mention> {
    let (jids, everyone) = convert::mentioned(message);
    let mut out: Vec<Mention> = jids
        .iter()
        .filter_map(|raw| jid::parse(raw))
        .filter(|address| !address.user.is_empty())
        .map(|address| Mention {
            token: address.user.to_string(),
            user: Some(UserId::new(core.canonical(&address, None))),
            wire: Some(address.to_non_ad_string()),
        })
        .collect();
    if everyone {
        out.extend(
            EVERYONE_TOKENS
                .iter()
                .filter(|token| body.contains(&format!("@{token}")))
                .map(|token| Mention::everyone(token)),
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn item(
    core: &Core,
    chat: &ChatId,
    id: MessageId,
    sender: (&str, &str),
    outgoing: bool,
    timestamp: i64,
    kind: MessageKind,
    message: Option<&wa::Message>,
    view_once: bool,
) -> MessageItem {
    let mentions = message
        .map(|m| mentions(core, m, &kind.preview()))
        .unwrap_or_default();
    let mut item = MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(sender.0),
        sender_name: sender.1.to_owned(),
        outgoing,
        timestamp,
        seq: 0,
        kind,
        reply_to: message.and_then(|m| quoted(core, chat, m)),
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Pending
        },
        edited: false,
        deleted: false,
        starred: false,
        forwarded: message.is_some_and(convert::is_forwarded),
        mentions,
        view_once,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: message.map(ephemeral_expiration_of).unwrap_or(0),
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    if let MessageKind::Location {
        live: true,
        live_updated_at,
        ..
    } = &mut item.kind
        && live_updated_at.is_none()
    {
        *live_updated_at = Some(timestamp);
    }
    if !view_once
        && let Some(bytes) = message.and_then(convert::thumbnail)
    {
        core.save_thumbnail(&mut item, bytes);
    }
    if let Some(parsed) = message.and_then(convert::link_preview) {
        item.link_preview = Some(parsed.preview);
        if !view_once
            && let Some(bytes) = parsed.thumbnail
        {
            core.save_link_preview_thumbnail(&mut item, &bytes);
        }
    }
    item
}

pub fn sender_name(core: &Core, user: &str, from_me: bool, push_name: &str) -> String {
    if from_me {
        return "You".to_owned();
    }
    let canonical = core.canonical_str(user);
    core.contact(&canonical)
        .or_else(|| core.contact(user))
        .and_then(|c| c.name)
        .or_else(|| (!push_name.is_empty()).then(|| push_name.to_owned()))
        .unwrap_or_else(|| core.name_of(user))
}

pub fn resolve_inbound_timestamp(inbound: &InboundMessage) -> (i64, bool, bool) {
    let info = &inbound.info;
    let recovered = info.unavailable_request_id.is_some();
    let raw_ts = if recovered {
        info.server_timestamp_us
            .map(|us| us / 1_000_000)
            .filter(|&secs| secs > 0)
            .unwrap_or_else(|| info.timestamp.as_secs())
    } else {
        info.timestamp.as_secs()
    };
    let ts = normalize_secs(raw_ts.max(0) as u64).unwrap_or(raw_ts);
    let recent_recovered = recovered && (now() - ts).abs() <= 86_400;
    (ts, recovered, recent_recovered)
}

pub(super) fn save_message_secret_if_allowed(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    author: &Author,
    secret: &[u8],
) {
    let _guard = super::core::lock(&core.writes);
    let chat = core.resolve_merged(chat);
    let allow = match core.checked(core.store.get_message(&chat, id)) {
        Some(None) => true,
        Some(Some(existing)) => {
            (existing.kind == MessageKind::Unavailable
                && can_replace_placeholder(core, &chat, &existing, author))
                || author.wrote(core, &existing)
        }
        None => false,
    };
    if allow {
        let _ = core.checked(core.store.set_message_secret(&chat, id, secret));
    }
}

pub(super) fn sanitize_synced_outgoing_view_once(item: &mut MessageItem) {
    if item.outgoing && item.view_once {
        sanitize_opened_view_once(item);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ingest_new_message(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    id: MessageId,
    author: &Author,
    kind: MessageKind,
    view_once: bool,
    ts: i64,
    recovered: bool,
    recent_recovered: bool,
    mode: IngestMode,
    epoch: u64,
) -> Option<Signal> {
    if core.is_fenced(epoch) {
        return None;
    }
    let info = &inbound.info;
    let source = &info.source;
    let group = source.chat.is_group();
    let from_me = author.from_me;
    let chat = core.resolve_merged(chat);
    if core.checked(core.store.is_message_deleted_tombstone(&chat, &id)) == Some(true)
        || core.checked(core.store.has_expired_message_tombstone(&chat, &id)) == Some(true)
    {
        return None;
    }
    let eph = Some(ephemeral_expiration_of(&inbound.message))
        .filter(|&secs| secs > 0)
        .or(inbound.ephemeral_expiration)
        .unwrap_or(0);
    if is_ephemeral_expired(core, eph, 0, ts) {
        return None;
    }
    let existing = core.checked(core.store.get_message(&chat, &id))?;
    if existing.is_none() && dropped_by_history_cutoff(core, &chat, ts, info.is_offline, recovered) {
        return None;
    }
    if let Some(existing) = existing
        .as_ref()
        .filter(|m| m.kind == MessageKind::Unavailable)
        && !can_replace_placeholder(core, &chat, existing, author)
    {
        return None;
    }
    let placeholder_ts = existing
        .as_ref()
        .filter(|m| m.kind == MessageKind::Unavailable)
        .map(|m| m.timestamp);
    let replacing_placeholder = placeholder_ts.is_some();
    if let Some(existing) = existing.as_ref().filter(|_| !replacing_placeholder) {
        if let (
            MessageKind::Location { live: true, .. },
            MessageKind::Location {
                latitude,
                longitude,
                name,
                address,
                live: true,
                ..
            },
        ) = (&existing.kind, &kind)
            && crate::domain::Coordinates::new(*latitude, *longitude).is_some()
        {
            let (updated_chat, updated_ok) = {
                let _guard = super::core::lock(&core.writes);
                if core.is_fenced(epoch) {
                    return None;
                }
                let chat = core.resolve_merged(&chat);
                let Some(Some(latest)) = core.checked(core.store.get_message(&chat, &id)) else {
                    return None;
                };
                if latest.kind == MessageKind::Unavailable || !author.wrote(core, &latest) {
                    return None;
                }
                let mut updated = latest.kind;
                let ok = if let MessageKind::Location {
                    latitude: lat,
                    longitude: lng,
                    name: existing_name,
                    address: existing_address,
                    live: true,
                    live_ended,
                    live_updated_at,
                    ..
                } = &mut updated
                {
                    if live_updated_at.is_some_and(|prev| ts < prev)
                        || (*live_ended
                            && (ts <= 0 || live_updated_at.is_some_and(|prev| ts <= prev)))
                    {
                        false
                    } else {
                        *lat = *latitude;
                        *lng = *longitude;
                        if name.is_some() {
                            *existing_name = name.clone();
                        }
                        if address.is_some() {
                            *existing_address = address.clone();
                        }
                        *live_ended = false;
                        *live_updated_at = Some(ts);
                        core.checked(core.store.update_message_kind(&chat, &id, &updated))
                            == Some(true)
                    }
                } else {
                    false
                };
                (chat, ok)
            };
            if updated_ok {
                core.emit_message(&updated_chat, &id);
            }
        } else {
            let correction_in_range = existing.timestamp <= 0
                || (ts - existing.timestamp).abs() <= MAX_SERVER_TIMESTAMP_CORRECTION_SECS;
            if from_me
                && !recovered
                && ts > 0
                && existing.timestamp != ts
                && correction_in_range
                && !core.is_fenced(epoch)
                && core.checked(core.store.set_message_timestamp(&chat, &id, ts)) == Some(true)
            {
                core.emit_message_and_preview(&chat, &id);
            }
        }
        if core.is_fenced(epoch) {
            return None;
        }
        apply_pending_mutations(core, &chat, &id);
        if !from_me
            && author.wrote(core, existing)
            && (group
                || matches!(
                    &existing.kind,
                    MessageKind::Poll { .. }
                        | MessageKind::Event { .. }
                        | MessageKind::GroupInvite { .. }
                ))
            && core
                .checked(core.store.get_wire_sender(&chat, &id))
                .flatten()
                .is_none()
        {
            core.remember_wire_sender(&chat, &id, &source.sender);
        }
        return None;
    }

    let ts = placeholder_ts.map_or(ts, |old| placeholder_timestamp(old, ts));
    if core.is_fenced(epoch) {
        return None;
    }
    if from_me && ts > 0 {
        core.record_read_inclusive(&chat, ts);
        core.checked(core.store.mark_incoming_read_up_to(&chat, ts));
    }
    let watermarked = !from_me && core.is_read_at(&chat, ts);
    let name = sender_name(core, &author.id, from_me, info.push_name.as_str());
    let mut new = item(
        core,
        &chat,
        id,
        (&author.id, &name),
        from_me,
        ts,
        kind,
        Some(&inbound.message),
        view_once,
    );
    if new.ephemeral_expiration == 0 {
        new.ephemeral_expiration = inbound.ephemeral_expiration.unwrap_or(0);
    }
    sanitize_synced_outgoing_view_once(&mut new);
    let scrubbed_vo = new.outgoing && new.view_once;
    let raw_bytes = (!scrubbed_vo).then(|| sanitize_raw_proto_for_ingest(inbound.message.get_base_message().encode_to_vec()));
    {
        let _guard = super::core::lock(&core.writes);
        if core.is_fenced(epoch) {
            return None;
        }
    }
    let (new, summary) =
        core.insert_message_with_chat(new, raw_bytes.as_deref(), false, |summary, saved| {
            if from_me {
                if saved.timestamp >= summary.last_message_ts {
                    set_last(summary, saved);
                    summary.unread_count = 0;
                } else if summary.unread_count > 0 {
                    let remaining = core
                        .checked(
                            core.store
                                .count_unread_incoming_after(&saved.chat_id, saved.timestamp),
                        )
                        .unwrap_or(summary.unread_count);
                    summary.unread_count = summary.unread_count.min(remaining);
                }
            } else {
                let already_read = watermarked;
                if already_read {
                    saved.receipt = ReceiptState::Read;
                }
                if saved.timestamp >= summary.last_message_ts {
                    set_last(summary, saved);
                }
                if !replacing_placeholder && (!recovered || recent_recovered) {
                    if !already_read {
                        summary.unread_count = summary.unread_count.saturating_add(1);
                    }
                    if summary.archived && !core.settings().keep_chats_archived {
                        summary.archived = false;
                    }
                }
            }
        })?;
    if core.is_fenced(epoch) {
        return None;
    }
    if replacing_placeholder {
        core.refresh_preview(&new.chat_id);
    }
    if !scrubbed_vo
        && let Some(hash) = actions::media_file_sha256(&inbound.message)
    {
        let _ = core.checked(core.store.set_media_sha256(&chat, &new.id, hash));
    }
    apply_pending_mutations(core, &new.chat_id, &new.id);
    let chat = new.chat_id.clone();
    if !from_me
        && (group
            || matches!(
                &new.kind,
                MessageKind::Poll { .. }
                    | MessageKind::Event { .. }
                    | MessageKind::GroupInvite { .. }
            ))
    {
        core.remember_wire_sender(&chat, &new.id, &source.sender);
    }
    core.stopped_typing(&chat, &new.sender_id);
    if from_me {
        return None;
    }
    if mode == IngestMode::PersistForCommit && (!recovered || recent_recovered) {
        core.record_committed_message(chat.clone(), new.id.clone());
        return None;
    }
    if mode != IngestMode::Live || (recovered && !recent_recovered) {
        return None;
    }
    match core.get_message(&chat, &new.id) {
        Some(updated) if updated.deleted => None,
        Some(updated) => announce_new(core, &summary, &updated, &name),
        None => announce_new(core, &summary, &new, &name),
    }
}

pub fn resolve_origin(core: &Core, info: &MessageInfo) -> Option<(ChatId, Author)> {
    let source = &info.source;
    if source.chat.is_broadcast_list() {
        let own = core.own();
        if source.is_from_me {
            let recipient = source
                .recipient_alt
                .as_ref()
                .filter(|alt| jid::is_chat(alt) && !alt.is_group())?;
            let chat = ChatId::new(core.canonical(recipient, None));
            let sender = if !own.id().is_empty() {
                own.id()
            } else {
                core.canonical(&source.sender, source.sender_alt.as_ref())
            };
            return Some((
                chat,
                Author {
                    id: sender,
                    from_me: true,
                },
            ));
        }
        if let Some(alt) = &source.sender_alt {
            core.learn(&source.sender, alt);
        }
        let sender = core.canonical(&source.sender, source.sender_alt.as_ref());
        let chat = ChatId::new(sender.clone());
        core.update_contact(&sender, None, Some(info.push_name.as_str()));
        return Some((
            chat,
            Author {
                id: sender,
                from_me: false,
            },
        ));
    }
    if !jid::is_chat(&source.chat) {
        return None;
    }
    let group = source.chat.is_group();
    let from_me = source.is_from_me;
    let chat_alt = if group {
        None
    } else if from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    if let Some(alt) = chat_alt {
        core.learn(&source.chat, alt);
    }
    if let Some(alt) = &source.sender_alt {
        core.learn(&source.sender, alt);
    }
    let chat = ChatId::new(core.canonical(&source.chat, chat_alt));
    let own = core.own();
    let sender = if from_me && !own.id().is_empty() {
        own.id()
    } else {
        core.canonical(&source.sender, source.sender_alt.as_ref())
    };
    if !from_me {
        core.update_contact(&sender, None, Some(info.push_name.as_str()));
    }
    Some((
        chat,
        Author {
            id: sender,
            from_me,
        },
    ))
}

pub fn message(core: &Core, inbound: &InboundMessage, live: bool) -> Option<Signal> {
    let mode = if live {
        IngestMode::Live
    } else {
        IngestMode::Silent
    };
    message_with_mode(core, inbound, mode)
}

pub fn message_with_mode(
    core: &Core,
    inbound: &InboundMessage,
    mode: IngestMode,
) -> Option<Signal> {
    message_with_mode_at(core, inbound, mode, core.wipe_epoch())
}

pub(super) fn message_with_mode_at(
    core: &Core,
    inbound: &InboundMessage,
    mode: IngestMode,
    epoch: u64,
) -> Option<Signal> {
    if core.is_fenced(epoch) {
        return None;
    }
    let info = &inbound.info;
    let source = &info.source;
    if source.chat.is_status_broadcast() {
        status_message(core, inbound);
        return None;
    }
    if source.chat.is_newsletter() {
        ingest_channel_post(core, inbound, mode == IngestMode::Live);
        return None;
    }
    if !jid::is_chat(&source.chat) && !source.chat.is_broadcast_list() {
        return None;
    }
    let group = source.chat.is_group();

    let (chat, author) = resolve_origin(core, info)?;
    let chat = core.resolve_merged(&chat);
    let id = MessageId::new(info.id.as_str());
    let (ts, recovered, recent_recovered) = resolve_inbound_timestamp(inbound);
    let effective_live = mode == IngestMode::Live && (!recovered || recent_recovered);
    let wire = source.sender.to_non_ad_string();
    if core.is_fenced(epoch) {
        return None;
    }
    if let Some(target) = inbound.comment_target.as_deref()
        && let Some(parent) = target.id.as_deref().filter(|id| !id.is_empty())
    {
        ingest_comment_at(core, inbound, &chat, &author, parent, ts, epoch);
        return None;
    }
    if let Some(secret) = convert::message_secret(&inbound.message) {
        save_message_secret_if_allowed(core, &chat, &id, &author, &secret);
    }

    match convert::classify(&inbound.message) {
        Content::Message { kind, view_once } => ingest_new_message(
            core,
            inbound,
            &chat,
            id,
            &author,
            kind,
            view_once,
            ts,
            recovered,
            recent_recovered,
            mode,
            epoch,
        ),
        Content::Edit { target, body, .. } => {
            let edited_mentions = inbound
                .message
                .get_base_message()
                .protocol_message
                .as_option()
                .and_then(|proto| proto.edited_message.as_option())
                .map(|edited| mentions(core, edited, &body));
            edit_with_mentions(core, &chat, &MessageId::new(target), &author, &body, edited_mentions.as_deref(), ts, MutationSource::Live);
            None
        }
        Content::EventEdit { target, kind } => {
            event_edit(core, &chat, &MessageId::new(target), &author, kind, ts);
            None
        }
        Content::ScheduledEnvelope { reveal_key_id } => {
            scheduled_envelope(core, inbound, &chat, id, &author, ts, reveal_key_id, mode, epoch)
        }
        Content::Revoke { target } => {
            let admin = group && info.edit == EditAttribute::AdminRevoke;
            revoke_with_source(core, &chat, &MessageId::new(target), &author, admin, ts, MutationSource::Live);
            None
        }
        Content::Reaction { target, emoji } => {
            let target_id = MessageId::new(target);
            let target_chat = core.resolve_merged(&chat);
            let sender_id = UserId::new(author.id.as_str());
            let should_record = mode == IngestMode::PersistForCommit
                && !author.from_me
                && !emoji.is_empty()
                && (!recovered || recent_recovered)
                && core
                    .get_message(&target_chat, &target_id)
                    .is_some_and(|original| {
                        original.outgoing
                            && !original.deleted
                            && !original
                                .reactions
                                .iter()
                                .any(|r| r.sender_id == sender_id && r.emoji == emoji)
                    });
            let reactor_name =
                should_record.then(|| sender_name(core, &author.id, author.from_me, ""));
            let emoji_for_commit = should_record.then(|| emoji.clone());
            react(core, &chat, &target_id, &author, emoji, ts, effective_live);
            if let (Some(reactor_name), Some(emoji)) = (reactor_name, emoji_for_commit) {
                core.record_committed_reaction(target_chat, target_id, reactor_name, emoji);
            }
            None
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
                &wire,
                &enc_payload,
                &enc_iv,
                ts,
            );
            None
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
                &wire,
                &enc_payload,
                &enc_iv,
                ts,
            );
            None
        }
        Content::Pin {
            target,
            pin,
            duration_secs,
        } => {
            apply_pin_event_for(
                core,
                &chat,
                &MessageId::new(target),
                pin,
                duration_secs,
                ts,
                group,
                &author,
            );
            None
        }
        Content::Keep { target, keep } => {
            keep_changed_at(core, &chat, &MessageId::new(target), keep, group, &author, ts);
            None
        }
        Content::EphemeralSetting { duration_secs } => {
            if !group && matches!(duration_secs, 0 | 86_400 | 604_800 | 7_776_000) {
                core.set_chat_ephemeral(&chat, duration_secs);
            }
            None
        }
        Content::LiveLocationUpdate {
            target,
            latitude,
            longitude,
        } => {
            if crate::domain::Coordinates::new(latitude, longitude).is_some() {
                live_location_update(core, &chat, &MessageId::new(target), &author, latitude, longitude, ts);
            }
            None
        }
        Content::LiveLocationEnded { target } => {
            live_location_ended_at(core, &chat, &MessageId::new(target), &author, ts);
            None
        }
        Content::Ignore => None,
    }
}

#[cfg(test)]
pub fn ingest_comment(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    author: &Author,
    parent: &str,
    ts: i64,
) {
    ingest_comment_at(core, inbound, chat, author, parent, ts, core.wipe_epoch());
}

pub(super) fn ingest_comment_at(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    author: &Author,
    parent: &str,
    ts: i64,
    epoch: u64,
) {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Content::Message { kind, .. } = convert::classify(&inbound.message) else {
        return;
    };
    let text = match &kind {
        MessageKind::Text(body) => body.trim().to_owned(),
        _ => kind.searchable_text().unwrap_or_else(|| kind.preview()),
    };
    if text.trim().is_empty() {
        return;
    }
    let parent_message_id = MessageId::new(parent);
    let comment_id = MessageId::new(inbound.info.id.as_str());
    let name = sender_name(core, &author.id, author.from_me, inbound.info.push_name.as_str());
    let ephemeral_expiration = ephemeral_expiration_of(&inbound.message);
    let comment = CommentItem {
        id: comment_id.clone(),
        chat_id: chat.clone(),
        parent_message_id: parent_message_id.clone(),
        sender_id: UserId::new(author.id.as_str()),
        sender_name: name,
        outgoing: author.from_me,
        timestamp: ts,
        text,
        ephemeral_expiration,
        ephemeral_start: if ephemeral_expiration > 0 { ts } else { 0 },
    };
    let saved = {
        let _guard = super::core::lock(&core.writes);
        if core.is_fenced(epoch) {
            return;
        }
        core.upsert_comment(comment)
    };
    if saved {
        if ephemeral_expiration > 0 {
            core.wake_expiry();
        }
        apply_pending_mutations(core, chat, &comment_id);
        if core
            .checked(core.store.get_community_comment(chat, &comment_id))
            .flatten()
            .is_some()
        {
            emit_comments_updated(core, chat, &parent_message_id);
        }
    }
}

pub(super) fn emit_comments_updated(core: &Core, chat: &ChatId, parent_message_id: &MessageId) {
    core.emit(BackendEvent::MessageCommentsLoaded {
        chat: chat.clone(),
        parent_message_id: parent_message_id.clone(),
        comments: core.comments(chat, parent_message_id),
    });
    core.emit(BackendEvent::CommentCountsUpdated {
        chat: chat.clone(),
        counts: core.comment_counts(chat),
    });
}
