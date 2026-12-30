use super::*;
use whatsapp_rust::{MessageRef, ScheduledAcknowledgement, ScheduledError};

fn format_window(seconds: u64) -> String {
    if seconds >= 86_400 {
        let days = seconds / 86_400;
        if days == 1 {
            "1 day".to_owned()
        } else {
            format!("{days} days")
        }
    } else if seconds >= 3_600 {
        let hours = seconds / 3_600;
        if hours == 1 {
            "1 hour".to_owned()
        } else {
            format!("{hours} hours")
        }
    } else if seconds >= 60 {
        let minutes = seconds / 60;
        if minutes == 1 {
            "1 minute".to_owned()
        } else {
            format!("{minutes} minutes")
        }
    } else {
        format!("{seconds} seconds")
    }
}

pub fn schedule_error_message(error: &ScheduledError) -> String {
    match error {
        ScheduledError::OutsideWindow { min, max } => format!(
            "Choose a time between {} and {} from now",
            format_window(*min),
            format_window(*max)
        ),
        ScheduledError::Disabled => "Scheduled messages aren't available for your account yet".to_owned(),
        ScheduledError::MediaDisabled => {
            "Scheduling photos and videos isn't available for your account yet".to_owned()
        }
        ScheduledError::UnsupportedChat => "Scheduled messages aren't available in this chat".to_owned(),
        ScheduledError::UnsupportedMessage => "Only text messages can be scheduled".to_owned(),
        ScheduledError::AccountChanged => "Reconnect to WhatsApp to schedule a message".to_owned(),
        ScheduledError::InvalidTimestamp => "Choose a valid date and time".to_owned(),
        other => errors::friendly_action_error(
            "Couldn't schedule the message. Try again.",
            &other.to_string(),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishEvent {
    Accepted,
    Rejected,
    Indeterminate,
    ErrorBeforeHandoff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishEffect {
    SetState(ScheduledState),
    RemoveRow,
    EmitOutcome(ScheduledSendOutcome),
}

pub fn step_publish(
    state: ScheduledState,
    event: PublishEvent,
) -> (Option<ScheduledState>, Vec<PublishEffect>) {
    match (state, event) {
        (ScheduledState::Publishing, PublishEvent::Accepted) => (
            Some(ScheduledState::Scheduled),
            vec![
                PublishEffect::SetState(ScheduledState::Scheduled),
                PublishEffect::EmitOutcome(ScheduledSendOutcome::Scheduled),
            ],
        ),
        (ScheduledState::Publishing, PublishEvent::Rejected) => (
            Some(ScheduledState::Rejected),
            vec![
                PublishEffect::SetState(ScheduledState::Rejected),
                PublishEffect::RemoveRow,
                PublishEffect::EmitOutcome(ScheduledSendOutcome::Failed),
            ],
        ),
        (ScheduledState::Publishing, PublishEvent::Indeterminate) => (
            Some(ScheduledState::Unconfirmed),
            vec![
                PublishEffect::SetState(ScheduledState::Unconfirmed),
                PublishEffect::EmitOutcome(ScheduledSendOutcome::Unconfirmed),
            ],
        ),
        (ScheduledState::Publishing, PublishEvent::ErrorBeforeHandoff) => (
            None,
            vec![
                PublishEffect::RemoveRow,
                PublishEffect::EmitOutcome(ScheduledSendOutcome::Failed),
            ],
        ),
        (other, _) => (Some(other), Vec::new()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelEvent {
    Accepted,
    Rejected,
    Indeterminate,
    ErrorBeforeHandoff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelNotice {
    Cancelled,
    NotCancelled,
    Unconfirmed,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelEffect {
    SetState(ScheduledState),
    RemoveRow,
    Notice(CancelNotice),
}

pub fn step_cancel(
    state: ScheduledState,
    event: CancelEvent,
) -> (Option<ScheduledState>, Vec<CancelEffect>) {
    match event {
        CancelEvent::Accepted => (
            None,
            vec![CancelEffect::RemoveRow, CancelEffect::Notice(CancelNotice::Cancelled)],
        ),
        CancelEvent::Rejected => (
            Some(state),
            vec![CancelEffect::Notice(CancelNotice::NotCancelled)],
        ),
        CancelEvent::Indeterminate => (
            Some(ScheduledState::Unconfirmed),
            vec![
                CancelEffect::SetState(ScheduledState::Unconfirmed),
                CancelEffect::Notice(CancelNotice::Unconfirmed),
            ],
        ),
        CancelEvent::ErrorBeforeHandoff => (
            Some(state),
            vec![CancelEffect::Notice(CancelNotice::Error)],
        ),
    }
}

pub fn emit_scheduled(core: &Core, chat: Option<&ChatId>) {
    let items = core
        .checked(core.store.list_scheduled_messages(chat))
        .unwrap_or_default();
    core.emit(BackendEvent::ScheduledMessagesLoaded(items));
}

fn emit_outcome(core: &Core, chat: &ChatId, outcome: ScheduledSendOutcome) {
    core.emit(BackendEvent::ScheduleSendResult {
        chat: chat.clone(),
        outcome,
    });
}

fn apply_publish_effects(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    effects: &[PublishEffect],
) {
    for effect in effects {
        match effect {
            PublishEffect::SetState(state) => {
                let _ = core
                    .checked(core.store.update_scheduled_state(id, *state));
            }
            PublishEffect::RemoveRow => {
                let _ = core.checked(core.store.delete_scheduled_message(id));
            }
            PublishEffect::EmitOutcome(outcome) => emit_outcome(core, chat, *outcome),
        }
    }
}

pub(crate) fn build_scheduled_message(
    text: &str,
    mut context: Option<wa::ContextInfo>,
    ephemeral: u32,
) -> wa::Message {
    if ephemeral > 0 {
        context
            .get_or_insert_with(wa::ContextInfo::default)
            .expiration = Some(ephemeral);
    }
    super::outgoing::text_message(text, context)
}

#[allow(clippy::too_many_arguments)]
pub async fn schedule_send(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    text: String,
    send_at: i64,
    reply_to: Option<MessageId>,
    reply_chat: Option<ChatId>,
    mentions: Vec<Mention>,
) {
    let chat = core.resolve_merged(&chat);
    let text = text.trim().to_owned();
    if text.is_empty() {
        core.error(Some(chat.clone()), "Type a message to schedule");
        emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "schedule the message");
        emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat.clone()), "Invalid chat address");
        emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
        return;
    };
    let Ok(send_ts) = u64::try_from(send_at) else {
        core.error(Some(chat.clone()), "Choose a valid date and time");
        emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
        return;
    };
    let mut context = super::outgoing::reply_context(&core, &chat, reply_to.as_ref(), reply_chat.as_ref());
    let wires: Vec<String> = mentions.iter().filter_map(|m| m.wire.clone()).collect();
    if !wires.is_empty() {
        context
            .get_or_insert_with(wa::ContextInfo::default)
            .mentioned_jid = wires;
    }
    let ephemeral = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let message = build_scheduled_message(&text, context, ephemeral);
    let mut prepared = match client.scheduled().prepare(&address, message, send_ts) {
        Ok(prepared) => prepared,
        Err(error) => {
            tracing::warn!(error = %error, "could not prepare scheduled message");
            core.error(Some(chat.clone()), schedule_error_message(&error));
            emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
            return;
        }
    };
    let message_id = match prepared.message_ref() {
        Ok(reference) => MessageId::new(reference.id().as_str()),
        Err(error) => {
            core.error(
                Some(chat.clone()),
                errors::friendly_action_error("Couldn't schedule the message. Try again.", &error.to_string()),
            );
            emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
            return;
        }
    };
    let reveal_key_id = prepared.reveal_key_id().to_owned();
    let reveal_key = prepared.reveal_key().as_bytes().to_vec();
    let item = ScheduledMessageItem {
        id: message_id.clone(),
        chat_id: chat.clone(),
        preview: text,
        send_at,
        reveal_key_id,
        reveal_key,
        created_at: now(),
        state: ScheduledState::Publishing,
        ephemeral_expiration: ephemeral,
    };
    if core
        .checked(core.store.save_scheduled_message(&item))
        .is_none()
    {
        core.error(
            Some(chat.clone()),
            "Couldn't save the scheduled message. Check your storage and try again.",
        );
        emit_outcome(&core, &chat, ScheduledSendOutcome::Failed);
        return;
    }
    emit_scheduled(&core, None);
    let event = match prepared.publish().await {
        Ok(result) => match result.acknowledgement {
            ScheduledAcknowledgement::Accepted => PublishEvent::Accepted,
            ScheduledAcknowledgement::Rejected { code } => {
                tracing::warn!(code = %code, "server rejected scheduled message");
                PublishEvent::Rejected
            }
            _ => PublishEvent::Indeterminate,
        },
        Err(error) => {
            tracing::warn!(error = %error, "could not publish scheduled message");
            core.error(Some(chat.clone()), schedule_error_message(&error));
            PublishEvent::ErrorBeforeHandoff
        }
    };
    let (_, effects) = step_publish(ScheduledState::Publishing, event);
    let explicit_message = match event {
        PublishEvent::Rejected => {
            Some("WhatsApp didn't accept this scheduled message.".to_owned())
        }
        _ => None,
    };
    if let Some(message) = explicit_message {
        core.error(Some(chat.clone()), message);
    }
    if event == PublishEvent::Indeterminate {
        core.emit(BackendEvent::Toast {
            message: "Couldn't confirm. It may still be sent.".to_owned(),
            is_error: true,
        });
    }
    apply_publish_effects(&core, &chat, &message_id, &effects);
    emit_scheduled(&core, None);
    if event == PublishEvent::Accepted {
        core.emit(BackendEvent::Toast {
            message: "Message scheduled".to_owned(),
            is_error: false,
        });
    }
}

pub async fn cancel_scheduled(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let Some(item) = core.checked(core.store.get_scheduled_message(&id)).flatten() else {
        core.error(Some(chat), "That scheduled message is no longer available");
        return;
    };
    if item.chat_id != chat {
        core.error(Some(chat), "That scheduled message is no longer available");
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "cancel the scheduled message");
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let Ok(wire_id) = whatsapp_rust::MessageId::new(id.as_str()) else {
        core.error(Some(chat), "That scheduled message is no longer available");
        return;
    };
    let target = match MessageRef::new(&address, wire_id, None, true) {
        Ok(target) => target,
        Err(error) => {
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't cancel the scheduled message. Try again.", &error.to_string()),
            );
            return;
        }
    };
    let (event, error_text) = match client
        .scheduled()
        .unschedule(&target, &item.reveal_key_id)
        .await
    {
        Ok(result) => match result.acknowledgement {
            ScheduledAcknowledgement::Accepted => (CancelEvent::Accepted, None),
            ScheduledAcknowledgement::Rejected { code } => {
                tracing::warn!(code = %code, "server rejected scheduled cancel");
                (CancelEvent::Rejected, None)
            }
            _ => (CancelEvent::Indeterminate, None),
        },
        Err(error) => {
            tracing::warn!(error = %error, "could not cancel scheduled message");
            (
                CancelEvent::ErrorBeforeHandoff,
                Some(errors::friendly_action_error(
                    "Couldn't cancel the scheduled message. Try again.",
                    &error.to_string(),
                )),
            )
        }
    };
    let (_, effects) = step_cancel(item.state, event);
    for effect in effects {
        match effect {
            CancelEffect::SetState(state) => {
                let _ = core.checked(core.store.update_scheduled_state(&id, state));
            }
            CancelEffect::RemoveRow => {
                let _ = core.checked(core.store.delete_scheduled_message(&id));
            }
            CancelEffect::Notice(notice) => match notice {
                CancelNotice::Cancelled => core.emit(BackendEvent::Toast {
                    message: "Scheduled message cancelled".to_owned(),
                    is_error: false,
                }),
                CancelNotice::NotCancelled => {
                    core.error(Some(chat.clone()), "WhatsApp didn't cancel this scheduled message.");
                }
                CancelNotice::Unconfirmed => {
                    core.error(
                        Some(chat.clone()),
                        "Couldn't confirm the cancellation. It may still be sent.",
                    );
                }
                CancelNotice::Error => {
                    let message = error_text
                        .clone()
                        .unwrap_or_else(|| "Couldn't cancel the scheduled message. Try again.".to_owned());
                    core.error(Some(chat.clone()), message);
                }
            },
        }
    }
    emit_scheduled(&core, None);
}

pub fn scheduled_posted(core: &Core, reveal_key_id: &str, was_posted: bool) {
    let item = core
        .checked(core.store.get_scheduled_by_reveal(reveal_key_id))
        .flatten();
    if was_posted {
        if let Some(item) = &item {
            let chat_id = core.resolve_merged(&item.chat_id);
            if core.get_message(&chat_id, &item.id).is_none() {
                let msg_ts = if item.send_at > 0 {
                    item.send_at
                } else {
                    core.effective_now()
                };
                let ephemeral_expiration = item.ephemeral_expiration;
                let ephemeral_start = if ephemeral_expiration > 0 {
                    msg_ts
                } else {
                    0
                };
                let msg = MessageItem {
                    id: item.id.clone(),
                    chat_id,
                    sender_id: UserId::new(core.own().id()),
                    sender_name: "You".to_owned(),
                    outgoing: true,
                    timestamp: msg_ts,
                    seq: 0,
                    kind: MessageKind::Text(item.preview.clone()),
                    reply_to: None,
                    reactions: Vec::new(),
                    receipt: ReceiptState::Sent,
                    edited: false,
                    deleted: false,
                    starred: false,
                    forwarded: false,
                    mentions: Vec::new(),
                    view_once: false,
                    view_once_opened: false,
                    kept: false,
                    ephemeral_expiration,
                    ephemeral_start,
                    link_preview: None,
                    label_ids: Vec::new(),
                };
                let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(
                    &wa::Message::text(&item.preview),
                );
                let _ = core.insert_message_with_chat(
                    msg,
                    Some(&encoded),
                    false,
                    |summary, saved| {
                        if saved.timestamp >= summary.last_message_ts {
                            set_last(summary, saved);
                            summary.unread_count = 0;
                        }
                    },
                );
            }
        }
        if core
            .checked(core.store.delete_scheduled_by_reveal(reveal_key_id))
            .unwrap_or(false)
        {
            emit_scheduled(core, None);
        }
    } else {
        let chat_id = item.as_ref().map(|item| core.resolve_merged(&item.chat_id));
        if let Some(item) = item
            && core
                .checked(
                    core.store
                        .update_scheduled_state(&item.id, ScheduledState::Rejected),
                )
                .unwrap_or(false)
        {
            emit_scheduled(core, None);
        }
        core.error(chat_id, "A scheduled message couldn't be sent");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_state_machine_handles_every_ack_and_failure() {
        let (state, effects) =
            step_publish(ScheduledState::Publishing, PublishEvent::Accepted);
        assert_eq!(state, Some(ScheduledState::Scheduled));
        assert!(effects.contains(&PublishEffect::SetState(ScheduledState::Scheduled)));
        assert!(effects.contains(&PublishEffect::EmitOutcome(ScheduledSendOutcome::Scheduled)));

        let (state, effects) =
            step_publish(ScheduledState::Publishing, PublishEvent::Indeterminate);
        assert_eq!(state, Some(ScheduledState::Unconfirmed));
        assert!(effects.contains(&PublishEffect::SetState(ScheduledState::Unconfirmed)));
        assert!(effects.contains(&PublishEffect::EmitOutcome(ScheduledSendOutcome::Unconfirmed)));
        assert!(!effects.contains(&PublishEffect::RemoveRow));

        let (state, effects) =
            step_publish(ScheduledState::Publishing, PublishEvent::Rejected);
        assert_eq!(state, Some(ScheduledState::Rejected));
        assert!(effects.contains(&PublishEffect::SetState(ScheduledState::Rejected)));
        assert!(effects.contains(&PublishEffect::RemoveRow));
        assert!(effects.contains(&PublishEffect::EmitOutcome(ScheduledSendOutcome::Failed)));

        let (state, effects) = step_publish(
            ScheduledState::Publishing,
            PublishEvent::ErrorBeforeHandoff,
        );
        assert_eq!(state, None);
        assert!(effects.contains(&PublishEffect::RemoveRow));
    }

    #[test]
    fn cancel_state_machine_keeps_row_on_uncertain_and_rejected() {
        let (state, effects) = step_cancel(ScheduledState::Scheduled, CancelEvent::Accepted);
        assert_eq!(state, None);
        assert!(effects.contains(&CancelEffect::RemoveRow));
        assert!(effects.contains(&CancelEffect::Notice(CancelNotice::Cancelled)));

        let (state, effects) = step_cancel(ScheduledState::Scheduled, CancelEvent::Rejected);
        assert_eq!(state, Some(ScheduledState::Scheduled));
        assert!(effects.contains(&CancelEffect::Notice(CancelNotice::NotCancelled)));
        assert!(!effects.contains(&CancelEffect::RemoveRow));

        let (state, effects) = step_cancel(ScheduledState::Scheduled, CancelEvent::Indeterminate);
        assert_eq!(state, Some(ScheduledState::Unconfirmed));
        assert!(effects.contains(&CancelEffect::SetState(ScheduledState::Unconfirmed)));
        assert!(effects.contains(&CancelEffect::Notice(CancelNotice::Unconfirmed)));
        assert!(!effects.contains(&CancelEffect::RemoveRow));

        let (state, effects) =
            step_cancel(ScheduledState::Scheduled, CancelEvent::ErrorBeforeHandoff);
        assert_eq!(state, Some(ScheduledState::Scheduled));
        assert!(effects.contains(&CancelEffect::Notice(CancelNotice::Error)));
        assert!(!effects.contains(&CancelEffect::RemoveRow));
    }

    #[test]
    fn schedule_errors_are_friendly() {
        assert_eq!(
            schedule_error_message(&ScheduledError::OutsideWindow {
                min: 600,
                max: 1_209_600
            }),
            "Choose a time between 10 minutes and 14 days from now"
        );
        assert_eq!(
            schedule_error_message(&ScheduledError::Disabled),
            "Scheduled messages aren't available for your account yet"
        );
        assert_eq!(
            schedule_error_message(&ScheduledError::UnsupportedChat),
            "Scheduled messages aren't available in this chat"
        );
        assert_eq!(
            schedule_error_message(&ScheduledError::UnsupportedMessage),
            "Only text messages can be scheduled"
        );
        assert!(schedule_error_message(&ScheduledError::AccountChanged).contains("Reconnect"));
    }

    #[test]
    fn scheduled_posted_removes_row_and_reports_failure_status() {
        use crate::storage::{ChatStore, SqliteChatStore};
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = crate::bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-sched-fail-test-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let item = ScheduledMessageItem {
            id: MessageId::new("S1"),
            chat_id: chat.clone(),
            preview: "later".into(),
            send_at: 9_999_999_999,
            reveal_key_id: "rk1".into(),
            reveal_key: vec![1; 32],
            created_at: 1,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 0,
        };
        store.save_scheduled_message(&item).unwrap();
        scheduled_posted(&core, "rk1", false);
        let remaining = store.list_scheduled_messages(None).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].state, ScheduledState::Rejected);
        assert_eq!(remaining[0].preview, "later");
        assert!(store.get_message(&chat, &MessageId::new("S1")).unwrap().is_none());
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ScheduledMessagesLoaded(items)
                if items.len() == 1
                    && items[0].state == ScheduledState::Rejected
                    && items[0].preview == "later"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { chat: Some(c), message }
                if c == &chat && message == "A scheduled message couldn't be sent"
        )));
    }

    #[test]
    fn scheduled_posted_true_inserts_history_message_and_deletes_row() {
        use crate::storage::{ChatStore, SqliteChatStore};
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = crate::bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-sched-ok-test-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let item = ScheduledMessageItem {
            id: MessageId::new("S2"),
            chat_id: chat.clone(),
            preview: "on time".into(),
            send_at: 9_999_999_999,
            reveal_key_id: "rk2".into(),
            reveal_key: vec![2; 32],
            created_at: 1,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 0,
        };
        store.save_scheduled_message(&item).unwrap();
        scheduled_posted(&core, "rk2", true);
        assert!(store.list_scheduled_messages(None).unwrap().is_empty());
        let saved = store.get_message(&chat, &MessageId::new("S2")).unwrap().unwrap();
        assert!(saved.outgoing);
        assert_eq!(saved.receipt, ReceiptState::Sent);
        assert_eq!(saved.kind, MessageKind::Text("on time".into()));
        assert_eq!(saved.timestamp, 9_999_999_999);
        assert_eq!(saved.ephemeral_expiration, 0);
        assert_eq!(saved.ephemeral_start, 0);
        assert!(store.get_raw_message(&chat, &MessageId::new("S2")).unwrap().is_some());
        let summary = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(summary.last_message_preview, "on time");
        assert_eq!(summary.unread_count, 0);
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::MessageUpserted(msg) if msg.id == MessageId::new("S2")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
        )));
    }

    #[tokio::test]
    async fn schedule_offline_reports_friendly_error_and_failure_outcome() {
        let rig = crate::whatsapp::test_support::Rig::new();
        schedule_send(
            rig.core.clone(),
            None,
            ChatId::new("15550001111@s.whatsapp.net"),
            "later".into(),
            9_999_999_999,
            None,
            None,
            Vec::new(),
        )
        .await;
        let events = rig.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("offline")
        )), "{events:?}");
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ScheduleSendResult {
                outcome: ScheduledSendOutcome::Failed,
                ..
            }
        )));
    }

    #[test]
    fn startup_conversion_keeps_reveal_key_and_marks_publishing_unconfirmed() {
        use crate::storage::{ChatStore, SqliteChatStore};
        let store = SqliteChatStore::open_in_memory().unwrap();
        let item = ScheduledMessageItem {
            id: MessageId::new("S1"),
            chat_id: ChatId::new("c"),
            preview: "later".into(),
            send_at: 1,
            reveal_key_id: "rk1".into(),
            reveal_key: vec![9; 32],
            created_at: 1,
            state: ScheduledState::Publishing,
            ephemeral_expiration: 0,
        };
        store.save_scheduled_message(&item).unwrap();
        assert_eq!(store.mark_publishing_scheduled_unconfirmed().unwrap(), 1);
        let loaded = store.get_scheduled_message(&MessageId::new("S1")).unwrap().unwrap();
        assert_eq!(loaded.state, ScheduledState::Unconfirmed);
        assert_eq!(loaded.reveal_key, vec![9; 32]);
    }

    #[test]
    fn scheduled_posted_uses_send_at_and_inherits_chat_ephemeral_expiration() {
        use crate::storage::{ChatStore, SqliteChatStore};
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = crate::bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-sched-eph-test-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let mut summary = core.blank_chat(&chat);
        summary.ephemeral_expiration = 0;
        store.upsert_chat(&summary).unwrap();
        let past_send_at = now() - 120;
        let item = ScheduledMessageItem {
            id: MessageId::new("S3"),
            chat_id: chat.clone(),
            preview: "disappearing".into(),
            send_at: past_send_at,
            reveal_key_id: "rk3".into(),
            reveal_key: vec![3; 32],
            created_at: past_send_at - 600,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 86_400,
        };
        store.save_scheduled_message(&item).unwrap();
        scheduled_posted(&core, "rk3", true);
        let saved = store.get_message(&chat, &MessageId::new("S3")).unwrap().unwrap();
        assert_eq!(saved.timestamp, past_send_at);
        assert_eq!(saved.ephemeral_expiration, 86_400);
        assert_eq!(saved.ephemeral_start, past_send_at);
    }
}
