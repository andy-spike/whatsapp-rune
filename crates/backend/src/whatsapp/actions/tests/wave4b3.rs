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
async fn mark_view_once_opened_keeps_media_and_finish_scrubs_and_refreshes_preview() {
    let (_dir, core, store, _app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.last_message_preview = "secret caption".into();
    summary.last_message_ts = now();
    store.upsert_chat(&summary).unwrap();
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
        caption: Some("secret caption".into()),
    };
    store.upsert_message(&item).unwrap();

    actions::mark_view_once_opened(core.clone(), chat.clone(), item.id.clone()).await;
    assert!(media_path.exists());
    assert!(!thumb_path.exists());
    let opened_preview = store.get_chat(&chat).unwrap().unwrap().last_message_preview;
    assert!(!opened_preview.contains("secret caption"));
    let opened = store.get_message(&chat, &item.id).unwrap().unwrap();
    assert!(opened.view_once_opened);
    assert_eq!(opened.kind.media().unwrap().status, MediaStatus::Ready);

    actions::finish_view_once_media(core, chat.clone(), item.id.clone()).await;
    assert!(!media_path.exists());
    let scrubbed = store.get_message(&chat, &item.id).unwrap().unwrap();
    assert_eq!(
        scrubbed.kind.media().unwrap().status,
        MediaStatus::DeletedPermanently
    );
    assert!(scrubbed.kind.media().unwrap().local_path.is_none());
    assert!(
        !store
            .get_chat(&chat)
            .unwrap()
            .unwrap()
            .last_message_preview
            .contains("secret caption")
    );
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
                handed_to_socket: false,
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
                handed_to_socket: false,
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
fn record_sent_creation_inherits_chat_ephemeral_and_effective_now() {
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
    assert_eq!(stored.ephemeral_expiration, 604_800);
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

#[tokio::test]
async fn dropped_pre_enqueue_futures_preserve_durable_intents_and_release_claims() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat_read = ChatId::new(ANA);
    let chat_clear = ChatId::new(BOB);
    let chat_del = ChatId::new("15550003333@s.whatsapp.net");
    let chat_ops = ChatId::new("15550004444@s.whatsapp.net");
    let chat_unread = ChatId::new("15550005555@s.whatsapp.net");
    for c in [&chat_read, &chat_clear, &chat_del, &chat_ops, &chat_unread] {
        store.upsert_chat(&core.blank_chat(c)).unwrap();
    }
    store
        .upsert_message(&msg(&chat_read, "RD-1", now(), false, ReceiptState::Delivered))
        .unwrap();
    store
        .upsert_message(&msg(&chat_clear, "CLR-1", now(), false, ReceiptState::Delivered))
        .unwrap();
    store
        .upsert_message(&msg(&chat_del, "DELC-1", now(), false, ReceiptState::Delivered))
        .unwrap();
    store
        .upsert_message(&msg(&chat_ops, "DELM-1", now(), true, ReceiptState::Sent))
        .unwrap();
    store
        .upsert_message(&msg(&chat_ops, "STAR-1", now(), true, ReceiptState::Sent))
        .unwrap();
    store
        .upsert_message(&msg(&chat_unread, "UR-1", now(), false, ReceiptState::Read))
        .unwrap();

    let f_read = actions::mark_read(core.clone(), None, chat_read.clone());
    let f_unread = actions::mark_unread(core.clone(), None, chat_unread.clone());
    let f_clear = actions::clear_chat(core.clone(), None, chat_clear.clone(), true);
    let f_del_chat = actions::delete_chat(core.clone(), None, chat_del.clone());
    let f_del_msg = actions::delete_message(
        core.clone(),
        None,
        chat_ops.clone(),
        MessageId::new("DELM-1"),
        false,
    );
    let f_star = actions::set_starred(
        core.clone(),
        None,
        chat_ops.clone(),
        MessageId::new("STAR-1"),
        true,
    );

    let pending_reads = store.list_pending_read_receipts().unwrap();
    assert_eq!(pending_reads.len(), 1);
    assert_eq!(pending_reads[0].chat_id, chat_read);
    assert_eq!(pending_reads[0].message_ids, vec!["RD-1".to_owned()]);
    assert_eq!(store.list_pending_unread_marks().unwrap(), vec![chat_unread]);

    let queued_alive = store.list_offline_actions().unwrap();
    assert_eq!(queued_alive.len(), 4);
    for item in &queued_alive {
        assert!(core.is_offline_id_claimed(item.id));
    }
    let skipped_seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let skipped_exec = skipped_seen.clone();
    actions::flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let skipped_exec = skipped_exec.clone();
        async move {
            lock(&skipped_exec).push(kind);
            actions::OfflineExecResult::Succeeded
        }
    })
    .await;
    assert!(lock(&skipped_seen).is_empty());

    drop((f_read, f_unread, f_clear, f_del_chat, f_del_msg, f_star));

    for item in &queued_alive {
        assert!(!core.is_offline_id_claimed(item.id));
    }
    let replayed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let replayed_exec = replayed.clone();
    actions::flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let replayed_exec = replayed_exec.clone();
        async move {
            lock(&replayed_exec).push(kind);
            actions::OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(lock(&replayed).len(), 4);
    assert!(store.list_offline_actions().unwrap().is_empty());
    assert!(store.get_message(&chat_clear, &MessageId::new("CLR-1")).unwrap().is_none());
    assert!(store.get_chat(&chat_del).unwrap().is_none());
    assert!(store.get_message(&chat_ops, &MessageId::new("DELM-1")).unwrap().is_none());
    assert!(store.get_message(&chat_ops, &MessageId::new("STAR-1")).unwrap().unwrap().starred);
}

