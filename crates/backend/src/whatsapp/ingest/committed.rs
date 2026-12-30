use super::*;
use crate::whatsapp::notifications;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngestMode {
    Live,
    PersistForCommit,
    Silent,
}

pub fn announce_new(
    core: &Core,
    summary: &ChatSummary,
    new: &MessageItem,
    name: &str,
) -> Option<Signal> {
    let settings = core.settings();
    if let Some(payload) = notifications::message_payload(
        core,
        summary,
        new,
        name,
        core.effective_now(),
    ) {
        core.emit(BackendEvent::Notify(payload));
    }
    (!new.view_once && settings.should_auto_download(&new.kind))
        .then(|| Signal::AutoDownload(new.chat_id.clone(), new.id.clone()))
}

pub fn persist_batch(core: &Core, batch: &[InboundMessage]) -> bool {
    let epoch = core.wipe_epoch();
    for inbound in batch {
        if core.is_fenced(epoch) {
            return false;
        }
        let _ = message_with_mode_at(core, inbound, IngestMode::PersistForCommit, epoch);
    }
    !core.is_fenced(epoch)
}

pub fn drain_committed(core: &Core, batch: &[InboundMessage]) {
    for inbound in batch {
        let Some((chat, _)) = resolve_origin(core, &inbound.info) else {
            continue;
        };
        let chat = core.resolve_merged(&chat);
        match convert::classify(&inbound.message) {
            Content::Message { .. } | Content::ScheduledEnvelope { .. } => {
                let id = MessageId::new(inbound.info.id.as_str());
                let _ = core.take_committed_message(&chat, &id);
            }
            Content::Reaction { target, .. } => {
                let target_id = MessageId::new(target);
                let _ = core.take_committed_reactions(&chat, &target_id);
            }
            _ => {}
        }
    }
}

pub fn announce_committed(core: &Core, batch: &[InboundMessage]) -> Vec<Signal> {
    let mut signals = Vec::new();
    for inbound in batch {
        if inbound.info.source.is_from_me {
            continue;
        }
        let (_, recovered, recent_recovered) = resolve_inbound_timestamp(inbound);
        let Some((chat, _)) = resolve_origin(core, &inbound.info) else {
            continue;
        };
        let chat = core.resolve_merged(&chat);
        match convert::classify(&inbound.message) {
            Content::Message { .. } | Content::ScheduledEnvelope { .. } => {
                let id = MessageId::new(inbound.info.id.as_str());
                if !core.take_committed_message(&chat, &id) {
                    continue;
                }
                if recovered && !recent_recovered {
                    continue;
                }
                let (Some(stored), Some(summary)) =
                    (core.get_message(&chat, &id), core.get_chat(&chat))
                else {
                    continue;
                };
                if stored.deleted || stored.kind == MessageKind::Unavailable {
                    continue;
                }
                let name = stored.sender_name.clone();
                signals.extend(announce_new(core, &summary, &stored, &name));
            }
            Content::Reaction { target, .. } => {
                let target_id = MessageId::new(target);
                let reactions = core.take_committed_reactions(&chat, &target_id);
                if reactions.is_empty() || (recovered && !recent_recovered) {
                    continue;
                }
                let (Some(target_msg), Some(summary)) =
                    (core.get_message(&chat, &target_id), core.get_chat(&chat))
                else {
                    continue;
                };
                if target_msg.deleted {
                    continue;
                }
                let moment = core.effective_now();
                for (reactor_name, emoji) in reactions {
                    if let Some(payload) = notifications::reaction_payload(
                        core,
                        &summary,
                        &target_msg,
                        &reactor_name,
                        &emoji,
                        moment,
                    ) {
                        core.emit(BackendEvent::Notify(payload));
                    }
                }
            }
            _ => {}
        }
    }
    signals
}

const MAX_PIN_DURATION_SECS: u32 = 30 * 86_400;

#[cfg(test)]
pub fn apply_pin_event(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    pin: bool,
    duration_secs: u32,
    ts: i64,
) {
    apply_pin_event_checked(core, chat, target, pin, duration_secs, ts, false, None);
}

