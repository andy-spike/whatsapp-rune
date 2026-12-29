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
    let _ = poll_vote_inner(
        core,
        chat,
        target,
        author,
        voter_wire,
        enc_payload,
        enc_iv,
        ts,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn poll_vote_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    voter_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, target) else {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    };
    if message.kind == MessageKind::Unavailable {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    }
    let MessageKind::Poll { options, .. } = &message.kind else {
        return ReplayOutcome::Applied;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, target))
        .flatten()
    else {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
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
        return ReplayOutcome::Applied;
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
            if allow_restage {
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
            }
            return ReplayOutcome::Deferred;
        };
        if latest.kind == MessageKind::Unavailable {
            if allow_restage {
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
            }
            return ReplayOutcome::Deferred;
        }
        let mut kind = latest.kind;
        if !kind.apply_poll_vote(vote) {
            return ReplayOutcome::Applied;
        }
        let updated =
            core.checked(core.store.update_message_kind(&chat, target, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, target);
    }
    ReplayOutcome::Applied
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
    let _ = event_response_inner(
        core,
        chat,
        target,
        author,
        responder_wire,
        enc_payload,
        enc_iv,
        ts,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn event_response_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    responder_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, target) else {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    };
    if message.kind == MessageKind::Unavailable {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    }
    if !matches!(message.kind, MessageKind::Event { .. }) {
        return ReplayOutcome::Applied;
    }
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, target))
        .flatten()
    else {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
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
        return ReplayOutcome::Applied;
    };
    let Some(status) = payload.response.and_then(event_rsvp_status_of) else {
        return ReplayOutcome::Applied;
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
            if allow_restage {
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
            }
            return ReplayOutcome::Deferred;
        };
        if latest.kind == MessageKind::Unavailable {
            if allow_restage {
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
            }
            return ReplayOutcome::Deferred;
        }
        let mut kind = latest.kind;
        if !kind.apply_event_rsvp(rsvp) {
            return ReplayOutcome::Applied;
        }
        let updated =
            core.checked(core.store.update_message_kind(&chat, target, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, target);
    }
    ReplayOutcome::Applied
}
