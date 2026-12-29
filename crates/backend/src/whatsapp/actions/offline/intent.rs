use super::*;

pub(crate) fn persist_claimed_offline_action(
    core: &Arc<Core>,
    chat: &ChatId,
    kind: &OfflineActionKind,
    range: Option<&OfflineMessageRange>,
) -> (Option<i64>, Option<crate::whatsapp::core::OfflineClaimGuard>) {
    let id = core.checked(
        core.store
            .enqueue_offline_action_with_range(chat, kind, range, now()),
    );
    let claim = id.map(|id| core.claim_offline_id(id));
    (id, claim)
}

pub(crate) fn queue_offline_action(
    core: &Core,
    chat: &ChatId,
    kind: &OfflineActionKind,
    epoch: u64,
) -> Option<i64> {
    if core.is_fenced(epoch) {
        return None;
    }
    core.checked(core.store.enqueue_offline_action(chat, kind, now()))
}

pub(crate) fn queue_mark_played_offline(
    core: &Core,
    chat: &ChatId,
    message_id: &MessageId,
    sender_jid: Option<&str>,
    epoch: u64,
) -> Option<i64> {
    let kind = OfflineActionKind::MarkPlayed {
        message_id: message_id.clone(),
        sender_jid: sender_jid.map(str::to_owned),
    };
    queue_offline_action(core, chat, &kind, epoch)
}

pub(crate) fn parse_mark_played_target(
    chat: &ChatId,
    sender_jid: Option<&str>,
) -> Result<(Jid, Option<Jid>), String> {
    let chat_jid = jid_of(chat.as_str())?;
    let sender = match sender_jid {
        Some(raw) => Some(jid::parse(raw).ok_or_else(|| "invalid sender jid".to_owned())?),
        None => None,
    };
    Ok((chat_jid, sender))
}

pub(crate) async fn execute_mark_played(
    client: &Client,
    chat: &ChatId,
    message_id: &MessageId,
    sender_jid: Option<&str>,
) -> OfflineExecResult {
    let (chat_jid, sender) = match parse_mark_played_target(chat, sender_jid) {
        Ok(target) => target,
        Err(err) => return OfflineExecResult::Failed(err),
    };
    match client
        .mark_as_played(&chat_jid, sender.as_ref(), &[message_id.as_str()])
        .await
    {
        Ok(()) => OfflineExecResult::Succeeded,
        Err(err) => OfflineExecResult::Failed(err.to_string()),
    }
}

pub(crate) fn finish_claimed_offline_action(
    core: &Core,
    chat: &ChatId,
    queue_id: Option<i64>,
    result: Result<(), String>,
    toast: &str,
    prompt: &'static str,
) -> bool {
    match result {
        Ok(()) => {
            if let Some(id) = queue_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            true
        }
        Err(error) => {
            if is_transient_offline_error(&error) && queue_id.is_some() {
                core.emit(BackendEvent::Toast {
                    message: toast.to_owned(),
                    is_error: false,
                });
                return false;
            }
            if let Some(id) = queue_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            tracing::warn!(error = %error, "remote action failed");
            core.error(
                Some(chat.clone()),
                errors::friendly_action_error(prompt, &error),
            );
            false
        }
    }
}

pub(crate) type ScheduledCancelClaim = (
    ScheduledMessageItem,
    Option<i64>,
    Option<crate::whatsapp::core::OfflineClaimGuard>,
);

