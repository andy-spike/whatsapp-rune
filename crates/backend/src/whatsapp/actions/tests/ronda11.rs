use super::*;
use crate::bridge;
use crate::domain::{
    ChatDraft, ChatKind, ChatSummary, MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind,
    PollOption, QuotedMessage, ReceiptState, STATUS_TTL_SECS, StatusContent, StatusItem, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::outgoing::{self, DeliveryPhase};
use crate::whatsapp::test_support::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

fn sample_chat(chat: &ChatId, ephemeral_expiration: u32) -> ChatSummary {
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
        ephemeral_expiration,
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

#[test]
fn neon_h1_expire_messages_redacts_and_reemits_quoting_messages_and_drafts() {
    let (_dir, core, store, app) = sqlite_rig();
    let current = now();
    core.observe_authoritative_server_timestamp(current);
    let chat = ChatId::new(ANA);
    let other_chat = ChatId::new(BOB);
    let ts = current - 120;
    store.upsert_chat(&sample_chat(&chat, 60)).unwrap();
    store.upsert_chat(&sample_chat(&other_chat, 0)).unwrap();

    let expired_id = MessageId::new("EXP-QUOTE-TARGET");
    store
        .upsert_message(&sample_msg(&chat, expired_id.as_str(), ts, 60, ts))
        .unwrap();

    let mut quoting = sample_msg(&chat, "QUOTER-1", ts + 5, 0, 0);
    quoting.reply_to = Some(QuotedMessage {
        message_id: expired_id.clone(),
        sender_name: "Ana".into(),
        preview: "secret text".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/secret-thumb.jpg")),
        remote_jid: None,
        from_me: false,
    });
    store.upsert_message(&quoting).unwrap();

    let mut cross_quoting = sample_msg(&other_chat, "CROSS-QUOTER-1", ts + 6, 0, 0);
    cross_quoting.reply_to = Some(QuotedMessage {
        message_id: expired_id.clone(),
        sender_name: "Ana".into(),
        preview: "secret cross".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/secret-cross.jpg")),
        remote_jid: Some(chat.clone()),
        from_me: false,
    });
    store.upsert_message(&cross_quoting).unwrap();

    store
        .save_draft(
            &chat,
            &ChatDraft {
                text: "replying".into(),
                reply: Some(QuotedMessage {
                    message_id: expired_id.clone(),
                    sender_name: "Ana".into(),
                    preview: "secret draft".into(),
                    thumbnail_path: Some(PathBuf::from("/tmp/secret-draft.jpg")),
                    remote_jid: None,
                    from_me: false,
                }),
                mentions: Vec::new(),
                updated_at: ts + 10,
            },
        )
        .unwrap();

    assert_eq!(super::expire_messages(&core), 1);
    assert!(store.get_message(&chat, &expired_id).unwrap().is_none());

    let updated_quote = store
        .get_message(&chat, &MessageId::new("QUOTER-1"))
        .unwrap()
        .unwrap();
    let reply = updated_quote.reply_to.unwrap();
    assert_eq!(reply.preview, "Disappearing message");
    assert_eq!(reply.thumbnail_path, None);

    let updated_cross = store
        .get_message(&other_chat, &MessageId::new("CROSS-QUOTER-1"))
        .unwrap()
        .unwrap();
    let cross_reply = updated_cross.reply_to.unwrap();
    assert_eq!(cross_reply.preview, "Disappearing message");
    assert_eq!(cross_reply.thumbnail_path, None);

    let draft_reply = store.get_draft(&chat).unwrap().unwrap().reply.unwrap();
    assert_eq!(draft_reply.preview, "Disappearing message");
    assert_eq!(draft_reply.thumbnail_path, None);

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageRemoved { chat: c, message_id }
            if c == &chat && message_id == &expired_id
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.chat_id == chat
                && msg.id == MessageId::new("QUOTER-1")
                && msg.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "Disappearing message" && r.thumbnail_path.is_none()
                })
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.chat_id == other_chat
                && msg.id == MessageId::new("CROSS-QUOTER-1")
                && msg.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "Disappearing message" && r.thumbnail_path.is_none()
                })
    )));
}