#[tokio::test]
async fn clear_chat_with_slow_local_clock_clears_up_to_latest_message_timestamp() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let ahead_ts = core.effective_now() + 86_400;
    let mut summary = core.blank_chat(&chat);
    summary.last_message_ts = ahead_ts;
    store.upsert_chat(&summary).unwrap();
    store
        .upsert_message(&msg(&chat, "SLOW-1", ahead_ts, false, ReceiptState::Delivered))
        .unwrap();

    actions::clear_chat(core, None, chat.clone(), true).await;
    assert!(
        store
            .get_message(&chat, &MessageId::new("SLOW-1"))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn deliver_with_skips_already_sent_and_deleted_messages() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&msg(&chat, "ALREADY-SENT", now(), true, ReceiptState::Sent))
        .unwrap();
    let mut deleted_item = msg(&chat, "ALREADY-DEL", now(), true, ReceiptState::Pending);
    deleted_item.deleted = true;
    store.upsert_message(&deleted_item).unwrap();

    for id in ["ALREADY-SENT", "ALREADY-DEL"] {
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_flag = called.clone();
        let phase = outgoing::deliver_with(
            core.clone(),
            outgoing::Delivery {
                chat: chat.clone(),
                id: MessageId::new(id),
                message: wa::Message::text("skip me"),
                mode: outgoing::DeliveryMode::Initial,
            },
            move |_, _, _, _| async move {
                called_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(phase, outgoing::DeliveryPhase::Dismissed);
    }
}

#[test]
fn retry_pending_file_deletes_removes_cached_video_posters() {
    let (_dir, core, store, _app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let video = core.media_dir.join("clip.mp4");
    std::fs::write(&video, b"video-bytes").unwrap();
    let posters_dir = core.cache_dir.join(crate::media::VIDEO_POSTER_DIR);
    std::fs::create_dir_all(&posters_dir).unwrap();
    let poster = crate::media::video_poster_cache_path(&core.cache_dir, &video);
    std::fs::write(&poster, b"poster-jpg").unwrap();
    assert!(poster.exists());

    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut item = msg(&chat, "VID-DEL", now(), false, ReceiptState::Delivered);
    item.kind = MessageKind::Video {
        media: MediaMeta {
            mime_type: "video/mp4".into(),
            local_path: Some(video.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
        duration_secs: Some(3),
        gif_playback: false,
        ptv: false,
    };
    store.upsert_message(&item).unwrap();
    assert!(store.clear_messages_before(&chat, now() + 1, true).unwrap() == 1);

    actions::retry_pending_file_deletes(&core);
    assert!(!video.exists());
    assert!(!poster.exists());
}

#[tokio::test]
async fn outgoing_view_once_image_skips_local_and_embedded_thumbnail() {
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let source = dir.path().join("vo-send.png");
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
            view_once: true,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .expect("staged view-once attachment");
    let media = item.kind.media().unwrap();
    assert!(item.view_once);
    assert!(media.thumbnail_path.is_none());
    let local = media.local_path.as_ref().unwrap();
    assert!(!local.with_extension("thumb.jpg").exists());

    let built = outgoing::media_message_fields_with_view_once(
        &item.kind,
        outgoing::UploadFields {
            url: "https://example.invalid/vo".into(),
            direct_path: "/v/vo".into(),
            media_key: [1u8; 32],
            file_enc_sha256: [2u8; 32],
            file_sha256: [3u8; 32],
            file_length: 123,
            media_key_timestamp: 456,
            streaming_sidecar: None,
        },
        None,
        true,
    )
    .unwrap();
    assert!(
        built
            .image_message
            .as_option()
            .unwrap()
            .jpeg_thumbnail
            .is_none()
    );
}

#[tokio::test]
async fn m1_delete_for_everyone_respects_handed_to_socket() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let handed = outgoing::text(&core, &chat, "in flight".into(), None, Vec::new()).unwrap();
    let handed_id = handed.id.clone();
    outgoing::deliver_with(core.clone(), handed, |_, _, _, _| async { Ok(()) }).await;
    assert_eq!(
        store.queued_offline_send_state(&chat, &handed_id).unwrap(),
        Some(true)
    );
    lock(&core.sending).remove(handed_id.as_str());
    actions::delete_message(core.clone(), None, chat.clone(), handed_id.clone(), true).await;
    assert!(store.get_message(&chat, &handed_id).unwrap().is_some());
    assert_eq!(
        store.queued_offline_send_state(&chat, &handed_id).unwrap(),
        Some(true)
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    let unhanded = outgoing::text(&core, &chat, "queued".into(), None, Vec::new()).unwrap();
    let unhanded_id = unhanded.id.clone();
    outgoing::deliver_with(core.clone(), unhanded, |_, _, _, _| async {
        Err("connection reset".to_owned())
    })
    .await;
    assert_eq!(
        store
            .queued_offline_send_state(&chat, &unhanded_id)
            .unwrap(),
        Some(false)
    );
    actions::delete_message(core.clone(), None, chat.clone(), unhanded_id.clone(), true).await;
    assert!(store.get_message(&chat, &unhanded_id).unwrap().is_none());
    assert_eq!(
        store
            .queued_offline_send_state(&chat, &unhanded_id)
            .unwrap(),
        None
    );

    let revoked = outgoing::text(&core, &chat, "revoked".into(), None, Vec::new()).unwrap();
    let revoked_id = revoked.id.clone();
    outgoing::deliver_with(core.clone(), revoked, |_, _, _, _| async { Ok(()) }).await;
    actions::apply_revoke_result(&core, &chat, &revoked_id, "REV-M1".into());
    assert_eq!(
        store.queued_offline_send_state(&chat, &revoked_id).unwrap(),
        Some(true)
    );
    assert!(!store.get_message(&chat, &revoked_id).unwrap().unwrap().deleted);
    ingest::server_ack(
        &core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id("REV-M1".into())
            .class("message".into())
            .build(),
    );
    assert!(store.get_message(&chat, &revoked_id).unwrap().unwrap().deleted);
    assert_eq!(
        store.queued_offline_send_state(&chat, &revoked_id).unwrap(),
        None
    );
}

#[tokio::test]
async fn m5_offline_flush_preserves_message_ephemeral_when_chat_timer_cleared() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.ephemeral_expiration = 86_400;
    store.upsert_chat(&summary).unwrap();
    let send = outgoing::text(&core, &chat, "disappearing".into(), None, Vec::new()).unwrap();
    lock(&core.sending).remove(send.id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: send.id.clone(),
                handed_to_socket: false,
            },
            1,
        )
        .unwrap();
    summary.ephemeral_expiration = 0;
    store.upsert_chat(&summary).unwrap();

    let seen_ephemeral = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = seen_ephemeral.clone();
    actions::flush_offline_queue_with(core, || true, move |_, _, payload, _| {
        let captured = captured.clone();
        async move {
            if let Some((_, ephemeral)) = payload {
                lock(&captured).push(ephemeral);
            }
            actions::OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&seen_ephemeral), vec![86_400]);
}
