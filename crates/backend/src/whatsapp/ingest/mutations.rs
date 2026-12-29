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
    let chat = core.resolve_merged(chat);
    let _ = core.checked(core.store.save_pending_mutation(&PendingMutation {
        chat_id: chat,
        target_id: target.clone(),
        author_id: UserId::new(author.id.as_str()),
        from_me: author.from_me,
        timestamp: ts,
        kind,
    }));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReplayOutcome {
    Applied,
    Deferred,
}

pub fn apply_pending_mutations(core: &Core, chat: &ChatId, target: &MessageId) {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(existing) = core.get_message(chat, target) else {
        return;
    };
    if existing.kind == MessageKind::Unavailable {
        return;
    }
    let Some(mutations) = core.checked(core.store.list_pending_mutations(chat, target)) else {
        return;
    };
    let mut succeeded_seqs = Vec::new();
    for (seq, mutation) in mutations {
        let Some(current) = core.get_message(chat, target) else {
            break;
        };
        if current.kind == MessageKind::Unavailable {
            break;
        }
        let author = Author {
            id: core.canonical_str(mutation.author_id.as_str()),
            from_me: mutation.from_me,
        };
        let (outcome, had_failure) = core.scope_storage_failures(|| match mutation.kind {
            PendingMutationKind::Edit { body } => {
                edit_inner(core, chat, target, &author, &body, mutation.timestamp, false)
            }
            PendingMutationKind::Revoke { admin } => {
                revoke_inner(core, chat, target, &author, admin, mutation.timestamp, false)
            }
            PendingMutationKind::React { emoji } => {
                react_inner(
                    core,
                    chat,
                    target,
                    &author,
                    emoji,
                    mutation.timestamp,
                    false,
                    false,
                )
            }
            PendingMutationKind::PollVote {
                enc_payload,
                enc_iv,
                voter_wire,
            } => poll_vote_inner(
                core,
                chat,
                target,
                &author,
                &voter_wire,
                &enc_payload,
                &enc_iv,
                mutation.timestamp,
                false,
            ),
            PendingMutationKind::EventResponse {
                enc_payload,
                enc_iv,
                responder_wire,
            } => event_response_inner(
                core,
                chat,
                target,
                &author,
                &responder_wire,
                &enc_payload,
                &enc_iv,
                mutation.timestamp,
                false,
            ),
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
                ReplayOutcome::Applied
            }
            PendingMutationKind::ReadSelf => {
                replay_read_self(core, chat, target);
                ReplayOutcome::Applied
            }
            PendingMutationKind::Star { starred } => {
                if core.checked(core.store.set_starred(chat, target, starred)) == Some(true) {
                    core.emit_message(chat, target);
                }
                ReplayOutcome::Applied
            }
            PendingMutationKind::DeleteForMe => {
                remove_message(core, chat, target);
                ReplayOutcome::Applied
            }
            PendingMutationKind::MessageLabel { label_id, labeled } => {
                if core.checked(core.store.set_message_label(chat, target, &label_id, labeled))
                    == Some(true)
                {
                    core.emit_message(chat, target);
                }
                ReplayOutcome::Applied
            }
            PendingMutationKind::EventEdit {
                name,
                description,
                start_time,
                end_time,
                location_name,
                location_address,
                join_link,
                canceled,
                extra_guests_allowed,
            } => event_edit_inner(
                core,
                chat,
                target,
                &author,
                MessageKind::Event {
                    name,
                    description,
                    start_time,
                    end_time,
                    location_name,
                    location_address,
                    join_link,
                    canceled,
                    extra_guests_allowed,
                    responses: Vec::new(),
                },
                mutation.timestamp,
                false,
            ),
        });
        if !had_failure && outcome == ReplayOutcome::Applied {
            succeeded_seqs.push(seq);
        }
    }
    if !succeeded_seqs.is_empty() {
        let _ = core.checked(core.store.delete_pending_mutations_by_seq(&succeeded_seqs));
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
    let _ = edit_inner(core, chat, target, author, body, ts, true);
}

