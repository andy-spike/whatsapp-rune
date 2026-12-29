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
        match cancel_scheduled_for_delete(client, address, &item).await {
            Ok(true) => {
                if let Some(id) = cancel_id {
                    let _ = core.checked(core.store.delete_offline_action(id));
                }
                let _ = core.checked(core.store.delete_scheduled_message(&item.id));
                changed = true;
            }
            Ok(false) => {
                if let Some(id) = cancel_id {
                    let _ = core.checked(core.store.delete_offline_action(id));
                }
                failed_scheduled += 1;
            }
            Err(err) if is_transient_offline_error(&err) => {
                if cancel_id.is_some() {
                    pending_cancels += 1;
                } else {
                    cancel_queue_failed = true;
                    failed_scheduled += 1;
                }
            }
            Err(err) => {
                if let Some(id) = cancel_id {
                    let _ = core.checked(core.store.delete_offline_action(id));
                }
                tracing::warn!(%err, "could not cancel scheduled message during chat delete");
                failed_scheduled += 1;
            }
        }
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