pub(crate) fn persist_scheduled_cancels(
    core: &Arc<Core>,
    chat: &ChatId,
    active_scheduled: Vec<ScheduledMessageItem>,
) -> Vec<ScheduledCancelClaim> {
    let had_scheduled = !active_scheduled.is_empty();
    let mut out = Vec::with_capacity(active_scheduled.len());
    for item in active_scheduled {
        let _ = core.checked(core.store.save_scheduled_message(&item));
        let kind = OfflineActionKind::CancelScheduled {
            message_id: item.id.clone(),
            reveal_key_id: item.reveal_key_id.clone(),
        };
        let (queue_id, claim) = persist_claimed_offline_action(core, chat, &kind, None);
        out.push((item, queue_id, claim));
    }
    if had_scheduled {
        emit_scheduled(core, None);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CancelScheduledOutcome {
    Accepted,
    Rejected,
    Indeterminate,
}

pub(crate) fn classify_scheduled_ack(ack: &ScheduledAcknowledgement) -> CancelScheduledOutcome {
    match ack {
        ScheduledAcknowledgement::Accepted => CancelScheduledOutcome::Accepted,
        ScheduledAcknowledgement::Rejected { .. } => CancelScheduledOutcome::Rejected,
        ScheduledAcknowledgement::Indeterminate | _ => CancelScheduledOutcome::Indeterminate,
    }
}

pub(crate) struct ScheduledCancelStep {
    pub pending_cancels: usize,
    pub failed_scheduled: usize,
    pub cancel_queue_failed: bool,
    pub changed: bool,
}

pub(crate) fn apply_scheduled_cancel_outcome(
    core: &Core,
    item: &ScheduledMessageItem,
    cancel_id: Option<i64>,
    outcome: Result<CancelScheduledOutcome, String>,
) -> ScheduledCancelStep {
    match outcome {
        Ok(CancelScheduledOutcome::Accepted) => {
            if let Some(id) = cancel_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            let _ = core.checked(core.store.delete_scheduled_message(&item.id));
            ScheduledCancelStep {
                pending_cancels: 0,
                failed_scheduled: 0,
                cancel_queue_failed: false,
                changed: true,
            }
        }
        Ok(CancelScheduledOutcome::Rejected) => {
            if let Some(id) = cancel_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            ScheduledCancelStep {
                pending_cancels: 0,
                failed_scheduled: 1,
                cancel_queue_failed: false,
                changed: false,
            }
        }
        Ok(CancelScheduledOutcome::Indeterminate) => {
            tracing::warn!("server did not confirm scheduled cancel during chat delete");
            if cancel_id.is_some() {
                ScheduledCancelStep {
                    pending_cancels: 1,
                    failed_scheduled: 0,
                    cancel_queue_failed: false,
                    changed: false,
                }
            } else {
                ScheduledCancelStep {
                    pending_cancels: 0,
                    failed_scheduled: 1,
                    cancel_queue_failed: true,
                    changed: false,
                }
            }
        }
        Err(err) if is_transient_offline_error(&err) => {
            if cancel_id.is_some() {
                ScheduledCancelStep {
                    pending_cancels: 1,
                    failed_scheduled: 0,
                    cancel_queue_failed: false,
                    changed: false,
                }
            } else {
                ScheduledCancelStep {
                    pending_cancels: 0,
                    failed_scheduled: 1,
                    cancel_queue_failed: true,
                    changed: false,
                }
            }
        }
        Err(err) => {
            if let Some(id) = cancel_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            tracing::warn!(%err, "could not cancel scheduled message during chat delete");
            ScheduledCancelStep {
                pending_cancels: 0,
                failed_scheduled: 1,
                cancel_queue_failed: false,
                changed: false,
            }
        }
    }
}

pub(crate) async fn resolve_scheduled_cancels(
    core: &Core,
    client: &Client,
    address: Result<&Jid, &String>,
    claims: Vec<ScheduledCancelClaim>,
) -> (usize, usize, bool) {
    let mut pending_cancels = 0usize;
    let mut failed_scheduled = 0usize;
    let mut cancel_queue_failed = false;
    let mut changed = false;
    for (item, cancel_id, _claim) in claims {
        let Ok(address) = address else {
            if let Some(id) = cancel_id {
                let _ = core.checked(core.store.delete_offline_action(id));
            }
            failed_scheduled += 1;
            continue;
        };
        let outcome = cancel_scheduled_for_delete(client, address, &item).await;
        let step = apply_scheduled_cancel_outcome(core, &item, cancel_id, outcome);
        pending_cancels += step.pending_cancels;
        failed_scheduled += step.failed_scheduled;
        cancel_queue_failed |= step.cancel_queue_failed;
        changed |= step.changed;
    }
    if changed {
        emit_scheduled(core, None);
    }
    (pending_cancels, failed_scheduled, cancel_queue_failed)
}

pub(crate) fn report_scheduled_cancel_failures(
    core: &Core,
    chat: &ChatId,
    failed: usize,
) {
    if failed == 0 {
        return;
    }
    let noun = if failed == 1 {
        "1 scheduled message"
    } else {
        "scheduled messages"
    };
    core.error(
        Some(chat.clone()),
        format!("Chat deleted locally, but {noun} couldn't be canceled and may still send."),
    );
}
