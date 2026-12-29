use super::*;

#[allow(clippy::too_many_arguments)]
pub fn stage_poll_vote(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    voter_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let chat = core.resolve_merged(chat);
    stage_pending_mutation(
        core,
        &chat,
        target,
        author,
        ts,
        PendingMutationKind::PollVote {
            enc_payload: enc_payload.to_vec(),
            enc_iv: enc_iv.to_vec(),
            voter_wire: voter_wire.to_owned(),
        },
    );
}

pub fn decrypt_poll_choice(
    secret: &[u8],
    target: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    creators: &[String],
    voters: &[String],
    options: &[PollOption],
) -> Option<Vec<String>> {
    let ciphertext = PollVoteCiphertext {
        enc_payload,
        enc_iv,
    };
    for creator in creators {
        for voter in voters {
            let Ok(hashes) =
                decrypt_poll_vote_with_secret(ciphertext, secret, target, creator, voter)
            else {
                continue;
            };
            let selected = hashes
                .iter()
                .filter_map(|hash| {
                    options
                        .iter()
                        .find(|option| {
                            compute_option_hash(&option.name).as_slice() == hash.as_slice()
                        })
                        .map(|option| option.name.clone())
                })
                .collect();
            return Some(selected);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn poll_vote(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    voter_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, target) else {
        stage_poll_vote(
            core,
            &chat,
            target,
            author,
            voter_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    };
    if message.kind == MessageKind::Unavailable {
        stage_poll_vote(
            core,
            &chat,
            target,
            author,
            voter_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    }
    let MessageKind::Poll { options, .. } = &message.kind else {
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, target))
        .flatten()
    else {
        return;
    };
    let creator_wire = core.wire_sender(&message);
    let creators = identity_candidates(
        core,
        &creator_wire,
        message.sender_id.as_str(),
        message.outgoing,
    );
    let voters = identity_candidates(core, voter_wire, author.id.as_str(), author.from_me);
    let Some(selected) = decrypt_poll_choice(
        &secret,
        target.as_str(),
        enc_payload,
        enc_iv,
        &creators,
        &voters,
        options,
    ) else {
        return;
    };
    let voter_name = if author.from_me {
        Some("You".to_owned())
    } else {
        Some(sender_name(core, &author.id, false, ""))
    };
    let vote = PollVote {
        voter_id: UserId::new(author.id.as_str()),
        voter_name,
        selected,
        timestamp: ts,
    };
    let (chat, updated) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(&chat);
        let Some(latest) = core.get_message(&chat, target) else {
            stage_poll_vote(
                core,
                &chat,
                target,
                author,
                voter_wire,
                enc_payload,
                enc_iv,
                ts,
            );
            return;
        };
        if latest.kind == MessageKind::Unavailable {
            stage_poll_vote(
                core,
                &chat,
                target,
                author,
                voter_wire,
                enc_payload,
                enc_iv,
                ts,
            );
            return;
        }
        let mut kind = latest.kind;
        if !kind.apply_poll_vote(vote) {
            return;
        }
        let updated =
            core.checked(core.store.update_message_kind(&chat, target, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, target);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn stage_event_response(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    responder_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let chat = core.resolve_merged(chat);
    stage_pending_mutation(
        core,
        &chat,
        target,
        author,
        ts,
        PendingMutationKind::EventResponse {
            enc_payload: enc_payload.to_vec(),
            enc_iv: enc_iv.to_vec(),
            responder_wire: responder_wire.to_owned(),
        },
    );
}

pub fn decrypt_event(
    secret: &[u8],
    target: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    creators: &[String],
    responders: &[String],
) -> Option<wa::message::EventResponseMessage> {
    for creator in creators {
        for responder in responders {
            if let Ok(response) = decrypt_event_response_with_secret(
                enc_payload,
                enc_iv,
                secret,
                target,
                creator,
                responder,
            ) {
                return Some(response);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn event_response(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    responder_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, target) else {
        stage_event_response(
            core,
            &chat,
            target,
            author,
            responder_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    };
    if message.kind == MessageKind::Unavailable {
        stage_event_response(
            core,
            &chat,
            target,
            author,
            responder_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    }
    if !matches!(message.kind, MessageKind::Event { .. }) {
        return;
    }
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, target))
        .flatten()
    else {
        return;
    };
    let creator_wire = core.wire_sender(&message);
    let creators = identity_candidates(
        core,
        &creator_wire,
        message.sender_id.as_str(),
        message.outgoing,
    );
    let responders = identity_candidates(core, responder_wire, author.id.as_str(), author.from_me);
    let Some(payload) = decrypt_event(
        &secret,
        target.as_str(),
        enc_payload,
        enc_iv,
        &creators,
        &responders,
    ) else {
        return;
    };
    let Some(status) = payload.response.and_then(|response| match response {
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
    }) else {
        return;
    };
    let timestamp = payload
        .timestamp_ms
        .filter(|ms| *ms > 0)
        .map_or(ts, |ms| ms / 1000);
    let user_name = if author.from_me {
        Some("You".to_owned())
    } else {
        Some(sender_name(core, &author.id, false, ""))
    };
    let rsvp = EventRsvp {
        user_id: UserId::new(author.id.as_str()),
        user_name,
        status,
        extra_guests: payload.extra_guest_count.unwrap_or(0).max(0) as u32,
        timestamp,
    };
    let (chat, updated) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(&chat);
        let Some(latest) = core.get_message(&chat, target) else {
            stage_event_response(
                core,
                &chat,
                target,
                author,
                responder_wire,
                enc_payload,
                enc_iv,
                ts,
            );
            return;
        };
        if latest.kind == MessageKind::Unavailable {
            stage_event_response(
                core,
                &chat,
                target,
                author,
                responder_wire,
                enc_payload,
                enc_iv,
                ts,
            );
            return;
        }
        let mut kind = latest.kind;
        if !kind.apply_event_rsvp(rsvp) {
            return;
        }
        let updated =
            core.checked(core.store.update_message_kind(&chat, target, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, target);
    }
}
