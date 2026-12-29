use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::outgoing;
use crate::whatsapp::test_support::*;
use std::sync::Mutex;

fn sqlite_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join(format!(
            "wr-offline-actions-{}-{}",
            std::process::id(),
            now()
        )),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

#[test]
fn transient_offline_error_classifier_matches_expected_tokens() {
    for err in [
        NOT_CONNECTED,
        "Not connected",
        "not_connected",
        "socket disconnected",
        "device offline",
        "request timed out",
        "read timeout",
        "broken pipe",
        "connection reset by peer",
        "connection refused",
        "connection closed",
        "transport failure",
        "socket write error",
        "channel closed",
        "EOF",
        "unexpected eof while reading",
    ] {
        assert!(is_transient_offline_error(err), "expected transient: {err}");
    }
    for err in [
        "forbidden 403",
        "bad-request",
        "invalid recipient",
        "geofence denied",
        "thereof unknown",
        "not-authorized",
    ] {
        assert!(!is_transient_offline_error(err), "expected terminal: {err}");
    }
}

#[test]
fn step_offline_flush_covers_all_categories_and_events() {
    for category in [
        OfflineActionCategory::SendMessage,
        OfflineActionCategory::SetStarred,
        OfflineActionCategory::CancelScheduled,
        OfflineActionCategory::GenericRemote,
    ] {
        assert_eq!(
            step_offline_flush(category, OfflineFlushEvent::Succeeded),
            OfflineFlushEffect::RemoveRow
        );
        assert_eq!(
            step_offline_flush(
                category,
                OfflineFlushEvent::TransientError {
                    attempts: MAX_OFFLINE_ATTEMPTS - 1
                }
            ),
            OfflineFlushEffect::KeepAndStopFlush
        );
    }
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::SendMessage,
            OfflineFlushEvent::TransientError {
                attempts: MAX_OFFLINE_ATTEMPTS
            }
        ),
        OfflineFlushEffect::FailMessageAndRemove
    );
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::SendMessage,
            OfflineFlushEvent::TerminalError
        ),
        OfflineFlushEffect::FailMessageAndRemove
    );
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::SetStarred,
            OfflineFlushEvent::TransientError {
                attempts: MAX_OFFLINE_ATTEMPTS
            }
        ),
        OfflineFlushEffect::RollbackStarAndRemove
    );
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::SetStarred,
            OfflineFlushEvent::TerminalError
        ),
        OfflineFlushEffect::RollbackStarAndRemove
    );
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::CancelScheduled,
            OfflineFlushEvent::TerminalError
        ),
        OfflineFlushEffect::RemoveRow
    );
    assert_eq!(
        step_offline_flush(
            OfflineActionCategory::GenericRemote,
            OfflineFlushEvent::TransientError {
                attempts: MAX_OFFLINE_ATTEMPTS
            }
        ),
        OfflineFlushEffect::RemoveRow
    );
}

