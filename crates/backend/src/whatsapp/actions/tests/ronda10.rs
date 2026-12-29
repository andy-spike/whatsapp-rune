use super::*;
use crate::bridge::{self, OutgoingMediaKind};
use crate::domain::{
    AlbumItem, MediaMeta, MediaStatus, MessageId, MessageKind, ReceiptState, StatusContent,
    StatusItem, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::outgoing::{
    self, AlbumTransport, Delivery, DeliveryMode, DeliveryPhase, MediaUploader, UploadFields,
};
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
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

#[tokio::test]
async fn h1_retry_transmits_handed_message_and_preserves_handed_flag_on_transient_error() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let initial = outgoing::text(&core, &chat, "timed out".into(), None, Vec::new()).unwrap();
    let id = initial.id.clone();
    lock(&core.sending).remove(id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: true,
            },
            100,
        )
        .unwrap();

    let delivery = outgoing::retry(core.clone(), None, chat.clone(), id.clone())
        .await
        .expect("retry delivery");
    assert_eq!(delivery.mode, DeliveryMode::Retry);
    assert!(lock(&core.sending).contains_key(id.as_str()));

    let called = Arc::new(AtomicBool::new(false));
    let called_sender = called.clone();
    let phase = outgoing::deliver_with(core.clone(), delivery, move |_, _, _, _| async move {
        called_sender.store(true, Ordering::SeqCst);
        Err("not connected".to_owned())
    })
    .await;
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(phase, DeliveryPhase::QueuedOffline);
    assert!(!lock(&core.sending).contains_key(id.as_str()));
    assert_eq!(store.queued_offline_send_state(&chat, &id).unwrap(), Some(true));

    let delivery_ok = outgoing::retry(core.clone(), None, chat.clone(), id.clone())
        .await
        .expect("second retry delivery");
    assert_eq!(delivery_ok.mode, DeliveryMode::Retry);
    let called_ok = Arc::new(AtomicBool::new(false));
    let called_ok_sender = called_ok.clone();
    let phase_ok =
        outgoing::deliver_with(core.clone(), delivery_ok, move |_, _, _, _| async move {
            called_ok_sender.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(called_ok.load(Ordering::SeqCst));
    assert_eq!(phase_ok, DeliveryPhase::AwaitingAck);
    assert!(lock(&core.sending).contains_key(id.as_str()));
    assert_eq!(store.queued_offline_send_state(&chat, &id).unwrap(), Some(true));
}

#[tokio::test]
async fn h1_non_sendable_message_with_handed_offline_row_clears_sending_and_dismisses() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let initial = outgoing::text(&core, &chat, "stale handed".into(), None, Vec::new()).unwrap();
    let id = initial.id.clone();
    lock(&core.sending).insert(id.0.clone(), chat.clone());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: true,
            },
            100,
        )
        .unwrap();
    store.mark_deleted(&chat, &id).unwrap();

    let called = Arc::new(AtomicBool::new(false));
    let called_sender = called.clone();
    let phase = outgoing::deliver_with(core.clone(), initial, move |_, _, _, _| async move {
        called_sender.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await;
    assert!(!called.load(Ordering::SeqCst));
    assert_eq!(phase, DeliveryPhase::Dismissed);
    assert!(!lock(&core.sending).contains_key(id.as_str()));

    let sent = outgoing::text(&core, &chat, "already sent".into(), None, Vec::new()).unwrap();
    let sent_id = sent.id.clone();
    lock(&core.sending).insert(sent_id.0.clone(), chat.clone());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: sent_id.clone(),
                handed_to_socket: true,
            },
            101,
        )
        .unwrap();
    store.update_receipt(&chat, &sent_id, ReceiptState::Sent).unwrap();
    let phase_sent = outgoing::deliver_with(
        core.clone(),
        Delivery {
            chat: chat.clone(),
            id: sent_id.clone(),
            message: wa::Message::text("already sent"),
            mode: DeliveryMode::Retry,
        },
        |_, _, _, _| async { panic!("sender must not run") },
    )
    .await;
    assert_eq!(phase_sent, DeliveryPhase::Dismissed);
    assert!(!lock(&core.sending).contains_key(sent_id.as_str()));
}

#[tokio::test]
async fn h1_retry_transient_error_preserves_handed_flag_on_mem_store() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let initial = outgoing::text(&rig.core, &chat, "mem handed".into(), None, Vec::new()).unwrap();
    let id = initial.id.clone();
    lock(&rig.core.sending).remove(id.as_str());
    rig.store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: true,
            },
            100,
        )
        .unwrap();
    let retry = outgoing::retry(rig.core.clone(), None, chat.clone(), id.clone())
        .await
        .unwrap();
    let phase = outgoing::deliver_with(rig.core.clone(), retry, |_, _, _, _| async {
        Err("not connected".to_owned())
    })
    .await;
    assert_eq!(phase, DeliveryPhase::QueuedOffline);
    assert!(!lock(&rig.core.sending).contains_key(id.as_str()));
    assert_eq!(
        rig.store.queued_offline_send_state(&chat, &id).unwrap(),
        Some(true)
    );
}

