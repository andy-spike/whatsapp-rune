use super::*;
use crate::storage::{
    OfflineActionKind, OfflineMessageRange, OfflineMessageRangeKey, OfflineQueueItem,
    PendingReadReceiptRow,
};
use whatsapp_rust::ScheduledAcknowledgement;

mod intent;
pub(crate) use self::intent::*;

pub const MAX_OFFLINE_ATTEMPTS: u32 = 5;
const OFFLINE_FLUSH_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
const EXPIRED_OFFLINE_SEND_ERROR: &str =
    "A disappearing message expired before it could be sent.";

pub(crate) fn capture_chat_message_range(core: &Core, chat: &ChatId) -> Option<OfflineMessageRange> {
    let recent = core
        .checked(core.store.list_messages(chat, None, 20))
        .unwrap_or_default();
    let latest = recent.last();
    let last_system_message_timestamp = recent
        .iter()
        .rev()
        .find(|m| matches!(m.kind, MessageKind::System(_)))
        .map(|m| m.timestamp);
    let chat_last_ts = core.get_chat(chat).map_or(0, |summary| summary.last_message_ts);
    let last_message_timestamp = latest.map_or(0, |m| m.timestamp).max(chat_last_ts);
    if last_message_timestamp <= 0 && latest.is_none() {
        return None;
    }
    let messages = latest
        .map(|msg| {
            vec![OfflineMessageRangeKey {
                message_id: msg.id.clone(),
                from_me: msg.outgoing,
                wire_sender: (!msg.outgoing).then(|| core.wire_sender(msg)),
                timestamp: msg.timestamp,
            }]
        })
        .unwrap_or_default();
    Some(OfflineMessageRange {
        last_message_timestamp,
        last_system_message_timestamp,
        messages,
    })
}

pub(crate) fn to_wa_message_range(
    address: &Jid,
    range: &OfflineMessageRange,
) -> whatsapp_rust::SyncActionMessageRange {
    let parsed: Vec<(whatsapp_rust::MessageId, Option<Jid>, bool, i64)> = range
        .messages
        .iter()
        .filter_map(|key| {
            let wire_id = whatsapp_rust::MessageId::new(key.message_id.as_str()).ok()?;
            let sender = if key.from_me {
                None
            } else {
                key.wire_sender.as_deref().and_then(jid::parse)
            };
            Some((wire_id, sender, key.from_me, key.timestamp))
        })
        .collect();
    let refs = parsed.iter().filter_map(|(wire_id, sender, from_me, ts)| {
        MessageRef::new(address, wire_id.clone(), sender.as_ref(), *from_me)
            .ok()
            .map(|reference| (reference, *ts))
    });
    whatsapp_rust::message_range(
        range.last_message_timestamp,
        range.last_system_message_timestamp,
        refs,
    )
}

