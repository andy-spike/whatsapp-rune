use super::*;
use crate::whatsapp::notifications;

pub(super) const EDIT_WINDOW_SECS: i64 = 1200;
pub(super) const NEWSLETTER_EDIT_WINDOW_SECS: i64 = 30 * 86_400;
const RECEIVER_MARGIN_SECS: i64 = 12 * 3600;
pub(super) const REVOKE_WINDOW_SECS: i64 = 2 * 86_400 + 43_200 + RECEIVER_MARGIN_SECS;
pub(super) const NEWSLETTER_REVOKE_WINDOW_SECS: i64 = 30 * 86_400 + RECEIVER_MARGIN_SECS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MutationSource {
    Live,
    Replay,
}

pub(super) fn ephemeral_expiration_of(message: &wa::Message) -> u32 {
    message
        .get_ephemeral_expiration()
        .or_else(|| message.get_base_message().get_ephemeral_expiration())
        .unwrap_or(0)
}

pub(super) fn can_replace_placeholder(
    core: &Core,
    chat: &ChatId,
    existing: &MessageItem,
    author: &Author,
) -> bool {
    existing.sender_id.as_str().is_empty()
        || (jid::parse(chat.as_str()).is_some_and(|j| j.is_group())
            && existing.sender_id.as_str() == chat.as_str())
        || author.wrote(core, existing)
}

fn revoke_window(chat: &ChatId) -> i64 {
    if jid::parse(chat.as_str()).is_some_and(|j| j.is_newsletter()) {
        NEWSLETTER_REVOKE_WINDOW_SECS
    } else {
        REVOKE_WINDOW_SECS
    }
}