#[tokio::test]
async fn deliver_with_queues_on_transient_error_and_fails_on_terminal_or_missing_raw() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let queued = outgoing::text(&core, &chat, "queue me".into(), None, Vec::new()).unwrap();
    let queued_id = queued.id.clone();
    lock(&core.sending).insert(queued_id.0.clone(), chat.clone());
    outgoing::deliver_with(core.clone(), queued, |_, _, _, _| async {
        Err("connection reset".to_owned())
    })
    .await;
    assert!(!lock(&core.sending).contains_key(queued_id.as_str()));
    assert_eq!(
        store.get_message(&chat, &queued_id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    assert!(store.has_queued_offline_send(&chat, &queued_id).unwrap());

    let terminal = outgoing::text(&core, &chat, "fail me".into(), None, Vec::new()).unwrap();
    let terminal_id = terminal.id.clone();
    outgoing::deliver_with(core.clone(), terminal, |_, _, _, _| async {
        Err("forbidden 403".to_owned())
    })
    .await;
    assert_eq!(
        store.get_message(&chat, &terminal_id).unwrap().unwrap().receipt,
        ReceiptState::Failed
    );
    assert!(!store.has_queued_offline_send(&chat, &terminal_id).unwrap());

    let no_raw = MessageItem {
        id: MessageId::new("NO-RAW"),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: now(),
        seq: 0,
        kind: MessageKind::Text("no raw".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_message(&no_raw).unwrap();
    outgoing::deliver_with(
        core,
        outgoing::Delivery {
            chat: chat.clone(),
            id: MessageId::new("NO-RAW"),
            message: wa::Message::text("no raw"),
        },
        |_, _, _, _| async { Err("offline".to_owned()) },
    )
    .await;
    assert_eq!(
        store
            .get_message(&chat, &MessageId::new("NO-RAW"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Failed
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false } if message.contains("queued")
    )));
}

#[tokio::test]
async fn flush_offline_queue_processes_all_kinds_in_fifo_order() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&core, &chat, "hello queued".into(), None, Vec::new()).unwrap();
    let send_id = delivery.id.clone();
    store
        .save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("SCH-1"),
            chat_id: chat.clone(),
            preview: "later".into(),
            send_at: now() + 3600,
            reveal_key_id: "rk-1".into(),
            reveal_key: vec![1],
            created_at: now(),
            state: ScheduledState::Scheduled,
        })
        .unwrap();
    let actions = vec![
        OfflineActionKind::SendMessage {
            message_id: send_id.clone(),
        },
        OfflineActionKind::DeleteMessageForMe {
            message_id: MessageId::new("DEL-1"),
            timestamp: 100,
            from_me: true,
            wire_sender: None,
        },
        OfflineActionKind::ClearChat {
            delete_starred: false,
        },
        OfflineActionKind::SetStarred {
            message_id: send_id.clone(),
            starred: true,
            from_me: true,
            wire_sender: None,
        },
        OfflineActionKind::CancelScheduled {
            message_id: MessageId::new("SCH-1"),
            reveal_key_id: "rk-1".into(),
        },
        OfflineActionKind::DeleteChat,
    ];
    for (idx, kind) in actions.iter().enumerate() {
        store
            .enqueue_offline_action(&chat, kind, 100 + idx as i64)
            .unwrap();
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_exec = seen.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _| {
        let seen = seen_exec.clone();
        async move {
            lock(&seen).push(kind);
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&seen), actions);
    assert!(store.list_offline_actions().unwrap().is_empty());
    assert_eq!(
        store.get_message(&chat, &send_id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
    assert!(store.list_scheduled_messages(None).unwrap().is_empty());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
}

#[tokio::test]
async fn flush_stops_on_transient_retries_and_rolls_back_at_limit_or_terminal() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let send = outgoing::text(&core, &chat, "retry".into(), None, Vec::new()).unwrap();
    let star = outgoing::text(&core, &chat, "star".into(), None, Vec::new()).unwrap();
    store.set_starred(&chat, &star.id, true).unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: send.id.clone(),
            },
            10,
        )
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SetStarred {
                message_id: star.id.clone(),
                starred: true,
                from_me: true,
                wire_sender: None,
            },
            11,
        )
        .unwrap();
    let guard = core.begin_offline_flush().expect("guard acquired");
    assert!(core.begin_offline_flush().is_none());
    drop(guard);

    for expected_attempts in 1..MAX_OFFLINE_ATTEMPTS {
        let calls = Arc::new(Mutex::new(0usize));
        let calls_exec = calls.clone();
        flush_offline_queue_with(core.clone(), || true, move |_, _, _| {
            let calls = calls_exec.clone();
            async move {
                *lock(&calls) += 1;
                OfflineExecResult::Failed("timed out".to_owned())
            }
        })
        .await;
        assert_eq!(*lock(&calls), 1);
        let items = store.list_offline_actions().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].attempts, expected_attempts);
    }

    let first_call = Arc::new(Mutex::new(0usize));
    let first_exec = first_call.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _| {
        let first_call = first_exec.clone();
        async move {
            *lock(&first_call) += 1;
            match kind {
                OfflineActionKind::SendMessage { .. } => {
                    OfflineExecResult::Failed("timed out".to_owned())
                }
                OfflineActionKind::SetStarred { .. } => {
                    OfflineExecResult::Failed("forbidden 403".to_owned())
                }
                _ => OfflineExecResult::Succeeded,
            }
        }
    })
    .await;
    assert_eq!(*lock(&first_call), 2);
    assert!(store.list_offline_actions().unwrap().is_empty());
    assert_eq!(
        store.get_message(&chat, &send.id).unwrap().unwrap().receipt,
        ReceiptState::Failed
    );
    assert!(!store.get_message(&chat, &star.id).unwrap().unwrap().starred);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == star.id && !msg.starred
    )));
}