#[allow(clippy::too_many_arguments)]
pub fn apply_pin_event_for(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    pin: bool,
    duration_secs: u32,
    ts: i64,
    group: bool,
    author: &Author,
) {
    apply_pin_event_checked(
        core,
        chat,
        target,
        pin,
        duration_secs,
        ts,
        group,
        Some(author),
    );
}

#[allow(clippy::too_many_arguments)]
fn apply_pin_event_checked(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    pin: bool,
    duration_secs: u32,
    ts: i64,
    group: bool,
    author: Option<&Author>,
) {
    if group
        && let Some(author) = author
        && let Some(info) = core.get_group(chat)
        && info.locked
        && !(author.from_me || is_group_admin(core, &info, author))
    {
        return;
    }
    if pin {
        let Some(target_msg) = core.get_message(chat, target) else {
            return;
        };
        if target_msg.deleted || target_msg.view_once {
            return;
        }
        if duration_secs > MAX_PIN_DURATION_SECS {
            return;
        }
        let effective_now = core.effective_now();
        let pin_at = if ts > 0 { ts } else { effective_now };
        if duration_secs > 0 && pin_at.saturating_add(i64::from(duration_secs)) <= effective_now {
            return;
        }
        core.pin_chat_message(chat, target, duration_secs, pin_at);
    } else {
        core.unpin_chat_message(chat, target);
    }
}

