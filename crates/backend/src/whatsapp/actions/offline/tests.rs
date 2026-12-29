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
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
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
        flush_offline_queue_with(core.clone(), || true, move |_, _, _, _| {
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
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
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
    flush_offline_queue_with(core.clone(), || true, move |_, _, _, _| {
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
    flush_offline_queue_with(core, || false, move |_, _, _, _| {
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
        flush_offline_queue_with(core.clone(), || true, |_, kind, _, _| async move {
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

#[tokio::test]
async fn flush_reruns_when_requested_during_active_flush_and_passes_ranges() {
    let (core, store, _) = sqlite_core();
    let chat = ChatId::new(ANA);
    let range = OfflineMessageRange {
        last_message_timestamp: 1_700_000_500,
        last_system_message_timestamp: Some(1_700_000_400),
        messages: vec![OfflineMessageRangeKey {
            message_id: MessageId::new("M-LATEST"),
            from_me: true,
            wire_sender: None,
            timestamp: 1_700_000_500,
        }],
    };
    let wa_range = to_wa_message_range(&jid_of(ANA).unwrap(), &range);
    assert_eq!(wa_range.last_message_timestamp, Some(1_700_000_500));
    assert_eq!(wa_range.last_system_message_timestamp, Some(1_700_000_400));
    assert_eq!(wa_range.messages.len(), 1);
    assert_eq!(
        wa_range.messages[0]
            .key
            .as_option()
            .and_then(|k| k.id.as_deref()),
        Some("M-LATEST")
    );
    store
        .enqueue_offline_action_with_range(
            &chat,
            &OfflineActionKind::ClearChat {
                delete_starred: false,
            },
            Some(&range),
            1,
        )
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_exec = seen.clone();
    let core_exec = core.clone();
    let store_exec = store.clone();
    let chat_exec = chat.clone();
    let second_range = range.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, item_range| {
        let seen = seen_exec.clone();
        let core_exec = core_exec.clone();
        let store_exec = store_exec.clone();
        let chat_exec = chat_exec.clone();
        let second_range = second_range.clone();
        async move {
            let mut log = lock(&seen);
            log.push((kind.clone(), item_range));
            if log.len() == 1 {
                store_exec
                    .enqueue_offline_action_with_range(
                        &chat_exec,
                        &OfflineActionKind::DeleteChat,
                        Some(&second_range),
                        2,
                    )
                    .unwrap();
                core_exec.request_offline_flush();
            }
            OfflineExecResult::Succeeded
        }
    })
    .await;
    let log = lock(&seen);
    assert_eq!(log.len(), 2);
    assert_eq!(
        log[0],
        (
            OfflineActionKind::ClearChat {
                delete_starred: false
            },
            Some(range.clone())
        )
    );
    assert_eq!(log[1], (OfflineActionKind::DeleteChat, Some(range)));
    assert!(store.list_offline_actions().unwrap().is_empty());

    let older_row = PendingReadReceiptRow {
        id: 1,
        chat_id: chat.clone(),
        sender_jid: None,
        message_ids: vec!["a".into()],
        message_range: Some(OfflineMessageRange {
            last_message_timestamp: 100,
            last_system_message_timestamp: None,
            messages: Vec::new(),
        }),
        created_at: 1,
    };
    let newer_row = PendingReadReceiptRow {
        id: 2,
        chat_id: chat,
        sender_jid: None,
        message_ids: vec!["b".into()],
        message_range: Some(OfflineMessageRange {
            last_message_timestamp: 250,
            last_system_message_timestamp: Some(200),
            messages: Vec::new(),
        }),
        created_at: 2,
    };
    assert_eq!(
        best_message_range(&[older_row, newer_row]).map(|r| r.last_message_timestamp),
        Some(250)
    );
}

#[tokio::test]
async fn flush_backoff_retries_transient_error_and_stops_when_fenced() {
    let (core, store, _) = sqlite_core();
    let chat = ChatId::new(ANA);
    store
        .enqueue_offline_action(&chat, &OfflineActionKind::DeleteChat, 1)
        .unwrap();
    let calls = Arc::new(Mutex::new(0usize));
    let calls_exec = calls.clone();
    flush_offline_queue_with_backoff(
        core.clone(),
        || true,
        &[Duration::from_millis(1), Duration::from_millis(1)],
        move |_, _, _, _| {
            let calls = calls_exec.clone();
            async move {
                let mut count = lock(&calls);
                *count += 1;
                if *count == 1 {
                    OfflineExecResult::Failed("timed out".to_owned())
                } else {
                    OfflineExecResult::Succeeded
                }
            }
        },
    )
    .await;
    assert_eq!(*lock(&calls), 2);
    assert!(store.list_offline_actions().unwrap().is_empty());

    store
        .enqueue_offline_action(&chat, &OfflineActionKind::DeleteChat, 2)
        .unwrap();
    let fenced_calls = Arc::new(Mutex::new(0usize));
    let fenced_exec = fenced_calls.clone();
    let fence_core = core.clone();
    flush_offline_queue_with_backoff(
        core,
        || true,
        &[Duration::from_millis(1)],
        move |_, _, _, _| {
            let fenced_exec = fenced_exec.clone();
            let fence_core = fence_core.clone();
            async move {
                *lock(&fenced_exec) += 1;
                fence_core.advance_wipe_epoch();
                OfflineExecResult::Failed("timed out".to_owned())
            }
        },
    )
    .await;
    assert_eq!(*lock(&fenced_calls), 1);
}

#[tokio::test]
async fn flush_reports_expired_disappearing_send_and_refreshes_live_one() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.ephemeral_expiration = 60;
    store.upsert_chat(&summary).unwrap();

    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: MessageId::new("PURGED-EXP"),
            },
            1,
        )
        .unwrap();
    let expired = outgoing::text(&core, &chat, "too late".into(), None, Vec::new()).unwrap();
    let old_ts = core.effective_now() - 120;
    store
        .set_message_timestamp(&chat, &expired.id, old_ts)
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: expired.id.clone(),
            },
            2,
        )
        .unwrap();

    let live = outgoing::text(&core, &chat, "still fresh".into(), None, Vec::new()).unwrap();
    let fresh_old_ts = core.effective_now() - 20;
    store
        .set_message_timestamp(&chat, &live.id, fresh_old_ts)
        .unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: live.id.clone(),
            },
            3,
        )
        .unwrap();

    let sent = Arc::new(Mutex::new(Vec::new()));
    let sent_exec = sent.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let sent = sent_exec.clone();
        async move {
            lock(&sent).push(kind);
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(
        *lock(&sent),
        vec![OfflineActionKind::SendMessage {
            message_id: live.id.clone()
        }]
    );
    assert!(store.list_offline_actions().unwrap().is_empty());
    let refreshed = store.get_message(&chat, &live.id).unwrap().unwrap();
    assert!(refreshed.timestamp > fresh_old_ts);
    assert_eq!(refreshed.receipt, ReceiptState::Sent);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                BackendEvent::Error { chat: Some(c), message }
                    if c == &chat && message == EXPIRED_OFFLINE_SEND_ERROR
            ))
            .count(),
        2
    );
}