#[tokio::test]
async fn flush_skips_sent_or_missing_and_stops_when_disconnected() {
    let (core, store, _) = sqlite_core();
    let chat = ChatId::new(ANA);
    let sent = outgoing::text(&core, &chat, "already sent".into(), None, Vec::new()).unwrap();
    store
        .update_receipt(&chat, &sent.id, ReceiptState::Sent)
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: sent.id.clone(),
            },
            1,
        )
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: MessageId::new("GONE"),
            },
            2,
        )
        .unwrap();
    let executed = Arc::new(Mutex::new(0usize));
    let exec_count = executed.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, _, _| {
        let exec_count = exec_count.clone();
        async move {
            *lock(&exec_count) += 1;
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&executed), 0);
    assert!(store.list_offline_actions().unwrap().is_empty());

    store
        .enqueue_offline_action(&chat, &OfflineActionKind::DeleteChat, 3)
        .unwrap();
    let exec_count = executed.clone();
    flush_offline_queue_with(core, || false, move |_, _, _| {
        let exec_count = exec_count.clone();
        async move {
            *lock(&exec_count) += 1;
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&executed), 0);
    assert_eq!(store.list_offline_actions().unwrap().len(), 1);
}

#[tokio::test]
async fn flush_cancel_scheduled_handles_rejected_and_indeterminate() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    for id in ["SCH-R", "SCH-I"] {
        store
            .save_scheduled_message(&ScheduledMessageItem {
                id: MessageId::new(id),
                chat_id: chat.clone(),
                preview: "p".into(),
                send_at: now() + 3600,
                reveal_key_id: format!("rk-{id}"),
                reveal_key: vec![1],
                created_at: now(),
                state: ScheduledState::Scheduled,
            })
            .unwrap();
    }
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::CancelScheduled {
                message_id: MessageId::new("SCH-R"),
                reveal_key_id: "rk-SCH-R".into(),
            },
            1,
        )
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::CancelScheduled {
                message_id: MessageId::new("SCH-I"),
                reveal_key_id: "rk-SCH-I".into(),
            },
            2,
        )
        .unwrap();
    for _ in 0..MAX_OFFLINE_ATTEMPTS {
        flush_offline_queue_with(core.clone(), || true, |_, kind, _| async move {
            match kind {
                OfflineActionKind::CancelScheduled { message_id, .. }
                    if message_id.as_str() == "SCH-R" =>
                {
                    OfflineExecResult::Rejected(
                        "WhatsApp didn't cancel this scheduled message.".to_owned(),
                    )
                }
                _ => OfflineExecResult::Indeterminate("unconfirmed".to_owned()),
            }
        })
        .await;
    }
    assert!(store.list_offline_actions().unwrap().is_empty());
    assert_eq!(store.list_scheduled_messages(None).unwrap().len(), 2);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("didn't cancel")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("confirm cancellation")
    )));
}