pub(crate) fn best_message_range(rows: &[PendingReadReceiptRow]) -> Option<OfflineMessageRange> {
    rows.iter()
        .filter_map(|row| row.message_range.as_ref())
        .max_by_key(|range| range.last_message_timestamp)
        .cloned()
}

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
) -> Result<CancelScheduledOutcome, String> {
    let wire_id = whatsapp_rust::MessageId::new(item.id.as_str()).map_err(|e| e.to_string())?;
    let target = MessageRef::new(address, wire_id, None, true).map_err(|e| e.to_string())?;
    client
        .scheduled()
        .unschedule(&target, &item.reveal_key_id)
        .await
        .map(|result| classify_scheduled_ack(&result.acknowledgement))
        .map_err(|e| e.to_string())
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
        | OfflineActionKind::DeleteChat
        | OfflineActionKind::MarkPlayed { .. } => OfflineActionCategory::GenericRemote,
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
        OfflineActionKind::MarkPlayed { .. } => {
            "Couldn't mark the voice message as played. Try again."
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
            if let OfflineActionKind::SendMessage { message_id, .. } = &item.kind {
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

struct SendingGuard<'a> {
    core: &'a Core,
    id: String,
    armed: bool,
}

impl<'a> SendingGuard<'a> {
    fn insert(core: &'a Core, id: &MessageId, chat: &ChatId) -> Self {
        lock(&core.sending).insert(id.0.clone(), chat.clone());
        Self {
            core,
            id: id.0.clone(),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SendingGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            lock(&self.core.sending).remove(&self.id);
        }
    }
}

pub(crate) fn clear_queued_offline_sends(core: &Core, chat: &ChatId) {
    let resolved = core.resolve_merged(chat);
    let Some(items) = core.checked(core.store.list_offline_actions()) else {
        return;
    };
    for item in items {
        if matches!(item.kind, OfflineActionKind::SendMessage { .. })
            && core.resolve_merged(&item.chat_id) == resolved
        {
            let _ = core.checked(core.store.delete_offline_action(item.id));
        }
    }
}

enum PassOutcome {
    Complete,
    StoppedTransient,
    StoppedOther,
}

async fn run_offline_flush_pass<C, F, Fut>(
    core: &Core,
    is_connected: &C,
    epoch: u64,
    exec: &mut F,
) -> PassOutcome
where
    C: Fn() -> bool,
    F: FnMut(
        ChatId,
        OfflineActionKind,
        Option<(wa::Message, u32)>,
        Option<OfflineMessageRange>,
    ) -> Fut,
    Fut: Future<Output = OfflineExecResult>,
{
    let Some(items) = core.checked(core.store.list_offline_actions()) else {
        return PassOutcome::StoppedOther;
    };
    for item in items {
        if core.is_fenced(epoch) || !is_connected() {
            return PassOutcome::StoppedOther;
        }
        if core.is_offline_id_claimed(item.id) {
            continue;
        }
        let chat = core.resolve_merged(&item.chat_id);
        let payload = match &item.kind {
            OfflineActionKind::SendMessage { message_id, .. } => {
                let Some(message_opt) = core.checked(core.store.get_message(&chat, message_id))
                else {
                    return PassOutcome::StoppedOther;
                };
                let Some(message) = message_opt else {
                    core.finish_interactive_response(message_id, false);
                    if core
                        .get_chat(&chat)
                        .is_some_and(|summary| summary.ephemeral_expiration > 0)
                    {
                        core.error(Some(chat.clone()), EXPIRED_OFFLINE_SEND_ERROR);
                    }
                    let _ = core.checked(core.store.delete_offline_action(item.id));
                    continue;
                };
                if message.deleted
                    || !matches!(message.receipt, ReceiptState::Pending | ReceiptState::Failed)
                {
                    core.finish_interactive_response(message_id, !message.deleted);
                    let _ = core.checked(core.store.delete_offline_action(item.id));
                    continue;
                }
                if lock(&core.sending).contains_key(message_id.as_str()) {
                    continue;
                }
                if message.ephemeral_expiration > 0 {
                    let current = core.effective_now();
                    let start = if message.ephemeral_start > 0 {
                        message.ephemeral_start
                    } else {
                        message.timestamp
                    };
                    if start > 0
                        && current.saturating_sub(start) >= i64::from(message.ephemeral_expiration)
                    {
                        apply_flush_effect(
                            core,
                            &item,
                            &chat,
                            OfflineFlushEffect::FailMessageAndRemove,
                            Some(EXPIRED_OFFLINE_SEND_ERROR),
                        );
                        continue;
                    }
                    if core.checked(core.store.set_message_timestamp(&chat, message_id, current))
                        == Some(true)
                    {
                        core.emit_message(&chat, message_id);
                    }
                }
                let Some(raw_opt) = core.checked(core.store.get_raw_message(&chat, message_id))
                else {
                    return PassOutcome::StoppedOther;
                };
                let Some(raw) = raw_opt else {
                    apply_flush_effect(
                        core,
                        &item,
                        &chat,
                        OfflineFlushEffect::FailMessageAndRemove,
                        Some("Message data is unavailable"),
                    );
                    continue;
                };
                let Ok(proto) = whatsapp_rust::waproto::codec::message_decode(&raw) else {
                    apply_flush_effect(
                        core,
                        &item,
                        &chat,
                        OfflineFlushEffect::FailMessageAndRemove,
                        Some("Message data is invalid"),
                    );
                    continue;
                };
                let chat_ephemeral = core
                    .get_chat(&chat)
                    .map_or(0, |summary| summary.ephemeral_expiration);
                let ephemeral = if message.ephemeral_expiration > 0 {
                    message.ephemeral_expiration
                } else {
                    chat_ephemeral
                };
                if message.ephemeral_expiration != ephemeral
                    && core.checked(core.store.set_message_ephemeral_expiration(
                        &chat,
                        message_id,
                        ephemeral,
                    )) == Some(true)
                {
                    core.emit_message(&chat, message_id);
                }
                Some((proto, ephemeral))
            }
            _ => None,
        };
        let mut sending_guard = match &item.kind {
            OfflineActionKind::SendMessage { message_id, .. } => {
                Some(SendingGuard::insert(core, message_id, &chat))
            }
            _ => None,
        };
        if let OfflineActionKind::SendMessage {
            message_id,
            handed_to_socket: false,
        } = &item.kind
        {
            let upgraded = OfflineActionKind::SendMessage {
                message_id: message_id.clone(),
                handed_to_socket: true,
            };
            let _ = core.checked(core.store.enqueue_offline_action(&chat, &upgraded, now()));
        }
        let category = action_category(&item.kind);
        let result = exec(
            chat.clone(),
            item.kind.clone(),
            payload,
            item.message_range.clone(),
        )
        .await;
        if core.is_fenced(epoch) {
            return PassOutcome::StoppedOther;
        }
        let chat = core.resolve_merged(&chat);
        let stop = match result {
            OfflineExecResult::Succeeded => {
                if let OfflineActionKind::SendMessage { message_id, .. } = &item.kind {
                    core.finish_interactive_response(message_id, true);
                    let still_awaiting = {
                        let _guard = lock(&core.writes);
                        let awaiting = core.get_message(&chat, message_id).is_some_and(|m| {
                            !m.deleted
                                && matches!(m.receipt, ReceiptState::Pending | ReceiptState::Failed)
                        });
                        if awaiting {
                            lock(&core.sending).insert(message_id.0.clone(), chat.clone());
                        } else {
                            let _ = core.checked(core.store.delete_offline_action(item.id));
                        }
                        awaiting
                    };
                    if still_awaiting && let Some(guard) = sending_guard.as_mut() {
                        guard.disarm();
                    }
                    false
                } else {
                    apply_flush_effect(
                        core,
                        &item,
                        &chat,
                        step_offline_flush(category, OfflineFlushEvent::Succeeded),
                        None,
                    )
                }
            }
            OfflineExecResult::Rejected(err) => {
                let effect = step_offline_flush(category, OfflineFlushEvent::TerminalError);
                apply_flush_effect(core, &item, &chat, effect, Some(&err))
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
                apply_flush_effect(core, &item, &chat, effect, Some(msg))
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
                apply_flush_effect(core, &item, &chat, effect, Some(&err))
            }
        };
        if stop {
            return PassOutcome::StoppedTransient;
        }
    }
    PassOutcome::Complete
}

pub(crate) async fn flush_offline_queue_with_backoff<C, F, Fut>(
    core: Arc<Core>,
    is_connected: C,
    retry_delays: &[Duration],
    mut exec: F,
) where
    C: Fn() -> bool,
    F: FnMut(
        ChatId,
        OfflineActionKind,
        Option<(wa::Message, u32)>,
        Option<OfflineMessageRange>,
    ) -> Fut,
    Fut: Future<Output = OfflineExecResult>,
{
    core.request_offline_flush();
    let Some(mut guard) = core.begin_offline_flush() else {
        return;
    };
    let epoch = core.wipe_epoch();
    let mut backoff_index = 0usize;
    loop {
        if core.is_fenced(epoch) || !is_connected() {
            break;
        }
        let _ = core.take_offline_flush_requested();
        match run_offline_flush_pass(&core, &is_connected, epoch, &mut exec).await {
            PassOutcome::Complete => {
                backoff_index = 0;
                if core.take_offline_flush_requested()
                    && is_connected()
                    && !core.is_fenced(epoch)
                {
                    continue;
                }
                drop(guard);
                if !core.take_offline_flush_requested()
                    || core.is_fenced(epoch)
                    || !is_connected()
                {
                    return;
                }
                guard = match core.begin_offline_flush() {
                    Some(next) => next,
                    None => {
                        core.request_offline_flush();
                        match core.begin_offline_flush() {
                            Some(next) => next,
                            None => return,
                        }
                    }
                };
            }
            PassOutcome::StoppedTransient => {
                let Some(delay) = retry_delays.get(backoff_index).copied() else {
                    break;
                };
                backoff_index += 1;
                tokio::time::sleep(delay).await;
                if core.is_fenced(epoch) || !is_connected() {
                    break;
                }
            }
            PassOutcome::StoppedOther => break,
        }
    }
}

#[cfg(test)]
pub(crate) async fn flush_offline_queue_with<C, F, Fut>(
    core: Arc<Core>,
    is_connected: C,
    exec: F,
) where
    C: Fn() -> bool,
    F: FnMut(
        ChatId,
        OfflineActionKind,
        Option<(wa::Message, u32)>,
        Option<OfflineMessageRange>,
    ) -> Fut,
    Fut: Future<Output = OfflineExecResult>,
{
    flush_offline_queue_with_backoff(core, is_connected, &[], exec).await;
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
    message_range: Option<OfflineMessageRange>,
) -> OfflineExecResult {
    match kind {
        OfflineActionKind::SendMessage { message_id, .. } => {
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
            let wa_range = message_range
                .as_ref()
                .map(|range| to_wa_message_range(&address, range));
            match client
                .chat_actions()
                .clear_chat_with_options(&address, options, wa_range)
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
            let wa_range = message_range
                .as_ref()
                .map(|range| to_wa_message_range(&address, range));
            match client
                .chat_actions()
                .delete_chat(&address, true, wa_range)
                .await
            {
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
        OfflineActionKind::MarkPlayed { message_id, sender_jid } => execute_mark_played(client, chat, message_id, sender_jid.as_deref()).await,
    }
}

pub async fn flush_offline_queue(core: Arc<Core>, client: Arc<Client>) {
    let check_client = client.clone();
    flush_offline_queue_with_backoff(
        core,
        move || check_client.is_socket_connected(),
        &OFFLINE_FLUSH_RETRY_DELAYS,
        move |chat, kind, payload, message_range| {
            let client = client.clone();
            async move {
                execute_offline_action(&client, &chat, &kind, payload, message_range).await
            }
        },
    )
    .await;
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_wave5;