pub fn undecryptable(core: &Core, event: &UndecryptableMessage) {
    let info = &event.info;
    if event.decrypt_fail_mode == whatsapp_rust::types::events::DecryptFailMode::Hide {
        tracing::debug!(
            message_id = %info.id,
            unavailable = event.is_unavailable,
            unavailable_type = ?event.unavailable_type,
            "ignoring hidden undecryptable message"
        );
        return;
    }
    tracing::warn!(
        message_id = %info.id,
        unavailable = event.is_unavailable,
        unavailable_type = ?event.unavailable_type,
        decrypt_fail_mode = ?event.decrypt_fail_mode,
        "a message could not be decrypted; storing a placeholder until it is resent"
    );
    let Some((chat, author)) = resolve_origin(core, info) else {
        return;
    };
    let chat = core.resolve_merged(&chat);
    let id = MessageId::new(info.id.as_str());
    if core.checked(core.store.has_deleted_message_tombstone(&chat, &id)) == Some(true) {
        return;
    }
    if core
        .checked(core.store.get_message(&chat, &id))
        .flatten()
        .is_some()
    {
        return;
    }
    let raw_ts = info.timestamp.as_secs();
    let ts = normalize_secs(raw_ts.max(0) as u64).unwrap_or(raw_ts);
    let watermarked = !author.from_me && core.is_read_at(&chat, ts);
    let name = sender_name(core, &author.id, author.from_me, info.push_name.as_str());
    let placeholder = item(
        core,
        &chat,
        id,
        (&author.id, &name),
        author.from_me,
        ts,
        MessageKind::Unavailable,
        None,
        event.unavailable_type == UnavailableType::ViewOnce,
    );
    let from_me = author.from_me;
    if let Some((saved, _)) =
        core.insert_message_with_chat(placeholder, None, false, |summary, saved| {
            let already_read = watermarked;
            if !from_me && already_read {
                saved.receipt = ReceiptState::Read;
            }
            if saved.timestamp >= summary.last_message_ts {
                set_last(summary, saved);
            }
            if !from_me && !already_read {
                summary.unread_count = summary.unread_count.saturating_add(1);
            }
        })
        && info.source.chat.is_group()
        && !from_me
    {
        core.remember_wire_sender(&saved.chat_id, &saved.id, &info.source.sender);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scheduled_envelope(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    id: MessageId,
    author: &Author,
    ts: i64,
    reveal_key_id: String,
    mode: IngestMode,
    epoch: u64,
) -> Option<Signal> {
    use whatsapp_rust::wacore::scheduled::{ScheduledMessage, ScheduledRevealKey};
    if core.is_fenced(epoch) {
        return None;
    }
    let chat = core.resolve_merged(chat);
    let maybe_reveal = core.checked(
        core.store
            .get_pending_scheduled_reveal_for_chat(&chat, &reveal_key_id),
    )?;
    if let Some(reveal) = maybe_reveal {
        if reveal
            .chat_id
            .as_ref()
            .is_some_and(|rc| core.resolve_merged(rc) != chat)
        {
            return None;
        }
        let Ok(key_bytes): Result<[u8; 32], _> = reveal.reveal_key.as_slice().try_into() else {
            return None;
        };
        let key = ScheduledRevealKey::from_bytes(key_bytes);
        let env = ScheduledMessage::from_message(&inbound.message)?;
        let Ok(opened) = env.open(&key) else {
            tracing::warn!(
                reveal_key_id = %reveal_key_id,
                "failed to open scheduled message envelope with pending reveal key"
            );
            return None;
        };
        let open_ts = reveal.scheduled_at.filter(|&s| s > 0).unwrap_or(ts);
        let (signal, had_failure) = core.scope_storage_failures(|| {
            ingest_opened_scheduled(
                core,
                inbound,
                &chat,
                id,
                author,
                opened,
                open_ts,
                mode,
                epoch,
            )
        });
        if !had_failure && !core.is_fenced(epoch) {
            let _ = core.checked(
                core.store
                    .delete_pending_scheduled_reveal_for_chat(reveal.chat_id.as_ref(), &reveal_key_id),
            );
        }
        return signal;
    }
    let scheduled_at = inbound
        .scheduled_metadata()
        .map_or(0, |meta| meta.scheduled_at as i64);
    let env = crate::storage::IncomingScheduledEnvelope {
        reveal_key_id,
        chat_id: chat,
        message_id: id,
        sender_id: UserId::new(author.id.as_str()),
        sender_name: sender_name(
            core,
            &author.id,
            author.from_me,
            inbound.info.push_name.as_str(),
        ),
        wire_sender: Some(inbound.info.source.sender.to_non_ad_string()),
        outgoing: author.from_me,
        timestamp: ts,
        scheduled_at,
        raw_proto: inbound.message.encode_to_vec(),
        created_at: now(),
        ephemeral_expiration: inbound
            .ephemeral_expiration
            .filter(|&exp| exp > 0)
            .unwrap_or_else(|| ephemeral_expiration_of(&inbound.message)),
    };
    let _ = core.checked(core.store.save_incoming_scheduled_envelope(&env));
    None
}

pub fn scheduled_revealed(
    core: &Core,
    revealed: &whatsapp_rust::types::events::ScheduledMessageRevealed,
) -> Option<Signal> {
    use std::sync::Arc;
    use whatsapp_rust::types::message::MessageSource;
    use whatsapp_rust::wacore::scheduled::ScheduledMessage;
    let reveal_key_id = revealed.reveal_key_id.as_str();
    let expected_chat = revealed
        .chat
        .as_ref()
        .map(|j| core.resolve_merged(&chat_id(core, j)));
    let env = match expected_chat.as_ref() {
        Some(target_chat) => {
            let Some(env) = core.checked(
                core.store
                    .get_incoming_scheduled_envelope_for_chat(target_chat, reveal_key_id),
            )? else {
                let pending = crate::storage::PendingScheduledReveal {
                    reveal_key_id: reveal_key_id.to_owned(),
                    chat_id: Some(target_chat.clone()),
                    reveal_key: revealed.reveal_key.as_bytes().to_vec(),
                    scheduled_at: revealed.scheduled_at.map(|s| s as i64),
                    created_at: now(),
                };
                let _ = core.checked(core.store.save_pending_scheduled_reveal(&pending));
                return None;
            };
            if core.resolve_merged(&env.chat_id) != *target_chat {
                return None;
            }
            env
        }
        None => {
            let mut envelopes = core.checked(
                core.store
                    .list_incoming_scheduled_envelopes_by_key(reveal_key_id),
            )?;
            if envelopes.is_empty() {
                let pending = crate::storage::PendingScheduledReveal {
                    reveal_key_id: reveal_key_id.to_owned(),
                    chat_id: None,
                    reveal_key: revealed.reveal_key.as_bytes().to_vec(),
                    scheduled_at: revealed.scheduled_at.map(|s| s as i64),
                    created_at: now(),
                };
                let _ = core.checked(core.store.save_pending_scheduled_reveal(&pending));
                return None;
            }
            if envelopes.len() > 1 {
                tracing::warn!(
                    reveal_key_id,
                    count = envelopes.len(),
                    "ambiguous scheduled message reveal without chat"
                );
                return None;
            }
            envelopes.pop().unwrap()
        }
    };
    let env_chat_id = env.chat_id.clone();
    let Ok(proto) = whatsapp_rust::waproto::codec::message_decode(&env.raw_proto) else {
        tracing::warn!(
            reveal_key_id,
            "failed to decode stored scheduled message envelope"
        );
        return None;
    };
    let scheduled = ScheduledMessage::from_message(&proto)?;
    let Ok(opened) = scheduled.open(&revealed.reveal_key) else {
        tracing::warn!(
            reveal_key_id,
            "failed to open stored scheduled message envelope"
        );
        return None;
    };
    let chat = expected_chat.unwrap_or_else(|| core.resolve_merged(&env_chat_id));
    let chat_jid = jid::parse(chat.as_str())?;
    let sender_jid = env
        .wire_sender
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(env.sender_id.as_str()))
        .unwrap_or_else(|| chat_jid.clone());
    let fallback_ts = if env.scheduled_at > 0 {
        env.scheduled_at
    } else {
        env.timestamp
    };
    let ts = revealed
        .scheduled_at
        .map(|s| s as i64)
        .filter(|&s| s > 0)
        .unwrap_or(fallback_ts);
    let info = MessageInfo {
        source: MessageSource {
            chat: chat_jid,
            sender: sender_jid,
            is_from_me: env.outgoing,
            is_group: chat.as_str().ends_with("@g.us"),
            ..MessageSource::default()
        },
        id: env.message_id.0.clone().into(),
        push_name: env.sender_name.into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(if ts > 0 { ts } else { now() }),
        ..MessageInfo::default()
    };
    let proto_expiration = ephemeral_expiration_of(&proto);
    let envelope_expiration = if proto_expiration > 0 {
        proto_expiration
    } else {
        env.ephemeral_expiration
    };
    let inbound = InboundMessage::builder()
        .message(Arc::new(opened))
        .info(Arc::new(info))
        .maybe_ephemeral_expiration((envelope_expiration > 0).then_some(envelope_expiration))
        .build();
    let author = Author {
        id: core.canonical_str(env.sender_id.as_str()),
        from_me: env.outgoing,
    };
    let epoch = core.wipe_epoch();
    let (signal, had_failure) = core.scope_storage_failures(|| {
        ingest_opened_scheduled(
            core,
            &inbound,
            &chat,
            env.message_id,
            &author,
            (*inbound.message).clone(),
            ts,
            IngestMode::Live,
            epoch,
        )
    });
    if !had_failure && !core.is_fenced(epoch) {
        let _ = core.checked(
            core.store
                .delete_incoming_scheduled_envelope_for_chat(&env_chat_id, reveal_key_id),
        );
    }
    signal
}

#[allow(clippy::too_many_arguments)]
fn ingest_opened_scheduled(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    id: MessageId,
    author: &Author,
    opened: wa::Message,
    ts: i64,
    mode: IngestMode,
    epoch: u64,
) -> Option<Signal> {
    use std::sync::Arc;
    if core.is_fenced(epoch) {
        return None;
    }
    let mut info = (*inbound.info).clone();
    if ts > 0 {
        info.timestamp = whatsapp_rust::time::from_secs_or_now(ts);
    }
    let envelope_expiration = inbound
        .ephemeral_expiration
        .filter(|&exp| exp > 0)
        .or_else(|| {
            let exp = ephemeral_expiration_of(&inbound.message);
            (exp > 0).then_some(exp)
        });
    let opened_inbound = InboundMessage::builder()
        .message(Arc::new(opened))
        .info(Arc::new(info))
        .maybe_ephemeral_expiration(envelope_expiration)
        .build();
    if let Some(secret) = convert::message_secret(&opened_inbound.message) {
        save_message_secret_if_allowed(core, chat, &id, author, &secret);
    }
    match convert::classify(&opened_inbound.message) {
        Content::Message { kind, view_once } => ingest_new_message(
            core,
            &opened_inbound,
            chat,
            id,
            author,
            kind,
            view_once,
            ts,
            false,
            false,
            mode,
            epoch,
        ),
        _ => None,
    }
}
