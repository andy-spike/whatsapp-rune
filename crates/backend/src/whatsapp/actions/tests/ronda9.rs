use super::*;
use crate::bridge::{self, OutgoingMediaKind};
use crate::domain::{
    AlbumItem, ChatKind, ChatPin, ChatSummary, MessageId, MessageItem, MessageKind, ReceiptState,
    UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::outgoing::{self, AlbumTransport, DeliveryPhase, MediaUploader, UploadFields};
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use whatsapp_rust::download::MediaType;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store, app)
}

fn tiny_image(path: &std::path::Path, rgb: [u8; 3]) -> PathBuf {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb(rgb));
    img.save(path).unwrap();
    path.to_path_buf()
}

fn sample_chat(chat: &ChatId) -> ChatSummary {
    ChatSummary {
        id: chat.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: 0,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration: 60,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
    }
}

fn sample_msg(chat: &ChatId, id: &str, ts: i64, expiration: u32, start: i64) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: expiration,
        ephemeral_start: start,
        link_preview: None,
        label_ids: Vec::new(),
    }
}

#[tokio::test]
async fn h3_offline_flush_preserves_queue_row_when_sending_drained_mid_exec() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&core, &chat, "survive disconnect".into(), None, Vec::new())
        .expect("outgoing delivery");
    let message_id = delivery.id.clone();
    lock(&core.sending).remove(message_id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: message_id.clone(),
                handed_to_socket: false,
            },
            100,
        )
        .unwrap();

    let core_exec = core.clone();
    let expected_id = message_id.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let core_exec = core_exec.clone();
        let expected_id = expected_id.clone();
        async move {
            assert_eq!(
                kind,
                OfflineActionKind::SendMessage {
                    message_id: expected_id.clone(),
                    handed_to_socket: false,
                }
            );
            assert!(lock(&core_exec.sending).contains_key(expected_id.as_str()));
            lock(&core_exec.sending).clear();
            OfflineExecResult::Succeeded
        }
    })
    .await;

    let remaining = store.list_offline_actions().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0].kind,
        OfflineActionKind::SendMessage {
            message_id: message_id.clone(),
            handed_to_socket: true,
        }
    );
    assert_eq!(
        store.get_message(&chat, &message_id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    assert!(lock(&core.sending).contains_key(message_id.as_str()));
}

struct GateAlbumTransport {
    entered_count: Mutex<usize>,
    all_entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    sent: Mutex<Vec<(MessageId, wa::Message)>>,
}

#[async_trait]
impl MediaUploader for GateAlbumTransport {
    async fn upload_media(
        &self,
        _id: &MessageId,
        _bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        {
            let mut count = lock(&self.entered_count);
            *count += 1;
            if *count == 2 {
                self.all_entered.notify_waiters();
            }
        }
        self.release.notified().await;
        Ok(UploadFields {
            url: "https://example.invalid/album".into(),
            direct_path: "/v/album".into(),
            media_key: [7u8; 32],
            file_enc_sha256: [8u8; 32],
            file_sha256: [9u8; 32],
            file_length: 4,
            media_key_timestamp: 100,
            streaming_sidecar: None,
        })
    }
}

#[async_trait]
impl AlbumTransport for GateAlbumTransport {
    async fn send_message(
        &self,
        _chat: ChatId,
        id: MessageId,
        message: wa::Message,
        _ephemeral: u32,
    ) -> std::result::Result<(), String> {
        lock(&self.sent).push((id, message));
        Ok(())
    }
}

#[tokio::test]
async fn m2_album_holds_begin_uploading_and_avoids_orphaned_parent() {
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let img_a = tiny_image(&dir.path().join("a.png"), [255, 0, 0]);
    let img_b = tiny_image(&dir.path().join("b.png"), [0, 255, 0]);
    let transport = Arc::new(GateAlbumTransport {
        entered_count: Mutex::new(0),
        all_entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        sent: Mutex::new(Vec::new()),
    });
    let all_entered = transport.all_entered.notified();
    let task_core = core.clone();
    let task_transport = transport.clone();
    let task_chat = chat.clone();
    let task = tokio::spawn(async move {
        outgoing::album_with(
            task_core,
            task_transport,
            outgoing::AlbumRequest {
                chat: task_chat,
                items: vec![
                    AlbumItem {
                        path: img_a,
                        kind: OutgoingMediaKind::Image,
                        caption: None,
                        hd: false,
                        gif_playback: false,
                    },
                    AlbumItem {
                        path: img_b,
                        kind: OutgoingMediaKind::Image,
                        caption: None,
                        hd: false,
                        gif_playback: false,
                    },
                ],
                reply_to: None,
                reply_chat: None,
            },
        )
        .await;
    });
    all_entered.await;
    let staged = store.list_messages(&chat, None, 10).unwrap();
    assert_eq!(staged.len(), 2);
    for msg in &staged {
        assert!(core.is_uploading(msg.id.as_str()));
        assert_eq!(msg.receipt, ReceiptState::Pending);
    }
    let deleted_id = staged[0].id.clone();
    let kept_id = staged[1].id.clone();
    assert!(store.delete_message(&chat, &deleted_id).unwrap());

    transport.release.notify_waiters();
    task.await.unwrap();

    assert!(!core.is_uploading(deleted_id.as_str()));
    assert!(!core.is_uploading(kept_id.as_str()));
    let sent = lock(&transport.sent);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, kept_id);
    assert!(sent[0].1.album_message.as_option().is_none());
    assert!(
        sent[0]
            .1
            .message_context_info
            .as_option()
            .is_none_or(|c| c.message_association.as_option().is_none())
    );
}

