use super::*;
use crate::bridge;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, outgoing};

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

fn msg(chat: &ChatId, id: &str, ts: i64, outgoing: bool, receipt: ReceiptState) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(if outgoing {
            "15559999999@s.whatsapp.net"
        } else {
            ANA
        }),
        sender_name: if outgoing { "You" } else { "Ana" }.into(),
        outgoing,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt,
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
    }
}

#[tokio::test]
async fn effective_now_drives_pending_clear_chat_edit_and_revoke_windows() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let future_now = now() + 7_200;
    core.observe_authoritative_server_timestamp(future_now);

    let pending_item = outgoing::pending(&core, &chat, MessageKind::Text("hi".into()), None, None);
    assert!((pending_item.timestamp - future_now).abs() <= 5);

    let old_enough_for_edit = msg(
        &chat,
        "EDIT-OLD",
        future_now - EDIT_WINDOW_SECS - 10,
        true,
        ReceiptState::Sent,
    );
    store.upsert_message(&old_enough_for_edit).unwrap();
    let old_enough_for_revoke = msg(
        &chat,
        "REV-OLD",
        future_now - REVOKE_WINDOW_SECS - 10,
        true,
        ReceiptState::Sent,
    );
    store.upsert_message(&old_enough_for_revoke).unwrap();
    let future_msg = msg(&chat, "FUTURE-CLR", now() + 3_600, false, ReceiptState::Delivered);
    store.upsert_message(&future_msg).unwrap();

    actions::edit(
        core.clone(),
        None,
        chat.clone(),
        MessageId::new("EDIT-OLD"),
        "changed".into(),
    )
    .await;
    actions::delete_remote(
        core.clone(),
        None,
        chat.clone(),
        MessageId::new("REV-OLD"),
        old_enough_for_revoke,
        true,
    )
    .await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("15 minutes")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("2 days and 12 hours")
    )));

    actions::clear_chat(core, None, chat.clone(), true).await;
    assert!(
        store
            .get_message(&chat, &MessageId::new("FUTURE-CLR"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn quick_reply_record_preserves_unread_and_mark_read_still_returns_ids() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.unread_count = 1;
    store.upsert_chat(&summary).unwrap();
    let incoming = msg(&chat, "IN-QR", now() - 20, false, ReceiptState::Delivered);
    store.upsert_message(&incoming).unwrap();

    let delivery = outgoing::text(&core, &chat, "reply".into(), None, Vec::new()).unwrap();
    assert!(store.get_message(&chat, &delivery.id).unwrap().is_some());
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    let batches = actions::mark_read_locally(&core, &chat).expect("unread ids returned");
    assert_eq!(batches, vec![(None, vec!["IN-QR".to_owned()])]);
    assert_eq!(
        store
            .get_message(&chat, &MessageId::new("IN-QR"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Read
    );
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 0);

    let incoming2 = msg(&chat, "IN-ZERO", now() - 5, false, ReceiptState::Delivered);
    store.upsert_message(&incoming2).unwrap();
    let batches2 = actions::mark_read_locally(&core, &chat).expect("unread row found at zero");
    assert_eq!(batches2, vec![(None, vec!["IN-ZERO".to_owned()])]);
    assert_eq!(
        store
            .get_message(&chat, &MessageId::new("IN-ZERO"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Read
    );
    assert!(actions::mark_read_locally(&core, &chat).is_none());
}

#[tokio::test]
async fn mark_view_once_opened_immediately_unlinks_media_and_thumbnail() {
    let (_dir, core, store, _app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let media_path = core.media_dir.join("vo.jpg");
    let thumb_path = core.media_dir.join("vo.thumb.jpg");
    std::fs::write(&media_path, b"secret-photo").unwrap();
    std::fs::write(&thumb_path, b"secret-thumb").unwrap();

    let mut item = msg(&chat, "VO-OPEN", now(), false, ReceiptState::Delivered);
    item.view_once = true;
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(media_path.clone()),
            thumbnail_path: Some(thumb_path.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&item).unwrap();

    actions::mark_view_once_opened(core.clone(), chat.clone(), item.id.clone()).await;
    assert!(media_path.exists());
    assert!(!thumb_path.exists());

    assert!(store.scrub_view_once_media(&chat, &item.id).unwrap());
    actions::retry_pending_file_deletes(&core);
    assert!(!media_path.exists());
}

#[tokio::test]
async fn delete_chat_immediately_unlinks_media_and_part_guard_cleans_up() {
    let (dir, core, store, _app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let media_path = core.media_dir.join("chat-media.jpg");
    std::fs::write(&media_path, b"bytes").unwrap();
    let mut item = msg(&chat, "DEL-MEDIA", now(), false, ReceiptState::Delivered);
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(media_path.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&item).unwrap();

    actions::delete_chat(core, None, chat).await;
    assert!(!media_path.exists());

    let dropped_part = dir.path().join("aborted.part");
    std::fs::write(&dropped_part, b"partial").unwrap();
    {
        let _guard = PartFileGuard::new(dropped_part.clone());
    }
    assert!(!dropped_part.exists());

    let kept_part = dir.path().join("renamed.part");
    std::fs::write(&kept_part, b"done").unwrap();
    {
        let mut guard = PartFileGuard::new(kept_part.clone());
        guard.disarm();
    }
    assert!(kept_part.exists());
}

#[tokio::test]
async fn clear_chat_removes_queued_offline_sends_only_for_that_chat() {
    let (_dir, core, store, _app) = sqlite_rig();
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    store.upsert_chat(&core.blank_chat(&ana)).unwrap();
    store.upsert_chat(&core.blank_chat(&bob)).unwrap();

    let send_ana = outgoing::text(&core, &ana, "queued ana".into(), None, Vec::new()).unwrap();
    let send_bob = outgoing::text(&core, &bob, "queued bob".into(), None, Vec::new()).unwrap();
    store
        .enqueue_offline_action(
            &ana,
            &OfflineActionKind::SendMessage {
                message_id: send_ana.id.clone(),
            },
            1,
        )
        .unwrap();
    store
        .enqueue_offline_action(
            &ana,
            &OfflineActionKind::SetStarred {
                message_id: MessageId::new("ST-1"),
                starred: true,
                from_me: true,
                wire_sender: None,
            },
            2,
        )
        .unwrap();
    store
        .enqueue_offline_action(
            &bob,
            &OfflineActionKind::SendMessage {
                message_id: send_bob.id.clone(),
            },
            3,
        )
        .unwrap();

    actions::clear_chat(core, None, ana.clone(), true).await;
    let remaining = store.list_offline_actions().unwrap();
    assert!(!remaining.iter().any(|item| {
        item.chat_id == ana && matches!(item.kind, OfflineActionKind::SendMessage { .. })
    }));
    assert!(remaining.iter().any(|item| {
        item.chat_id == ana && matches!(item.kind, OfflineActionKind::SetStarred { .. })
    }));
    assert!(remaining.iter().any(|item| {
        item.chat_id == bob && matches!(item.kind, OfflineActionKind::SendMessage { .. })
    }));
}

#[test]
fn record_sent_creation_uses_zero_ephemeral_and_effective_now() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.ephemeral_expiration = 604_800;
    store.upsert_chat(&summary).unwrap();
    let server_now = now() + 5_400;
    core.observe_authoritative_server_timestamp(server_now);
    let id = MessageId::new("POLL-CREATED");
    let creator = jid::parse("15559999999@s.whatsapp.net").unwrap();
    let raw = wa::Message::default();
    let kind = MessageKind::Poll {
        question: "Go?".into(),
        options: vec![PollOption { name: "Yes".into() }],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: Vec::new(),
    };
    actions::record_sent_creation(&core, &chat, id.clone(), kind, &raw, &[7u8; 32], &creator);
    let stored = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(stored.ephemeral_expiration, 0);
    assert_eq!(stored.ephemeral_start, 0);
    assert!((stored.timestamp - server_now).abs() <= 5);
}

#[cfg(unix)]
#[tokio::test]
async fn stage_attachment_writes_private_media_and_thumbnail() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let source = dir.path().join("photo.png");
    image::RgbaImage::from_pixel(40, 20, image::Rgba([20, 140, 90, 255]))
        .save(&source)
        .unwrap();
    let item = outgoing::stage_attachment(
        &core,
        outgoing::Attachment {
            chat,
            path: source,
            kind: OutgoingMediaKind::Image,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .expect("staged attachment");
    let media = item.kind.media().unwrap();
    let local = media.local_path.as_ref().unwrap();
    let thumb = media.thumbnail_path.as_ref().unwrap();
    assert_eq!(std::fs::metadata(local).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(thumb).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn h8_finish_media_ready_cleans_up_late_download_for_deleted_or_opened_message() {
    let (_dir, core, store, _app) = sqlite_rig();
    crate::domain::platform_fs::create_private_dir(&core.media_dir).unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let deleted_file = core.media_dir.join("late-deleted.jpg");
    let deleted_sound = core.media_dir.join("late-deleted.ogg");
    std::fs::write(&deleted_file, b"img").unwrap();
    std::fs::write(&deleted_sound, b"snd").unwrap();
    let mut del_item = msg(&chat, "DEL-LATE", now(), false, ReceiptState::Delivered);
    del_item.deleted = true;
    del_item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            status: MediaStatus::Downloading(0.5),
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&del_item).unwrap();
    assert!(!actions::finish_media_ready(
        &core,
        &chat,
        &del_item.id,
        &deleted_file,
        Some(&deleted_sound),
    ));
    assert!(!deleted_file.exists());
    assert!(!deleted_sound.exists());

    let shared_file = core.media_dir.join("shared-late.jpg");
    std::fs::write(&shared_file, b"shared").unwrap();
    let mut opened_item = msg(&chat, "VO-LATE", now(), false, ReceiptState::Delivered);
    opened_item.view_once = true;
    opened_item.view_once_opened = true;
    opened_item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            status: MediaStatus::Downloading(0.5),
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&opened_item).unwrap();
    let mut other = msg(&chat, "OTHER-REF", now(), false, ReceiptState::Delivered);
    other.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(shared_file.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&other).unwrap();
    assert!(!actions::finish_media_ready(
        &core,
        &chat,
        &opened_item.id,
        &shared_file,
        None,
    ));
    assert!(shared_file.exists());
}