#[tokio::test]
async fn flush_tracks_sending_guards_fence_and_silences_non_ephemeral_missing() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.enqueue_offline_action(&chat, &OfflineActionKind::SendMessage { message_id: MessageId::new("CLEARED-MSG") }, 1).unwrap();
    let send = outgoing::text(&core, &chat, "track".into(), None, Vec::new()).unwrap();
    store.enqueue_offline_action(&chat, &OfflineActionKind::SendMessage { message_id: send.id.clone() }, 2).unwrap();
    let (started, started_rx) = tokio::sync::oneshot::channel::<()>();
    let started = Arc::new(Mutex::new(Some(started)));
    let task = tokio::spawn({
        let (c, id, s) = (core.clone(), send.id.clone(), started.clone());
        async move {
            flush_offline_queue_with(c.clone(), || true, move |_, _, _, _| {
                let (c, id, s) = (c.clone(), id.clone(), s.clone());
                async move {
                    assert!(lock(&c.sending).contains_key(id.as_str()));
                    if let Some(tx) = lock(&s).take() { let _ = tx.send(()); }
                    std::future::pending::<OfflineExecResult>().await
                }
            }).await;
        }
    });
    started_rx.await.unwrap();
    assert!(lock(&core.sending).contains_key(send.id.as_str()));
    task.abort();
    let _ = task.await;
    assert!(!lock(&core.sending).contains_key(send.id.as_str()));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Error { message, .. } if message == EXPIRED_OFFLINE_SEND_ERROR)));
    let fence_core = core.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, _, _, _| {
        let fence_core = fence_core.clone();
        async move { fence_core.advance_wipe_epoch(); OfflineExecResult::Succeeded }
    }).await;
    assert_eq!(store.get_message(&chat, &send.id).unwrap().unwrap().receipt, ReceiptState::Pending);
    assert_eq!(store.list_offline_actions().unwrap().len(), 1);
    let deliver_msg = outgoing::text(&core, &chat, "fenced".into(), None, Vec::new()).unwrap();
    let d_id = deliver_msg.id.clone();
    lock(&core.sending).insert(d_id.0.clone(), chat.clone());
    let fence_core = core.clone();
    let phase = outgoing::deliver_with(core.clone(), deliver_msg, move |_, _, _, _| async move {
        fence_core.advance_wipe_epoch();
        Err("connection reset".to_owned())
    }).await;
    assert!(matches!(phase, outgoing::DeliveryPhase::Failed { .. }));
    assert!(!lock(&core.sending).contains_key(d_id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &d_id).unwrap());
    assert_eq!(store.get_message(&chat, &d_id).unwrap().unwrap().receipt, ReceiptState::Pending);
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Toast { .. } | BackendEvent::Error { .. })));
}
