use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::ingest;
use crate::whatsapp::outgoing;
use crate::whatsapp::test_support::*;
use std::sync::Mutex;
use whatsapp_rust::types::events::ServerAck;

fn sqlite_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join(format!(
            "wr-offline-wave5-{}-{}",
            std::process::id(),
            now()
        )),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

#[tokio::test]
async fn flush_tracks_sending_guards_fence_and_silences_non_ephemeral_missing() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: MessageId::new("CLEARED-MSG"),
                handed_to_socket: false,
            },
            1,
        )
        .unwrap();
    let send = outgoing::text(&core, &chat, "track".into(), None, Vec::new()).unwrap();
    lock(&core.sending).remove(send.id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: send.id.clone(),
                handed_to_socket: false,
            },
            2,
        )
        .unwrap();
    let (started, started_rx) = tokio::sync::oneshot::channel::<()>();
    let started = Arc::new(Mutex::new(Some(started)));
    let task = tokio::spawn({
        let (c, id, s) = (core.clone(), send.id.clone(), started.clone());
        async move {
            flush_offline_queue_with(c.clone(), || true, move |_, _, _, _| {
                let (c, id, s) = (c.clone(), id.clone(), s.clone());
                async move {
                    assert!(lock(&c.sending).contains_key(id.as_str()));
                    if let Some(tx) = lock(&s).take() {
                        let _ = tx.send(());
                    }
                    std::future::pending::<OfflineExecResult>().await
                }
            })
            .await;
        }
    });
    started_rx.await.unwrap();
    assert!(lock(&core.sending).contains_key(send.id.as_str()));
    task.abort();
    let _ = task.await;
    assert!(!lock(&core.sending).contains_key(send.id.as_str()));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(
        e,
        BackendEvent::Error { message, .. } if message == EXPIRED_OFFLINE_SEND_ERROR
    )));
    let fence_core = core.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, _, _, _| {
        let fence_core = fence_core.clone();
        async move {
            fence_core.advance_wipe_epoch();
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(
        store.get_message(&chat, &send.id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    assert_eq!(store.list_offline_actions().unwrap().len(), 1);
    let deliver_msg = outgoing::text(&core, &chat, "fenced".into(), None, Vec::new()).unwrap();
    let d_id = deliver_msg.id.clone();
    lock(&core.sending).insert(d_id.0.clone(), chat.clone());
    let fence_core = core.clone();
    let phase = outgoing::deliver_with(core.clone(), deliver_msg, move |_, _, _, _| async move {
        fence_core.advance_wipe_epoch();
        Err("connection reset".to_owned())
    })
    .await;
    assert!(matches!(phase, outgoing::DeliveryPhase::Failed { .. }));
    assert!(!lock(&core.sending).contains_key(d_id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &d_id).unwrap());
    assert_eq!(
        store.get_message(&chat, &d_id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    app.drain_events(&mut events);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, BackendEvent::Toast { .. } | BackendEvent::Error { .. }))
    );
}

#[tokio::test]
async fn h1_flush_skips_inflight_and_keeps_pending_until_server_ack() {
    let (core, store, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let inflight = outgoing::text(&core, &chat, "awaiting ack".into(), None, Vec::new()).unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: inflight.id.clone(),
                handed_to_socket: false,
            },
            1,
        )
        .unwrap();
    let queued = outgoing::text(&core, &chat, "ready to flush".into(), None, Vec::new()).unwrap();
    lock(&core.sending).remove(queued.id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: queued.id.clone(),
                handed_to_socket: false,
            },
            2,
        )
        .unwrap();

    let flushed = Arc::new(Mutex::new(Vec::new()));
    let flushed_exec = flushed.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let flushed = flushed_exec.clone();
        async move {
            lock(&flushed).push(kind);
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(
        *lock(&flushed),
        vec![OfflineActionKind::SendMessage {
            message_id: queued.id.clone(),
            handed_to_socket: false,
        }]
    );
    assert!(lock(&core.sending).contains_key(inflight.id.as_str()));
    assert!(lock(&core.sending).contains_key(queued.id.as_str()));
    assert_eq!(store.list_offline_actions().unwrap().len(), 2);
    assert_eq!(
        store.get_message(&chat, &queued.id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );

    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id(queued.id.0.clone())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .build(),
    );
    assert!(!lock(&core.sending).contains_key(queued.id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &queued.id).unwrap());
    assert_eq!(
        store.get_message(&chat, &queued.id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
}