pub fn stage_pending_mutation(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    ts: i64,
    kind: PendingMutationKind,
) {
    let chat = core.resolve_merged(chat);
    if core.checked(core.store.is_message_deleted_tombstone(&chat, target)) == Some(true) {
        return;
    }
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
    let existing = core.get_message(chat, target);
    if existing.as_ref().is_some_and(|m| m.kind == MessageKind::Unavailable) {
        return;
    }
    let has_comment = existing.is_none()
        && core.checked(core.store.get_community_comment(chat, target)).flatten().is_some();
    if existing.is_none() && !has_comment {
        return;
    }
    let Some(mutations) = core.checked(core.store.list_pending_mutations(chat, target)) else {
        return;
    };
    let mut succeeded_seqs = Vec::new();
    for (seq, mutation) in mutations {
        let current = core.get_message(chat, target);
        if current.as_ref().is_some_and(|m| m.kind == MessageKind::Unavailable) {
            break;
        }
        let author = Author {
            id: core.canonical_str(mutation.author_id.as_str()),
            from_me: mutation.from_me,
        };
        let (outcome, had_failure) = if current.is_none() {
            if core.checked(core.store.get_community_comment(chat, target)).flatten().is_none() {
                break;
            }
            core.scope_storage_failures(|| match mutation.kind {
                PendingMutationKind::Edit { body } => edit_inner(
                    core, chat, target, &author, &body, mutation.timestamp, false, MutationSource::Live,
                ),
                PendingMutationKind::Revoke { admin } => revoke_inner(
                    core, chat, target, &author, admin, mutation.timestamp, false, MutationSource::Live,
                ),
                _ => ReplayOutcome::Deferred,
            })
        } else {
            core.scope_storage_failures(|| match mutation.kind {
                PendingMutationKind::Edit { body } => edit_inner(
                    core, chat, target, &author, &body, mutation.timestamp, false, MutationSource::Live,
                ),
                PendingMutationKind::Revoke { admin } => revoke_inner(
                    core, chat, target, &author, admin, mutation.timestamp, false, MutationSource::Live,
                ),
                PendingMutationKind::React { emoji } => react_inner(
                    core, chat, target, &author, emoji, mutation.timestamp, false, false,
                ),
                PendingMutationKind::PollVote { enc_payload, enc_iv, voter_wire } => poll_vote_inner(
                    core, chat, target, &author, &voter_wire, &enc_payload, &enc_iv, mutation.timestamp, false,
                ),
                PendingMutationKind::EventResponse { enc_payload, enc_iv, responder_wire } => event_response_inner(
                    core, chat, target, &author, &responder_wire, &enc_payload, &enc_iv, mutation.timestamp, false,
                ),
                PendingMutationKind::Receipt { receipt, played } => {
                    let _ = apply_peer_receipt(
                        core, chat, std::slice::from_ref(target), &UserId::new(author.id.as_str()),
                        receipt, played, mutation.timestamp, chat.as_str().ends_with("@g.us"),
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
                PendingMutationKind::Keep { keep, admin } => keep_changed_inner(
                    core, chat, target, keep, chat.as_str().ends_with("@g.us"), &author, admin, mutation.timestamp, false,
                ),
                PendingMutationKind::EventEdit {
                    name, description, start_time, end_time, location_name,
                    location_address, join_link, canceled, extra_guests_allowed,
                } => event_edit_inner(
                    core, chat, target, &author,
                    MessageKind::Event {
                        name, description, start_time, end_time, location_name,
                        location_address, join_link, canceled, extra_guests_allowed,
                        responses: Vec::new(),
                    },
                    mutation.timestamp, false,
                ),
            })
        };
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

#[cfg(test)]
pub fn edit(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, body: &str, ts: i64) {
    edit_with_source(core, chat, target, author, body, ts, MutationSource::Live);
}

pub(super) fn edit_with_source(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    body: &str,
    ts: i64,
    source: MutationSource,
) {
    let _ = edit_inner(core, chat, target, author, body, ts, true, source);
}

#[allow(clippy::too_many_arguments)]
fn edit_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    body: &str,
    ts: i64,
    allow_restage: bool,
    source: MutationSource,
) -> ReplayOutcome {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(original) = core.get_message(chat, target) else {
        let updated_parent = {
            let _guard = super::core::lock(&core.writes);
            let Some(comment) = core
                .checked(core.store.get_community_comment(chat, target))
                .flatten()
            else {
                if allow_restage {
                    stage_pending_mutation(
                        core, chat, target, author, ts,
                        PendingMutationKind::Edit { body: body.to_owned() },
                    );
                }
                return ReplayOutcome::Deferred;
            };
            if !author.matches_sender(core, comment.outgoing, comment.sender_id.as_str()) {
                return ReplayOutcome::Applied;
            }
            if source == MutationSource::Live
                && comment.timestamp > 0
                && ts > 0
                && ts >= comment.timestamp.saturating_add(EDIT_WINDOW_SECS)
            {
                return ReplayOutcome::Applied;
            }
            let Some(updated_parent) =
                core.checked(core.store.update_community_comment_text(chat, target, body))
            else {
                return ReplayOutcome::Deferred;
            };
            updated_parent
        };
        if let Some(parent_id) = updated_parent {
            emit_comments_updated(core, chat, &parent_id);
        }
        return ReplayOutcome::Applied;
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
    if original.deleted
        || original.view_once
        || original.forwarded
        || !author.wrote(core, &original)
    {
        return ReplayOutcome::Applied;
    }
    if source == MutationSource::Live {
        let is_note_to_self = is_own_user(core, chat.as_str());
        let window = if jid::parse(chat.as_str()).is_some_and(|j| j.is_newsletter()) {
            NEWSLETTER_EDIT_WINDOW_SECS
        } else {
            EDIT_WINDOW_SECS
        };
        if !is_note_to_self
            && original.timestamp > 0
            && ts > 0
            && ts >= original.timestamp.saturating_add(window)
        {
            return ReplayOutcome::Applied;
        }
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

#[cfg(test)]
pub fn revoke(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
) {
    revoke_with_source(
        core,
        chat,
        target,
        author,
        admin,
        ts,
        MutationSource::Live,
    );
}

pub(super) fn revoke_with_source(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
    source: MutationSource,
) {
    let _ = revoke_inner(core, chat, target, author, admin, ts, true, source);
}

#[allow(clippy::too_many_arguments)]
fn revoke_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    admin: bool,
    ts: i64,
    allow_restage: bool,
    source: MutationSource,
) -> ReplayOutcome {
    let (chat, original, marked, scrubbed, redacted_quotes) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(original) = core.get_message(&chat, target) else {
            if let Some(comment) = core
                .checked(core.store.get_community_comment(&chat, target))
                .flatten()
            {
                if !admin
                    && !author.matches_sender(core, comment.outgoing, comment.sender_id.as_str())
                {
                    return ReplayOutcome::Applied;
                }
                if source == MutationSource::Live && !admin {
                    let window = revoke_window(&chat);
                    if comment.timestamp > 0 && ts > 0 && ts.saturating_sub(comment.timestamp) > window {
                        return ReplayOutcome::Applied;
                    }
                }
                let Some(deleted_parent) = core.checked(
                    core.store.delete_community_comment(&chat, target, ts.max(now())),
                ) else {
                    return ReplayOutcome::Deferred;
                };
                drop(_guard);
                if let Some(parent_message_id) = deleted_parent {
                    emit_comments_updated(core, &chat, &parent_message_id);
                }
                return ReplayOutcome::Applied;
            }
            if allow_restage {
                stage_pending_mutation(
                    core,
                    &chat,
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
        if source == MutationSource::Live && !admin {
            let window = revoke_window(&chat);
            if original.timestamp > 0 && ts > 0 && ts.saturating_sub(original.timestamp) > window {
                return ReplayOutcome::Applied;
            }
        }
        let marked = core.checked(core.store.mark_deleted(&chat, target)) == Some(true);
        let (scrubbed, redacted_quotes) = if marked {
            core.checked(core.store.scrub_deleted_message_collecting_quotes(&chat, target))
                .unwrap_or((false, Vec::new()))
        } else {
            (false, Vec::new())
        };
        (chat, original, marked, scrubbed, redacted_quotes)
    };
    if marked {
        core.emit_message(&chat, target);
        for (q_chat, q_id) in redacted_quotes {
            core.emit_message(&q_chat, &q_id);
        }
        if !original.outgoing && original.receipt != ReceiptState::Read && !original.deleted {
            core.update_chat(&chat, |summary| {
                let newest = core
                    .checked(core.store.list_messages(&chat, None, 1))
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
                    .checked(core.store.count_unread_incoming_after(&chat, 0))
                    .unwrap_or(summary.unread_count);
                let marked = core
                    .checked(core.store.is_marked_unread(&chat))
                    .unwrap_or(false);
                summary.unread_count = if marked {
                    summary.unread_count.min(remaining.max(1))
                } else {
                    summary.unread_count.min(remaining)
                };
                true
            });
        } else {
            core.refresh_preview(&chat);
        }
        if scrubbed {
            actions::retry_pending_file_deletes(core);
        }
    }
    ReplayOutcome::Applied
}

#[cfg(test)]
pub fn keep_changed(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    keep: bool,
    group: bool,
    author: &Author,
) {
    keep_changed_at(core, chat, target, keep, group, author, now());
}

pub(super) fn keep_changed_at(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    keep: bool,
    group: bool,
    author: &Author,
    ts: i64,
) {
    let _ = keep_changed_inner(core, chat, target, keep, group, author, false, ts, true);
}

#[allow(clippy::too_many_arguments)]
fn keep_changed_inner(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    keep: bool,
    group: bool,
    author: &Author,
    admin: bool,
    ts: i64,
    allow_restage: bool,
) -> ReplayOutcome {
    let (chat, changed) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let target_msg = core.get_message(&chat, target);
        if target_msg.as_ref().is_none_or(|m| m.kind == MessageKind::Unavailable) {
            if allow_restage {
                let stage_admin = group && !keep && core.get_group(&chat).is_some_and(|info| is_group_admin(core, &info, author));
                stage_pending_mutation(core, &chat, target, author, ts, PendingMutationKind::Keep { keep, admin: stage_admin });
            }
            return ReplayOutcome::Deferred;
        }
        let target_msg = target_msg.unwrap();
        if target_msg.deleted
            || target_msg.view_once
            || (keep && target_msg.ephemeral_expiration == 0)
        {
            return ReplayOutcome::Applied;
        }
        if group && !keep {
            let allowed = author.from_me
                || author.wrote(core, &target_msg)
                || admin
                || core
                    .get_group(&chat)
                    .is_some_and(|info| is_group_admin(core, &info, author));
            if !allowed {
                return ReplayOutcome::Applied;
            }
        }
        let changed = core.checked(core.store.set_message_kept(&chat, target, keep)) == Some(true);
        (chat, changed)
    };
    if changed {
        core.emit_message(&chat, target);
        core.wake_expiry();
    }
    ReplayOutcome::Applied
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