fn edit_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    body: &str,
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(original) = core.get_message(chat, target) else {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    };
    if original.kind == MessageKind::Unavailable {
        if allow_restage {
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
        }
        return ReplayOutcome::Deferred;
    }
    if original.deleted || original.view_once || !author.wrote(core, &original) {
        return ReplayOutcome::Applied;
    }
    if core.checked(core.store.update_body_at(chat, target, body, ts)) == Some(true) {
        let updated_raw = match &original.kind {
            MessageKind::Text(_) => Some(wa::Message::text(body)),
            MessageKind::Image { .. } | MessageKind::Video { .. } => {
                super::outgoing::raw_message(core, chat, target)
                    .and_then(|raw| raw.media_with_caption(body))
            }
            MessageKind::Document { .. } => {
                super::outgoing::raw_message(core, chat, target).and_then(|raw| {
                    let mut base = raw.get_base_message().clone();
                    let doc = base.document_message.as_option_mut()?;
                    doc.caption = (!body.is_empty()).then(|| body.to_owned());
                    Some(base)
                })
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
    ReplayOutcome::Applied
}

pub fn event_edit(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    kind: MessageKind,
    ts: i64,
) {
    let _ = event_edit_inner(core, chat, target, author, kind, ts, true);
}

fn event_edit_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    kind: MessageKind,
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let MessageKind::Event {
        name,
        description,
        start_time,
        end_time,
        location_name,
        location_address,
        join_link,
        canceled,
        extra_guests_allowed,
        ..
    } = kind
    else {
        return ReplayOutcome::Applied;
    };
    let (chat, updated) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(original) = core.get_message(&chat, target) else {
            if allow_restage {
                stage_pending_mutation(
                    core,
                    &chat,
                    target,
                    author,
                    ts,
                    PendingMutationKind::EventEdit {
                        name,
                        description,
                        start_time,
                        end_time,
                        location_name,
                        location_address,
                        join_link,
                        canceled,
                        extra_guests_allowed,
                    },
                );
            }
            return ReplayOutcome::Deferred;
        };
        if original.kind == MessageKind::Unavailable {
            if allow_restage {
                stage_pending_mutation(
                    core,
                    &chat,
                    target,
                    author,
                    ts,
                    PendingMutationKind::EventEdit {
                        name,
                        description,
                        start_time,
                        end_time,
                        location_name,
                        location_address,
                        join_link,
                        canceled,
                        extra_guests_allowed,
                    },
                );
            }
            return ReplayOutcome::Deferred;
        }
        if original.deleted || !author.wrote(core, &original) {
            return ReplayOutcome::Applied;
        }
        let MessageKind::Event { responses, .. } = original.kind else {
            return ReplayOutcome::Applied;
        };
        if ts > 0 {
            let Some(existing_edited_at) =
                core.checked(core.store.get_message_edited_at(&chat, target))
            else {
                return ReplayOutcome::Deferred;
            };
            if existing_edited_at.is_some_and(|existing| existing > ts) {
                return ReplayOutcome::Applied;
            }
        }
        let next = MessageKind::Event {
            name,
            description,
            start_time,
            end_time,
            location_name,
            location_address,
            join_link,
            canceled,
            extra_guests_allowed,
            responses,
        };
        let updated =
            core.checked(core.store.update_message_kind(&chat, target, &next)) == Some(true);
        if updated && ts > 0 {
            let _ = core.checked(core.store.set_message_edited_at(&chat, target, ts));
        }
        (chat, updated)
    };
    if updated {
        core.emit_message_and_preview(&chat, target);
    }
    ReplayOutcome::Applied
}

pub fn revoke(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
) {
    let _ = revoke_inner(core, chat, target, author, admin, ts, true);
}

fn revoke_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(original) = core.get_message(chat, target) else {
        if allow_restage {
            stage_pending_mutation(
                core,
                chat,
                target,
                author,
                ts,
                PendingMutationKind::Revoke { admin },
            );
        }
        return ReplayOutcome::Deferred;
    };
    if !allow_restage && original.kind == MessageKind::Unavailable {
        return ReplayOutcome::Deferred;
    }
    if !admin && !author.wrote(core, &original) {
        return ReplayOutcome::Applied;
    }
    if core.checked(core.store.mark_deleted(chat, target)) == Some(true) {
        let scrubbed = core.checked(core.store.scrub_deleted_message(chat, target)) == Some(true);
        core.emit_message(chat, target);
        if !original.outgoing && original.receipt != ReceiptState::Read && !original.deleted {
            core.update_chat(chat, |summary| {
                let newest = core
                    .checked(core.store.list_messages(chat, None, 1))
                    .and_then(|mut page| page.pop());
                match newest {
                    Some(message) => set_last(summary, &message),
                    None => {
                        summary.last_message_ts = 0;
                        summary.last_message_preview.clear();
                        summary.last_mentions.clear();
                        summary.last_sender = None;
                        summary.last_media = None;
                        summary.last_message_outgoing = false;
                        summary.last_receipt = None;
                    }
                }
                let remaining = core
                    .checked(core.store.count_unread_incoming_after(chat, 0))
                    .unwrap_or(summary.unread_count);
                let marked = core
                    .checked(core.store.is_marked_unread(chat))
                    .unwrap_or(false);
                summary.unread_count = if marked {
                    summary.unread_count.min(remaining.max(1))
                } else {
                    summary.unread_count.min(remaining)
                };
                true
            });
        } else {
            core.refresh_preview(chat);
        }
        if scrubbed {
            actions::retry_pending_file_deletes(core);
        }
    }
    ReplayOutcome::Applied
}

pub fn keep_changed(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    keep: bool,
    group: bool,
    author: &Author,
) {
    let (chat, changed) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(target_msg) = core.get_message(&chat, target) else {
            return;
        };
        if group && !keep {
            let allowed = author.from_me
                || author.wrote(core, &target_msg)
                || core
                    .get_group(&chat)
                    .is_some_and(|info| is_group_admin(core, &info, author));
            if !allowed {
                return;
            }
        }
        let changed = core.checked(core.store.set_message_kept(&chat, target, keep)) == Some(true);
        (chat, changed)
    };
    if changed {
        core.emit_message(&chat, target);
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
    let _ = react_inner(core, chat, target, author, emoji, ts, live, true);
}

#[allow(clippy::too_many_arguments)]
fn react_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    emoji: String,
    ts: i64,
    live: bool,
    allow_restage: bool,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(original) = core.get_message(chat, target) else {
        if allow_restage {
            stage_pending_mutation(
                core,
                chat,
                target,
                author,
                ts,
                PendingMutationKind::React { emoji },
            );
        }
        return ReplayOutcome::Deferred;
    };
    if !allow_restage && original.kind == MessageKind::Unavailable {
        return ReplayOutcome::Deferred;
    }
    let reactor_name = sender_name(core, &author.id, author.from_me, "");
    let reaction = Reaction {
        emoji: emoji.clone(),
        sender_id: UserId::new(author.id.as_str()),
        sender_name: Some(reactor_name.clone()),
    };
    if core.checked(core.store.set_reaction_at(chat, target, &reaction, ts)) == Some(true) {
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
                    core.effective_now(),
                )
            {
                core.emit(BackendEvent::Notify(payload));
            }
        }
    }
    ReplayOutcome::Applied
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