#[tokio::test]
async fn neon_m1_outgoing_fail_clears_offline_queue_row() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&core, &chat, "perm fail".into(), None, Vec::new()).unwrap();
    let id = delivery.id.clone();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: false,
            },
            now(),
        )
        .unwrap();
    assert_eq!(
        store.queued_offline_send_state(&chat, &id).unwrap(),
        Some(false)
    );

    outgoing::fail(&core, &chat, &id, "forbidden");

    assert_eq!(store.queued_offline_send_state(&chat, &id).unwrap(), None);
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().receipt,
        ReceiptState::Failed
    );
    let resent = Arc::new(AtomicBool::new(false));
    let resent_flag = resent.clone();
    super::flush_offline_queue_with(core, || true, move |_, _, _, _| {
        let resent_flag = resent_flag.clone();
        async move {
            resent_flag.store(true, Ordering::SeqCst);
            super::offline::OfflineExecResult::Succeeded
        }
    })
    .await;
    assert!(!resent.load(Ordering::SeqCst));
}

#[test]
fn neon_m5_record_sent_creation_uses_wire_ephemeral_expiration() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, 604_800)).unwrap();
    let creator = jid::parse("15559999999@s.whatsapp.net").unwrap();
    let poll_kind = MessageKind::Poll {
        question: "Lunch?".into(),
        options: vec![
            PollOption {
                name: "Tacos".into(),
            },
            PollOption {
                name: "Ramen".into(),
            },
        ],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: Vec::new(),
    };

    let plain_id = MessageId::new("POLL-PLAIN");
    super::record_sent_creation(
        &core,
        &chat,
        plain_id.clone(),
        poll_kind.clone(),
        &wa::Message::default(),
        &[1u8; 32],
        &creator,
    );
    assert_eq!(
        store
            .get_message(&chat, &plain_id)
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        0
    );

    let mut wire_with_exp = wa::Message::default();
    let mut poll = wa::message::PollCreationMessage::default();
    let mut ctx = wa::ContextInfo::default();
    ctx.expiration = Some(86_400);
    poll.context_info = MessageField::some(ctx);
    wire_with_exp.poll_creation_message_v3 = MessageField::some(poll);
    let exp_id = MessageId::new("POLL-EXP");
    super::record_sent_creation(
        &core,
        &chat,
        exp_id.clone(),
        poll_kind,
        &wire_with_exp,
        &[2u8; 32],
        &creator,
    );
    assert_eq!(
        store
            .get_message(&chat, &exp_id)
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        86_400
    );
}

#[tokio::test]
async fn neon_m6_star_pin_and_keep_reject_view_once_messages() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, 86_400)).unwrap();
    let id = MessageId::new("VO-GUARD-1");
    let mut msg = sample_msg(&chat, id.as_str(), now(), 86_400, now());
    msg.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    msg.view_once = true;
    store.upsert_message(&msg).unwrap();

    super::set_starred(core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(!store.get_message(&chat, &id).unwrap().unwrap().starred);

    super::pin_message(core.clone(), None, chat.clone(), id.clone(), 86_400).await;
    assert!(
        store
            .get_chat(&chat)
            .unwrap()
            .unwrap()
            .pinned_messages
            .is_empty()
    );

    super::keep_message(core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(!store.get_message(&chat, &id).unwrap().unwrap().kept);

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message == "View-once messages cannot be pinned"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message == "View-once messages cannot be kept"
    )));

    msg.starred = true;
    store.upsert_message(&msg).unwrap();
    super::set_starred(core, None, chat.clone(), id.clone(), false).await;
    assert!(!store.get_message(&chat, &id).unwrap().unwrap().starred);
}

