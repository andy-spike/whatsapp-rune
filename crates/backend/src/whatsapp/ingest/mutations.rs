use super::*;
use crate::whatsapp::notifications;

pub fn stage_pending_mutation(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    ts: i64,
    kind: PendingMutationKind,
) {
    let _ = core.checked(core.store.save_pending_mutation(&PendingMutation {
        chat_id: chat.clone(),
        target_id: target.clone(),
        author_id: UserId::new(author.id.as_str()),
        from_me: author.from_me,
        timestamp: ts,
        kind,
    }));
}

pub fn apply_pending_mutations(core: &Core, chat: &ChatId, target: &MessageId) {
    let Some(mutations) = core.checked(core.store.take_pending_mutations(chat, target)) else {
        return;
    };
    for mutation in mutations {
        let author = Author {
            id: core.canonical_str(mutation.author_id.as_str()),
            from_me: mutation.from_me,
        };
        match mutation.kind {
            PendingMutationKind::Edit { body } => {
                edit(core, chat, target, &author, &body, mutation.timestamp);
            }
            PendingMutationKind::Revoke { admin } => {
                revoke(core, chat, target, &author, admin, mutation.timestamp);
            }
            PendingMutationKind::React { emoji } => {
                react(core, chat, target, &author, emoji, mutation.timestamp, false);
            }
            PendingMutationKind::PollVote {
                enc_payload,
                enc_iv,
                voter_wire,
            } => {
                poll_vote(
                    core,
                    chat,
                    target,
                    &author,
                    &voter_wire,
                    &enc_payload,
                    &enc_iv,
                    mutation.timestamp,
                );
            }
            PendingMutationKind::EventResponse {
                enc_payload,
                enc_iv,
                responder_wire,
            } => {
                event_response(
                    core,
                    chat,
                    target,
                    &author,
                    &responder_wire,
                    &enc_payload,
                    &enc_iv,
                    mutation.timestamp,
                );
            }
            PendingMutationKind::Receipt { receipt, played } => {
                let _ = apply_peer_receipt(
                    core,
                    chat,
                    std::slice::from_ref(target),
                    &UserId::new(author.id.as_str()),
                    receipt,
                    played,
                    mutation.timestamp,
                    chat.as_str().ends_with("@g.us"),
                );
            }
            PendingMutationKind::ReadSelf => replay_read_self(core, chat, target),
        }
    }
}

fn replay_read_self(core: &Core, chat: &ChatId, target: &MessageId) {
    let message = core.get_message(chat, target);
    core.checked(core.store.update_receipt(chat, target, ReceiptState::Read));
    let Some(message) = message else {
        return;
    };
    if message.timestamp <= 0 {
        return;
    }
    core.record_read_inclusive(chat, message.timestamp);
    core.checked(core.store.mark_incoming_read_up_to(chat, message.timestamp));
    let remaining = core
        .checked(
            core.store
                .count_unread_incoming_after(chat, message.timestamp),
        )
        .unwrap_or(0);
    core.update_chat(chat, |summary| {
        if remaining < summary.unread_count {
            summary.unread_count = remaining;
            true
        } else {
            false
        }
    });
}

pub fn edit(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, body: &str, ts: i64) {
    let Some(original) = core.get_message(chat, target) else {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Edit {
                body: body.to_owned(),
            },
        );
        return;
    };
    if original.kind == MessageKind::Unavailable {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Edit {
                body: body.to_owned(),
            },
        );
        return;
    }
    if original.deleted || !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.update_body(chat, target, body)) == Some(true) {
        let updated_raw = match &original.kind {
            MessageKind::Text(_) => Some(wa::Message::text(body)),
            MessageKind::Image { .. } | MessageKind::Video { .. } => {
                super::outgoing::raw_message(core, chat, target)
                    .and_then(|raw| raw.media_with_caption(body))
            }
            _ => None,
        };
        if let Some(updated_raw) = updated_raw {
            let _ = core.checked(core.store.set_raw_message(
                chat,
                target,
                &updated_raw.encode_to_vec(),
            ));
        }
        core.emit_message_and_preview(chat, target);
    }
}

pub fn revoke(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
) {
    let Some(original) = core.get_message(chat, target) else {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Revoke { admin },
        );
        return;
    };
    if !admin && !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.mark_deleted(chat, target)) == Some(true) {
        core.emit_message_and_preview(chat, target);
    }
}

pub fn pin_changed(core: &Core, chat: &ChatId, target: &MessageId, pin: bool, duration_secs: u32) {
    if pin {
        core.pin_chat_message(chat, target, duration_secs, now());
    } else {
        core.unpin_chat_message(chat, target);
    }
}

pub fn keep_changed(core: &Core, chat: &ChatId, target: &MessageId, keep: bool) {
    if core.checked(core.store.set_message_kept(chat, target, keep)) == Some(true) {
        core.emit_message(chat, target);
        core.wake_expiry();
    }
}

pub fn react(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    emoji: String,
    ts: i64,
    live: bool,
) {
    let Some(original) = core.get_message(chat, target) else {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::React { emoji },
        );
        return;
    };
    let reactor_name = sender_name(core, &author.id, author.from_me, "");
    let reaction = Reaction {
        emoji: emoji.clone(),
        sender_id: UserId::new(author.id.as_str()),
        sender_name: Some(reactor_name.clone()),
    };
    if core.checked(core.store.set_reaction(chat, target, &reaction)) == Some(true) {
        core.emit_message(chat, target);
        if live && !author.from_me && !emoji.is_empty() && original.outgoing {
            let updated = core.get_message(chat, target).unwrap_or(original);
            if let Some(summary) = core.get_chat(chat)
                && let Some(payload) = notifications::reaction_payload(
                    core,
                    &summary,
                    &updated,
                    &reactor_name,
                    &emoji,
                    now(),
                )
            {
                core.emit(BackendEvent::Notify(payload));
            }
        }
    }
}

pub fn push_unique(list: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !list.iter().any(|existing| existing == value) {
        list.push(value.to_owned());
    }
}

pub fn identity_candidates(core: &Core, wire: &str, canonical: &str, from_me: bool) -> Vec<String> {
    let mut out = Vec::new();
    if from_me {
        let own = core.own();
        if let Some(pn) = own.pn.as_deref() {
            push_unique(&mut out, pn);
        }
        if let Some(lid) = own.lid.as_deref() {
            push_unique(&mut out, lid);
        }
    }
    push_unique(&mut out, wire);
    push_unique(&mut out, canonical);
    for base in [wire, canonical] {
        if let Some(other) = core.swap_user(base) {
            push_unique(&mut out, &other);
        }
    }
    out
}