#[tokio::test]
async fn m2_actions_edit_rejects_view_once_message_without_sending() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("VO-EDIT-1");
    let mut item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: core.effective_now(),
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some("secret".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: true,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.upsert_message(&item).unwrap();

    super::edit(core.clone(), None, chat.clone(), id.clone(), "new".into()).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message == "View-once messages cannot be edited"
    )));

    item.id = MessageId::new("VO-EDIT-TEXT");
    item.kind = MessageKind::Text("secret text".into());
    store.upsert_message(&item).unwrap();
    super::edit(core, None, chat, item.id, "updated".into()).await;
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message == "View-once messages cannot be edited"
    )));
}

#[test]
fn l5_finish_status_media_ready_deletes_unreferenced_file_when_update_misses() {
    let (_dir, core, store, _app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let orphan = core.media_dir.join("status-orphan.jpg");
    std::fs::write(&orphan, b"orphan-bytes").unwrap();

    finish_status_media_ready(&core, &MessageId::new("GONE-STATUS"), &orphan);
    assert!(!orphan.exists());

    let shared = core.media_dir.join("status-shared.jpg");
    std::fs::write(&shared, b"shared-bytes").unwrap();
    let status = StatusItem {
        id: MessageId::new("OTHER-STATUS"),
        author: UserId::new(ANA),
        author_name: "Ana".into(),
        wire_author: None,
        outgoing: false,
        timestamp: core.effective_now(),
        content: StatusContent::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(shared.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: None,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, None).unwrap();

    finish_status_media_ready(&core, &MessageId::new("GONE-STATUS-2"), &shared);
    assert!(shared.exists());
}

struct MergingUploader {
    core: Arc<Core>,
    lid: ChatId,
    pn: ChatId,
}

#[async_trait]
impl MediaUploader for MergingUploader {
    async fn upload_media(
        &self,
        _id: &MessageId,
        _bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        self.core.merge_chats(&self.lid, &self.pn);
        Ok(UploadFields {
            url: "https://example.invalid/media".into(),
            direct_path: "/v/media".into(),
            media_key: [1u8; 32],
            file_enc_sha256: [2u8; 32],
            file_sha256: [3u8; 32],
            file_length: 4,
            media_key_timestamp: 100,
            streaming_sidecar: None,
        })
    }
}

struct MergingAlbumTransport {
    uploader: MergingUploader,
    sent: Mutex<Vec<(ChatId, MessageId, wa::Message)>>,
}

#[async_trait]
impl MediaUploader for MergingAlbumTransport {
    async fn upload_media(
        &self,
        id: &MessageId,
        bytes: Vec<u8>,
        media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        self.uploader.upload_media(id, bytes, media_type).await
    }
}

#[async_trait]
impl AlbumTransport for MergingAlbumTransport {
    async fn send_message(
        &self,
        chat: ChatId,
        id: MessageId,
        message: wa::Message,
        _ephemeral: u32,
    ) -> std::result::Result<(), String> {
        lock(&self.sent).push((chat, id, message));
        Ok(())
    }
}

#[tokio::test]
async fn l8_upload_and_album_re_resolve_merged_chat_after_async_upload() {
    let (dir, core, store, _app) = sqlite_rig();
    let lid = ChatId::new("777001@lid");
    let pn = ChatId::new(ANA);
    let img = tiny_image(&dir.path().join("single.png"), [10, 20, 30]);
    let item = MessageItem {
        id: MessageId::new("UP-MERGE-1"),
        chat_id: lid.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: core.effective_now(),
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/png".into(),
                local_path: Some(img),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: None,
        },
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
    store.upsert_chat(&core.blank_chat(&lid)).unwrap();
    store.upsert_message(&item).unwrap();

    let uploader = MergingUploader {
        core: core.clone(),
        lid: lid.clone(),
        pn: pn.clone(),
    };
    let delivery = outgoing::upload_with(&core, &uploader, &item)
        .await
        .expect("uploaded delivery");
    assert_eq!(delivery.chat, pn);
    assert!(store.get_raw_message(&pn, &item.id).unwrap().is_some());

    let (dir2, core2, store2, _app2) = sqlite_rig();
    let lid2 = ChatId::new("777002@lid");
    let pn2 = ChatId::new(BOB);
    store2.upsert_chat(&core2.blank_chat(&lid2)).unwrap();
    let img_a = tiny_image(&dir2.path().join("alb-a.png"), [255, 0, 0]);
    let img_b = tiny_image(&dir2.path().join("alb-b.png"), [0, 0, 255]);
    let transport = Arc::new(MergingAlbumTransport {
        uploader: MergingUploader {
            core: core2.clone(),
            lid: lid2.clone(),
            pn: pn2.clone(),
        },
        sent: Mutex::new(Vec::new()),
    });
    outgoing::album_with(
        core2,
        transport.clone(),
        outgoing::AlbumRequest {
            chat: lid2,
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
    let sent = lock(&transport.sent);
    assert_eq!(sent.len(), 3);
    for (chat, _, _) in sent.iter() {
        assert_eq!(chat, &pn2);
    }
    let child_parent_remote = sent[1]
        .2
        .message_context_info
        .as_option()
        .and_then(|c| c.message_association.as_option())
        .and_then(|a| a.parent_message_key.as_option())
        .and_then(|k| k.remote_jid.as_deref());
    assert_eq!(child_parent_remote, Some(BOB));
}
