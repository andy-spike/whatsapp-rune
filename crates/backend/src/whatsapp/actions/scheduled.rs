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

pub fn emit_scheduled(core: &Core, chat: Option<&ChatId>) {
    let items = core
        .checked(core.store.list_scheduled_messages(chat))
        .unwrap_or_default();
    core.emit(BackendEvent::ScheduledMessagesLoaded(items));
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
        core.error(Some(chat), "Type a message to schedule");
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "schedule the message");
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let Ok(send_ts) = u64::try_from(send_at) else {
        core.error(Some(chat), "Choose a valid date and time");
        return;
    };
    let mut context = super::outgoing::reply_context(&core, &chat, reply_to.as_ref(), reply_chat.as_ref());
    let wires: Vec<String> = mentions.iter().filter_map(|m| m.wire.clone()).collect();
    if !wires.is_empty() {
        context
            .get_or_insert_with(wa::ContextInfo::default)
            .mentioned_jid = wires;
    }
    let message = super::outgoing::text_message(&text, context);
    let mut prepared = match client.scheduled().prepare(&address, message, send_ts) {
        Ok(prepared) => prepared,
        Err(error) => {
            tracing::warn!(error = %error, "could not prepare scheduled message");
            core.error(Some(chat), schedule_error_message(&error));
            return;
        }
    };
    let message_id = match prepared.message_ref() {
        Ok(reference) => MessageId::new(reference.id().as_str()),
        Err(error) => {
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't schedule the message. Try again.", &error.to_string()),
            );
            return;
        }
    };
    let reveal_key_id = prepared.reveal_key_id().to_owned();
    let reveal_key = prepared.reveal_key().as_bytes().to_vec();
    match prepared.publish().await {
        Ok(result) => match result.acknowledgement {
            ScheduledAcknowledgement::Accepted => {
                let item = ScheduledMessageItem {
                    id: message_id,
                    chat_id: chat.clone(),
                    preview: text,
                    send_at,
                    reveal_key_id,
                    reveal_key,
                    created_at: now(),
                };
                if core
                    .checked(core.store.save_scheduled_message(&item))
                    .is_some()
                {
                    emit_scheduled(&core, None);
                    core.emit(BackendEvent::Toast {
                        message: "Message scheduled".to_owned(),
                        is_error: false,
                    });
                }
            }
            ScheduledAcknowledgement::Rejected { code } => {
                tracing::warn!(code = %code, "server rejected scheduled message");
                core.error(
                    Some(chat),
                    "WhatsApp didn't accept this scheduled message. Try again.",
                );
            }
            _ => {
                core.error(
                    Some(chat),
                    "Couldn't confirm the scheduled message. Try again.",
                );
            }
        },
        Err(error) => {
            tracing::warn!(error = %error, "could not publish scheduled message");
            core.error(Some(chat), schedule_error_message(&error));
        }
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
    match client
        .scheduled()
        .unschedule(&target, &item.reveal_key_id)
        .await
    {
        Ok(result) => match result.acknowledgement {
            ScheduledAcknowledgement::Accepted => {
                if core
                    .checked(core.store.delete_scheduled_message(&id))
                    .is_some()
                {
                    emit_scheduled(&core, None);
                    core.emit(BackendEvent::Toast {
                        message: "Scheduled message cancelled".to_owned(),
                        is_error: false,
                    });
                }
            }
            ScheduledAcknowledgement::Rejected { code } => {
                tracing::warn!(code = %code, "server rejected scheduled cancel");
                core.error(
                    Some(chat),
                    "WhatsApp didn't cancel this scheduled message. Try again.",
                );
            }
            _ => {
                core.error(
                    Some(chat),
                    "Couldn't confirm the cancellation. Try again.",
                );
            }
        },
        Err(error) => {
            tracing::warn!(error = %error, "could not cancel scheduled message");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't cancel the scheduled message. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub fn scheduled_posted(core: &Core, reveal_key_id: &str, was_posted: bool) {
    if core
        .checked(core.store.delete_scheduled_by_reveal(reveal_key_id))
        .unwrap_or(false)
    {
        emit_scheduled(core, None);
    }
    if !was_posted {
        core.error(None, "A scheduled message couldn't be sent");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let dir = std::env::temp_dir().join(format!("wr-sched-test-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let item = ScheduledMessageItem {
            id: MessageId::new("S1"),
            chat_id: chat,
            preview: "later".into(),
            send_at: 9_999_999_999,
            reveal_key_id: "rk1".into(),
            reveal_key: vec![1; 32],
            created_at: 1,
        };
        store.save_scheduled_message(&item).unwrap();
        scheduled_posted(&core, "rk1", false);
        assert!(store.list_scheduled_messages(None).unwrap().is_empty());
        let mut events = Vec::new();
        app.drain_events(&mut events);
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message == "A scheduled message couldn't be sent"
        )));
    }

    #[tokio::test]
    async fn schedule_offline_reports_friendly_error() {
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
    }
}
