use super::*;
use crate::storage::{OfflineActionKind, OfflineQueueItem};
use whatsapp_rust::ScheduledAcknowledgement;

pub const MAX_OFFLINE_ATTEMPTS: u32 = 5;

pub fn is_transient_offline_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    let not_connected = NOT_CONNECTED.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "not connected",
        "not_connected",
        "disconnected",
        "offline",
        "timed out",
        "timeout",
        "broken pipe",
        "connection reset",
        "connection refused",
        "connection closed",
        "transport",
        "socket",
        "channel closed",
    ];
    if lower.contains(&not_connected) || NEEDLES.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|token| token == "eof")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineActionCategory {
    SendMessage,
    SetStarred,
    CancelScheduled,
    GenericRemote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineFlushEvent {
    Succeeded,
    TransientError { attempts: u32 },
    TerminalError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineFlushEffect {
    RemoveRow,
    KeepAndStopFlush,
    FailMessageAndRemove,
    RollbackStarAndRemove,
}

pub fn step_offline_flush(
    category: OfflineActionCategory,
    event: OfflineFlushEvent,
) -> OfflineFlushEffect {
    match event {
        OfflineFlushEvent::Succeeded => OfflineFlushEffect::RemoveRow,
        OfflineFlushEvent::TransientError { attempts } if attempts < MAX_OFFLINE_ATTEMPTS => {
            OfflineFlushEffect::KeepAndStopFlush
        }
        OfflineFlushEvent::TransientError { .. } | OfflineFlushEvent::TerminalError => {
            match category {
                OfflineActionCategory::SendMessage => OfflineFlushEffect::FailMessageAndRemove,
                OfflineActionCategory::SetStarred => OfflineFlushEffect::RollbackStarAndRemove,
                OfflineActionCategory::CancelScheduled | OfflineActionCategory::GenericRemote => {
                    OfflineFlushEffect::RemoveRow
                }
            }
        }
    }
}

pub(crate) async fn cancel_scheduled_for_delete(
    client: &Client,
    address: &Jid,
    item: &ScheduledMessageItem,
) -> Result<bool, String> {
    let wire_id = whatsapp_rust::MessageId::new(item.id.as_str()).map_err(|e| e.to_string())?;
    let target = MessageRef::new(address, wire_id, None, true).map_err(|e| e.to_string())?;
    client
        .scheduled()
        .unschedule(&target, &item.reveal_key_id)
        .await
        .map(|result| matches!(result.acknowledgement, ScheduledAcknowledgement::Accepted))
        .map_err(|e| e.to_string())
}

pub(crate) fn queue_offline_action(
    core: &Core,
    chat: &ChatId,
    kind: &OfflineActionKind,
    toast: &str,
) -> bool {
    if core
        .checked(core.store.enqueue_offline_action(chat, kind, now()))
        .is_some()
    {
        core.emit(BackendEvent::Toast {
            message: toast.to_owned(),
            is_error: false,
        });
        true
    } else {
        false
    }
}

pub(crate) enum OfflineExecResult {
    Succeeded,
    Failed(String),
    Rejected(String),
    Indeterminate(String),
}

fn action_category(kind: &OfflineActionKind) -> OfflineActionCategory {
    match kind {
        OfflineActionKind::SendMessage { .. } => OfflineActionCategory::SendMessage,
        OfflineActionKind::SetStarred { .. } => OfflineActionCategory::SetStarred,
        OfflineActionKind::CancelScheduled { .. } => OfflineActionCategory::CancelScheduled,
        OfflineActionKind::DeleteMessageForMe { .. }
        | OfflineActionKind::ClearChat { .. }
        | OfflineActionKind::DeleteChat => OfflineActionCategory::GenericRemote,
    }
}

fn failure_prompt(kind: &OfflineActionKind) -> &'static str {
    match kind {
        OfflineActionKind::SendMessage { .. } => "Couldn't send the message. Try again.",
        OfflineActionKind::DeleteMessageForMe { .. } => "Couldn't delete the message. Try again.",
        OfflineActionKind::ClearChat { .. } => "Couldn't clear the chat. Try again.",
        OfflineActionKind::DeleteChat => "Couldn't delete the chat. Try again.",
        OfflineActionKind::SetStarred { .. } => "Couldn't sync the star. Try again.",
        OfflineActionKind::CancelScheduled { .. } => {
            "Couldn't cancel the scheduled message. Try again."
        }
    }
}

fn apply_flush_effect(
    core: &Core,
    item: &OfflineQueueItem,
    chat: &ChatId,
    effect: OfflineFlushEffect,
    error: Option<&str>,
) -> bool {
    match effect {
        OfflineFlushEffect::RemoveRow => {
            let _ = core.checked(core.store.delete_offline_action(item.id));
            match &item.kind {
                OfflineActionKind::CancelScheduled { message_id, .. } if error.is_none() => {
                    let _ = core.checked(core.store.delete_scheduled_message(message_id));
                    emit_scheduled(core, None);
                }
                _ => {}
            }
            if let Some(error) = error {
                let message = match &item.kind {
                    OfflineActionKind::CancelScheduled { .. } => error.to_owned(),
                    _ => errors::friendly_action_error(failure_prompt(&item.kind), error),
                };
                core.error(Some(chat.clone()), message);
            }
            false
        }
        OfflineFlushEffect::KeepAndStopFlush => true,
        OfflineFlushEffect::FailMessageAndRemove => {
            if let OfflineActionKind::SendMessage { message_id } = &item.kind {
                let err = error.unwrap_or("Message could not be sent");
                outgoing::fail(core, chat, message_id, err);
            }
            let _ = core.checked(core.store.delete_offline_action(item.id));
            false
        }
        OfflineFlushEffect::RollbackStarAndRemove => {
            if let OfflineActionKind::SetStarred {
                message_id,
                starred,
                ..
            } = &item.kind
            {
                let _ = core.checked(core.store.set_starred(chat, message_id, !starred));
                core.emit_message(chat, message_id);
            }
            let _ = core.checked(core.store.delete_offline_action(item.id));
            if let Some(error) = error {
                core.error(
                    Some(chat.clone()),
                    errors::friendly_action_error(failure_prompt(&item.kind), error),
                );
            }
            false
        }
    }
}

pub(crate) async fn flush_offline_queue_with<C, F, Fut>(
    core: Arc<Core>,
    is_connected: C,
    mut exec: F,
) where
    C: Fn() -> bool,
    F: FnMut(ChatId, OfflineActionKind, Option<(wa::Message, u32)>) -> Fut,
    Fut: Future<Output = OfflineExecResult>,
{
    let Some(_guard) = core.begin_offline_flush() else {
        return;
    };
    let Some(items) = core.checked(core.store.list_offline_actions()) else {
        return;
    };
    for item in items {
        if !is_connected() {
            break;
        }
        let chat = core.resolve_merged(&item.chat_id);
        let payload = match &item.kind {
            OfflineActionKind::SendMessage { message_id } => {
                let Some(message_opt) = core.checked(core.store.get_message(&chat, message_id))
                else {
                    break;
                };
                let Some(message) = message_opt else {
                    let _ = core.checked(core.store.delete_offline_action(item.id));
                    continue;
                };
                if message.deleted
                    || !matches!(message.receipt, ReceiptState::Pending | ReceiptState::Failed)
                {
                    let _ = core.checked(core.store.delete_offline_action(item.id));
                    continue;
                }
                let Some(raw_opt) = core.checked(core.store.get_raw_message(&chat, message_id))
                else {
                    break;
                };
                let Some(raw) = raw_opt else {
                    apply_flush_effect(
                        &core,
                        &item,
                        &chat,
                        OfflineFlushEffect::FailMessageAndRemove,
                        Some("Message data is unavailable"),
                    );
                    continue;
                };
                let Ok(proto) = whatsapp_rust::waproto::codec::message_decode(&raw) else {
                    apply_flush_effect(
                        &core,
                        &item,
                        &chat,
                        OfflineFlushEffect::FailMessageAndRemove,
                        Some("Message data is invalid"),
                    );
                    continue;
                };
                let ephemeral = core
                    .get_chat(&chat)
                    .map_or(0, |summary| summary.ephemeral_expiration);
                Some((proto, ephemeral))
            }
            _ => None,
        };
        let category = action_category(&item.kind);
        let result = exec(chat.clone(), item.kind.clone(), payload).await;
        let chat = core.resolve_merged(&chat);
        let stop = match result {
            OfflineExecResult::Succeeded => {
                let stop = apply_flush_effect(
                    &core,
                    &item,
                    &chat,
                    step_offline_flush(category, OfflineFlushEvent::Succeeded),
                    None,
                );
                if let OfflineActionKind::SendMessage { message_id } = &item.kind
                    && core
                        .get_message(&chat, message_id)
                        .is_some_and(|m| matches!(m.receipt, ReceiptState::Pending | ReceiptState::Failed))
                {
                    core.receipts(&chat, std::slice::from_ref(message_id), ReceiptState::Sent);
                }
                stop
            }
            OfflineExecResult::Rejected(err) => {
                let effect = step_offline_flush(category, OfflineFlushEvent::TerminalError);
                apply_flush_effect(&core, &item, &chat, effect, Some(&err))
            }
            OfflineExecResult::Indeterminate(err) => {
                let attempts = core
                    .checked(core.store.record_offline_action_attempt(item.id, &err))
                    .unwrap_or(MAX_OFFLINE_ATTEMPTS);
                let effect = step_offline_flush(
                    category,
                    OfflineFlushEvent::TransientError { attempts },
                );
                let msg = if matches!(effect, OfflineFlushEffect::RemoveRow) {
                    "Couldn't confirm cancellation of a queued scheduled message. It may still be sent."
                } else {
                    &err
                };
                apply_flush_effect(&core, &item, &chat, effect, Some(msg))
            }
            OfflineExecResult::Failed(err) => {
                let event = if is_transient_offline_error(&err) {
                    let attempts = core
                        .checked(core.store.record_offline_action_attempt(item.id, &err))
                        .unwrap_or(MAX_OFFLINE_ATTEMPTS);
                    OfflineFlushEvent::TransientError { attempts }
                } else {
                    OfflineFlushEvent::TerminalError
                };
                let effect = step_offline_flush(category, event);
                apply_flush_effect(&core, &item, &chat, effect, Some(&err))
            }
        };
        if stop {
            break;
        }
    }
}

fn build_target(
    chat: &ChatId,
    message_id: &MessageId,
    from_me: bool,
    wire_sender: Option<&str>,
) -> Result<(Jid, whatsapp_rust::MessageId, Option<Jid>), String> {
    let address = jid_of(chat.as_str())?;
    let wire_id = whatsapp_rust::MessageId::new(message_id.as_str()).map_err(|e| e.to_string())?;
    let sender = if from_me {
        None
    } else {
        wire_sender.and_then(jid::parse)
    };
    Ok((address, wire_id, sender))
}

async fn execute_offline_action(
    client: &Client,
    chat: &ChatId,
    kind: &OfflineActionKind,
    payload: Option<(wa::Message, u32)>,
) -> OfflineExecResult {
    match kind {
        OfflineActionKind::SendMessage { message_id } => {
            let Some((proto, ephemeral)) = payload else {
                return OfflineExecResult::Failed("Message data is unavailable".to_owned());
            };
            match outgoing::send(Some(client), chat, message_id, proto, ephemeral).await {
                Ok(()) => OfflineExecResult::Succeeded,
                Err(err) => OfflineExecResult::Failed(err),
            }
        }
        OfflineActionKind::DeleteMessageForMe {
            message_id,
            timestamp,
            from_me,
            wire_sender,
        } => {
            let (address, wire_id, sender) =
                match build_target(chat, message_id, *from_me, wire_sender.as_deref()) {
                    Ok(target) => target,
                    Err(err) => return OfflineExecResult::Failed(err),
                };
            let target = match MessageRef::new(&address, wire_id, sender.as_ref(), *from_me) {
                Ok(target) => target,
                Err(err) => return OfflineExecResult::Failed(err.to_string()),
            };
            match client
                .chat_actions()
                .delete_message_for_me(&target, true, Some(*timestamp))
                .await
            {
                Ok(()) => OfflineExecResult::Succeeded,
                Err(err) => OfflineExecResult::Failed(err.to_string()),
            }
        }
        OfflineActionKind::ClearChat { delete_starred } => {
            let address = match jid_of(chat.as_str()) {
                Ok(address) => address,
                Err(err) => return OfflineExecResult::Failed(err),
            };
            let options = ClearChatOptions::default().with_starred_messages(if *delete_starred {
                StarredMessages::Delete
            } else {
                StarredMessages::Keep
            });
            match client
                .chat_actions()
                .clear_chat_with_options(&address, options, None)
                .await
            {
                Ok(()) => OfflineExecResult::Succeeded,
                Err(err) => OfflineExecResult::Failed(err.to_string()),
            }
        }
        OfflineActionKind::DeleteChat => {
            let address = match jid_of(chat.as_str()) {
                Ok(address) => address,
                Err(err) => return OfflineExecResult::Failed(err),
            };
            match client.chat_actions().delete_chat(&address, true, None).await {
                Ok(()) => OfflineExecResult::Succeeded,
                Err(err) => OfflineExecResult::Failed(err.to_string()),
            }
        }
        OfflineActionKind::SetStarred {
            message_id,
            starred,
            from_me,
            wire_sender,
        } => {
            let (address, wire_id, sender) =
                match build_target(chat, message_id, *from_me, wire_sender.as_deref()) {
                    Ok(target) => target,
                    Err(err) => return OfflineExecResult::Failed(err),
                };
            let target = match MessageRef::new(&address, wire_id, sender.as_ref(), *from_me) {
                Ok(target) => target,
                Err(err) => return OfflineExecResult::Failed(err.to_string()),
            };
            let actions = client.chat_actions();
            let result = if *starred {
                actions.star_message(&target).await
            } else {
                actions.unstar_message(&target).await
            };
            match result {
                Ok(()) => OfflineExecResult::Succeeded,
                Err(err) => OfflineExecResult::Failed(err.to_string()),
            }
        }
        OfflineActionKind::CancelScheduled {
            message_id,
            reveal_key_id,
        } => {
            let (address, wire_id, _) = match build_target(chat, message_id, true, None) {
                Ok(target) => target,
                Err(err) => return OfflineExecResult::Failed(err),
            };
            let target = match MessageRef::new(&address, wire_id, None, true) {
                Ok(target) => target,
                Err(err) => return OfflineExecResult::Failed(err.to_string()),
            };
            match client.scheduled().unschedule(&target, reveal_key_id).await {
                Ok(result) => match result.acknowledgement {
                    ScheduledAcknowledgement::Accepted => OfflineExecResult::Succeeded,
                    ScheduledAcknowledgement::Rejected { code } => {
                        tracing::warn!(code = %code, "server rejected queued scheduled cancel");
                        OfflineExecResult::Rejected(
                            "WhatsApp didn't cancel this scheduled message.".to_owned(),
                        )
                    }
                    _ => OfflineExecResult::Indeterminate(
                        "server did not confirm queued scheduled cancel".to_owned(),
                    ),
                },
                Err(err) => OfflineExecResult::Failed(err.to_string()),
            }
        }
    }
}

pub async fn flush_offline_queue(core: Arc<Core>, client: Arc<Client>) {
    let check_client = client.clone();
    flush_offline_queue_with(
        core,
        move || check_client.is_socket_connected(),
        move |chat, kind, payload| {
            let client = client.clone();
            async move { execute_offline_action(&client, &chat, &kind, payload).await }
        },
    )
    .await;
}

#[cfg(test)]
mod tests;