#[test]
fn opus_l1_load_statuses_defers_pruning_until_server_clock_is_known() {
    let (_dir, core, store, app) = sqlite_rig();
    assert!(!core.has_server_clock());
    let old_ts = now() - STATUS_TTL_SECS - 3_600;
    let status = StatusItem {
        id: MessageId::new("ST-CLOCK-1"),
        author: UserId::new(ANA),
        author_name: "Ana".into(),
        wire_author: None,
        outgoing: false,
        timestamp: old_ts,
        content: StatusContent::Text {
            text: "wait for clock".into(),
            background_argb: 0xff00_0000,
            font: 0,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, None).unwrap();

    super::load_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::StatusesLoaded(groups) if groups.is_empty()
    )));
    assert_eq!(store.list_statuses_unpruned(0).unwrap().len(), 1);

    core.observe_authoritative_server_timestamp(now());
    assert!(core.has_server_clock());
    super::load_statuses(&core);
    assert!(store.list_statuses_unpruned(0).unwrap().is_empty());
}

#[tokio::test]
async fn opus_l4_delete_remote_cancels_uploading_and_unhanded_pending_locally() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&core, &chat, "uploading".into(), None, Vec::new()).unwrap();
    let id = delivery.id.clone();
    let msg = store.get_message(&chat, &id).unwrap().unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: false,
            },
            now(),
        )
        .unwrap();

    let uploading = core.begin_uploading(&id);
    assert!(core.is_uploading(id.as_str()));
    super::delete_remote(core.clone(), None, chat.clone(), id.clone(), msg, true).await;
    drop(uploading);

    assert!(store.get_message(&chat, &id).unwrap().unwrap().deleted);
    assert!(!lock(&core.sending).contains_key(id.as_str()));
    assert_eq!(store.queued_offline_send_state(&chat, &id).unwrap(), None);

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m) if m.id == id && m.deleted
    )));

    let phase = outgoing::deliver_with(core.clone(), delivery, |_, _, _, _| async {
        panic!("cancelled message must not be sent")
    })
    .await;
    assert_eq!(phase, DeliveryPhase::Dismissed);

    let unhanded = outgoing::text(&core, &chat, "never handed".into(), None, Vec::new()).unwrap();
    let unhanded_id = unhanded.id.clone();
    lock(&core.sending).remove(unhanded_id.as_str());
    let unhanded_msg = store.get_message(&chat, &unhanded_id).unwrap().unwrap();
    super::delete_remote(
        core.clone(),
        None,
        chat.clone(),
        unhanded_id.clone(),
        unhanded_msg,
        true,
    )
    .await;
    assert!(store.get_message(&chat, &unhanded_id).unwrap().unwrap().deleted);
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));
}

#[test]
fn neon_l5_clean_pending_wipe_disk_removes_sticker_and_part_temp_files() {
    let dir = TestDir::new();
    let cache_dir = dir.path().join("cache");
    let media_dir = cache_dir.join("wa");
    std::fs::create_dir_all(&media_dir).unwrap();

    let sticker_tmp = cache_dir.join(".sticker-123-1.tmp");
    let hidden_part = cache_dir.join(".part-123-1");
    let suffix_part = cache_dir.join("download.part");
    let strip_tmp = cache_dir.join(".strip-123-2.mp4");
    let gif_tmp = cache_dir.join(".gif-transcode-123-3.mp4");
    let plain_tmp = cache_dir.join("tmp-abc");
    let keep = cache_dir.join("keep.txt");
    let part_dir = cache_dir.join(".part-dir");
    for file in [
        &sticker_tmp,
        &hidden_part,
        &suffix_part,
        &strip_tmp,
        &gif_tmp,
        &plain_tmp,
        &keep,
    ] {
        std::fs::write(file, b"bytes").unwrap();
    }
    std::fs::create_dir_all(&part_dir).unwrap();

    assert!(crate::whatsapp::core::clean_pending_wipe_disk(
        &cache_dir, &media_dir, None
    ));
    assert!(!sticker_tmp.exists());
    assert!(!hidden_part.exists());
    assert!(!suffix_part.exists());
    assert!(!strip_tmp.exists());
    assert!(!gif_tmp.exists());
    assert!(!plain_tmp.exists());
    assert!(keep.exists());
    assert!(part_dir.exists());
}