#[tokio::test]
async fn m3_attach_link_preview_guards_uploading_and_deliver_with_skips_handed_offline() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let preview_delivery = outgoing::prepare_text(
        &core,
        &chat,
        "check https://example.invalid/post".into(),
        None,
        None,
        Vec::new(),
    )
    .expect("preview delivery");
    let preview_id = preview_delivery.id.clone();
    let mut fut = Box::pin(outgoing::attach_link_preview(&core, preview_delivery));
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    assert!(core.is_uploading(preview_id.as_str()));
    drop(fut);
    assert!(!core.is_uploading(preview_id.as_str()));

    let handed = outgoing::text(&core, &chat, "already flushed".into(), None, Vec::new())
        .expect("handed delivery");
    let handed_id = handed.id.clone();
    lock(&core.sending).insert(handed_id.0.clone(), chat.clone());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: handed_id.clone(),
                handed_to_socket: true,
            },
            200,
        )
        .unwrap();
    let called = Arc::new(Mutex::new(false));
    let called_sender = called.clone();
    let phase = outgoing::deliver_with(core.clone(), handed, move |_, _, _, _| async move {
        *lock(&called_sender) = true;
        Ok(())
    })
    .await;
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    assert!(!*lock(&called));
    assert!(lock(&core.sending).contains_key(handed_id.as_str()));

    let missing = outgoing::text(&core, &chat, "deleted".into(), None, Vec::new())
        .expect("missing delivery");
    assert!(store.delete_message(&chat, &missing.id).unwrap());
    let called_missing = Arc::new(Mutex::new(false));
    let called_missing_sender = called_missing.clone();
    let phase = outgoing::deliver_with(core, missing, move |_, _, _, _| async move {
        *lock(&called_missing_sender) = true;
        Ok(())
    })
    .await;
    assert_eq!(phase, DeliveryPhase::Dismissed);
    assert!(!*lock(&called_missing));
}

#[test]
fn l3_expire_messages_removes_expired_pins_from_chat_summary() {
    let (_dir, core, store, app) = sqlite_rig();
    let current = now();
    core.observe_authoritative_server_timestamp(current);
    let chat = ChatId::new(ANA);
    let mut summary = sample_chat(&chat);
    summary.pinned_messages = vec![
        ChatPin {
            message_id: MessageId::new("PIN-EXP"),
            pinned_until: Some(current + 3600),
            pinned_at: current - 200,
        },
        ChatPin {
            message_id: MessageId::new("PIN-KEEP"),
            pinned_until: Some(current + 7200),
            pinned_at: current - 100,
        },
    ];
    summary.sync_legacy_pin();
    store.upsert_chat(&summary).unwrap();
    store
        .upsert_message(&sample_msg(&chat, "PIN-EXP", current - 120, 60, current - 120))
        .unwrap();
    store
        .upsert_message(&sample_msg(&chat, "PIN-KEEP", current - 10, 0, 0))
        .unwrap();

    assert_eq!(expire_messages(&core), 1);
    let after_first = store.get_chat(&chat).unwrap().unwrap();
    assert_eq!(after_first.pinned_messages.len(), 1);
    assert_eq!(
        after_first.pinned_messages[0].message_id,
        MessageId::new("PIN-KEEP")
    );
    assert_eq!(
        after_first.pinned_message_id,
        Some(MessageId::new("PIN-KEEP"))
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(c)
            if c.id == chat
                && c.pinned_message_id == Some(MessageId::new("PIN-KEEP"))
                && c.pinned_messages.len() == 1
    )));

    store
        .upsert_message(&sample_msg(&chat, "PIN-KEEP", current - 120, 60, current - 120))
        .unwrap();
    assert_eq!(expire_messages(&core), 1);
    let after_second = store.get_chat(&chat).unwrap().unwrap();
    assert!(after_second.pinned_messages.is_empty());
    assert!(after_second.pinned_message_id.is_none());
    assert!(after_second.pinned_until.is_none());
}
