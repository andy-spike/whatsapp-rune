use super::wave3_hardening::*;
use crate::storage::PendingMutationKind;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::types::events::{
    DecryptFailMode, InboundMessage, UnavailableType, UndecryptableMessage,
};

fn dm_inbound(id: &str, sender: &str, chat: &str, from_me: bool, ts: i64, msg: wa::Message) -> InboundMessage {
    let info = MessageInfo {
        source: MessageSource {
            chat: jid::parse(chat).unwrap(),
            sender: jid::parse(sender).unwrap(),
            is_from_me: from_me,
            is_group: chat.ends_with("@g.us"),
            ..MessageSource::default()
        },
        id: id.into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(ts),
        ..MessageInfo::default()
    };
    InboundMessage::builder()
        .message(Arc::new(msg))
        .info(Arc::new(info))
        .build()
}

fn unavailable_history_sync(chat: &str, id: &str, ts: u64) -> wa::HistorySync {
    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some(id.into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message_timestamp = Some(ts);
    info.message_stub_type = Some(wa::web_message_info::StubType::CIPHERTEXT);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conv = wa::Conversation::default();
    conv.id = chat.into();
    conv.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    sync
}

fn media_item(chat: &ChatId, id: &str, ts: i64, path: std::path::PathBuf) -> MessageItem {
    let mut item = make_text_item(chat, id, ts, false, "");
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(5),
            width: None,
            height: None,
            local_path: Some(path),
            thumbnail_path: None,
            remote_ref: None,
            status: MediaStatus::Ready,
        },
        caption: None,
    };
    item
}

#[test]
fn c1_persist_batch_stops_when_wipe_epoch_advances_mid_batch() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let batch = vec![
        dm_inbound("PB1", ANA, ANA, false, 100, wa::Message::text("one")),
        dm_inbound("PB2", ANA, ANA, false, 110, wa::Message::text("two")),
        dm_inbound("PB3", ANA, ANA, false, 120, wa::Message::text("three")),
    ];

    let write_guard = crate::whatsapp::core::lock(&core.writes);
    let core_bg = core.clone();
    let batch_bg = batch.clone();
    let handle = std::thread::spawn(move || {
        ingest::persist_batch(&core_bg, &batch_bg);
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    core.advance_wipe_epoch();
    drop(write_guard);
    handle.join().unwrap();

    for id in ["PB1", "PB2", "PB3"] {
        assert!(store.get_message(&chat, &MessageId::new(id)).unwrap().is_none());
    }
    assert!(store.get_chat(&chat).unwrap().is_none());

    core.set_quarantined(true);
    ingest::persist_batch(&core, &batch);
    assert!(store.get_chat(&chat).unwrap().is_none());

    core.set_quarantined(false);
    ingest::persist_batch(&core, &batch);
    for id in ["PB1", "PB2", "PB3"] {
        assert!(store.get_message(&chat, &MessageId::new(id)).unwrap().is_some());
    }
}

#[test]
fn h1_pending_mutations_survive_unavailable_placeholder_and_apply_when_replaced() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ana = jid::parse(ANA).unwrap();
    let ana_source = MessageSource {
        chat: ana.clone(),
        sender: ana,
        ..MessageSource::default()
    };

    let edit_id = MessageId::new("EDIT1");
    for (ts, body) in [(110, "v1"), (120, "v2")] {
        store
            .save_pending_mutation(&PendingMutation {
                chat_id: chat.clone(),
                target_id: edit_id.clone(),
                author_id: UserId::new(ANA),
                from_me: false,
                timestamp: ts,
                kind: PendingMutationKind::Edit {
                    body: body.into(),
                },
            })
            .unwrap();
    }
    ingest::history(&core, &unavailable_history_sync(ANA, "EDIT1", 100));
    assert_eq!(
        store.get_message(&chat, &edit_id).unwrap().unwrap().kind,
        MessageKind::Unavailable
    );
    ingest::apply_pending_mutations(&core, &chat, &edit_id);
    ingest::apply_pending_mutations(&core, &chat, &edit_id);
    assert_eq!(store.list_pending_mutations(&chat, &edit_id).unwrap().len(), 2);

    receive_live(&core, ana_source.clone(), "EDIT1", 100, wa::Message::text("orig"));
    let edited = store.get_message(&chat, &edit_id).unwrap().unwrap();
    assert!(edited.edited);
    assert_eq!(edited.kind, MessageKind::Text("v2".into()));
    assert!(store.list_pending_mutations(&chat, &edit_id).unwrap().is_empty());

    let missing_id = MessageId::new("MISSING-EDIT");
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: missing_id.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 105,
            kind: PendingMutationKind::Edit {
                body: "keep".into(),
            },
        })
        .unwrap();
    ingest::apply_pending_mutations(&core, &chat, &missing_id);
    assert_eq!(store.list_pending_mutations(&chat, &missing_id).unwrap().len(), 1);

    let poll_secret = [0x51u8; 32];
    let poll_id = MessageId::new("POLL-H1");
    let vote_msg = poll_update("POLL-H1", &poll_secret, ANA, ANA, &["Yes"]);
    let (poll_enc, poll_iv) = match crate::whatsapp::convert::classify(&vote_msg) {
        crate::whatsapp::convert::Content::PollVote { enc_payload, enc_iv, .. } => {
            (enc_payload, enc_iv)
        }
        _ => panic!("expected poll vote"),
    };
    let ana_author = ingest::Author {
        id: ANA.into(),
        from_me: false,
    };
    ingest::poll_vote(&core, &chat, &poll_id, &ana_author, ANA, &poll_enc, &poll_iv, 115);
    ingest::history(&core, &unavailable_history_sync(ANA, "POLL-H1", 100));
    ingest::apply_pending_mutations(&core, &chat, &poll_id);
    assert_eq!(store.list_pending_mutations(&chat, &poll_id).unwrap().len(), 1);
    receive_live(&core, ana_source.clone(), "POLL-H1", 100, poll_message(&poll_secret));
    match store.get_message(&chat, &poll_id).unwrap().unwrap().kind {
        MessageKind::Poll { votes, .. } => {
            assert_eq!(votes.len(), 1);
            assert_eq!(votes[0].selected, vec!["Yes".to_owned()]);
        }
        _ => panic!("expected poll"),
    }
    assert!(store.list_pending_mutations(&chat, &poll_id).unwrap().is_empty());

    let ev_secret = [0x52u8; 32];
    let ev_id = MessageId::new("EV-H1");
    let resp_msg = event_response(
        "EV-H1",
        &ev_secret,
        ANA,
        ANA,
        wa::message::event_response_message::EventResponseType::Going,
        150_000,
        1,
    );
    let (ev_enc, ev_iv) = match crate::whatsapp::convert::classify(&resp_msg) {
        crate::whatsapp::convert::Content::EventResponse { enc_payload, enc_iv, .. } => {
            (enc_payload, enc_iv)
        }
        _ => panic!("expected event response"),
    };
    ingest::event_response(&core, &chat, &ev_id, &ana_author, ANA, &ev_enc, &ev_iv, 120);
    ingest::history(&core, &unavailable_history_sync(ANA, "EV-H1", 100));
    ingest::apply_pending_mutations(&core, &chat, &ev_id);
    assert_eq!(store.list_pending_mutations(&chat, &ev_id).unwrap().len(), 1);
    receive_live(&core, ana_source, "EV-H1", 100, event_message(&ev_secret));
    match store.get_message(&chat, &ev_id).unwrap().unwrap().kind {
        MessageKind::Event { responses, .. } => {
            assert_eq!(responses.len(), 1);
            assert_eq!(responses[0].status, EventRsvpStatus::Going);
        }
        _ => panic!("expected event"),
    }
    assert!(store.list_pending_mutations(&chat, &ev_id).unwrap().is_empty());

    let del_target = MessageId::new("DEL-SEQ");
    store
        .upsert_message(&make_text_item(&chat, "DEL-SEQ", 100, false, "bye"))
        .unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: del_target.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 110,
            kind: PendingMutationKind::DeleteForMe,
        })
        .unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: del_target.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 120,
            kind: PendingMutationKind::Edit {
                body: "late".into(),
            },
        })
        .unwrap();
    ingest::apply_pending_mutations(&core, &chat, &del_target);
    assert!(store.get_message(&chat, &del_target).unwrap().is_none());
    let left = store.list_pending_mutations(&chat, &del_target).unwrap();
    assert_eq!(left.len(), 1);
    assert!(matches!(left[0].1.kind, PendingMutationKind::Edit { .. }));
}

#[test]
fn h3_offline_incoming_after_local_queued_outgoing_stays_unread() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let mut local_out = make_text_item(&chat, "Q-OUT", 200, true, "queued offline");
    local_out.receipt = ReceiptState::Pending;
    let mut summary = core.blank_chat(&chat);
    summary.last_message_ts = 200;
    summary.last_message_preview = "queued offline".into();
    summary.last_message_outgoing = true;
    summary.last_receipt = Some(ReceiptState::Pending);
    summary.unread_count = 0;
    store.save_message_with_chat(&local_out, None, &summary).unwrap();

    let offline_in = dm_inbound("OFF-IN", ANA, ANA, false, 100, wa::Message::text("earlier"));
    ingest::persist_batch(&core, std::slice::from_ref(&offline_in));

    let stored = store.get_message(&chat, &MessageId::new("OFF-IN")).unwrap().unwrap();
    assert_eq!(stored.receipt, ReceiptState::Pending);
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    let info = MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "OFF-UNDEC".into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::Timestamp::from_secs(120).unwrap(),
        ..MessageInfo::default()
    };
    ingest::undecryptable(
        &core,
        &UndecryptableMessage::builder()
            .info(Arc::new(info))
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    let placeholder = store.get_message(&chat, &MessageId::new("OFF-UNDEC")).unwrap().unwrap();
    assert_eq!(placeholder.receipt, ReceiptState::Pending);
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 2);
}

#[test]
fn m5_group_member_cannot_spoof_live_location_or_overwrite_message_secret() {
    let (store, core, _app, _db) = sqlite_core();
    let group = ChatId::new(GROUP);
    let group_jid = jid::parse(GROUP).unwrap();
    let ana_src = MessageSource {
        chat: group_jid.clone(),
        sender: jid::parse(ANA).unwrap(),
        is_group: true,
        ..MessageSource::default()
    };
    let bob_src = MessageSource {
        chat: group_jid,
        sender: jid::parse(BOB).unwrap(),
        is_group: true,
        ..MessageSource::default()
    };

    receive_live(&core, ana_src.clone(), "LOC-S", 100, live_location_msg(1.0, 2.0));
    receive_live(&core, bob_src.clone(), "LOC-S", 110, live_location_msg(99.0, 99.0));
    let after_spoof = store.get_message(&group, &MessageId::new("LOC-S")).unwrap().unwrap();
    assert_eq!(after_spoof.sender_id, UserId::new(ANA));
    assert!(matches!(
        after_spoof.kind,
        MessageKind::Location { latitude, longitude, live: true, .. }
        if latitude == 1.0 && longitude == 2.0
    ));

    receive_live(&core, ana_src.clone(), "LOC-S", 120, live_location_msg(3.0, 4.0));
    let after_owner = store.get_message(&group, &MessageId::new("LOC-S")).unwrap().unwrap();
    assert!(matches!(
        after_owner.kind,
        MessageKind::Location { latitude, longitude, live: true, .. }
        if latitude == 3.0 && longitude == 4.0
    ));

    let ana_secret = [0x11u8; 32];
    let bob_secret = [0x22u8; 32];
    receive_live(&core, ana_src.clone(), "POLL-S", 100, poll_message(&ana_secret));
    receive_live(&core, bob_src.clone(), "POLL-S", 110, poll_message(&bob_secret));
    assert_eq!(
        store.get_message_secret(&group, &MessageId::new("POLL-S")).unwrap(),
        Some(ana_secret.to_vec())
    );

    ingest::history(&core, &unavailable_history_sync(GROUP, "POLL-U", 150));
    receive_live(&core, ana_src, "POLL-U", 150, poll_message(&ana_secret));
    assert_eq!(
        store.get_message_secret(&group, &MessageId::new("POLL-U")).unwrap(),
        Some(ana_secret.to_vec())
    );
    receive_live(&core, bob_src, "POLL-U", 160, poll_message(&bob_secret));
    assert_eq!(
        store.get_message_secret(&group, &MessageId::new("POLL-U")).unwrap(),
        Some(ana_secret.to_vec())
    );
}

#[test]
fn m7_history_sync_wakes_expiry_for_ephemeral_messages() {
    let (_store, core, _app, _db) = sqlite_core();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();

    let mut plain_conv = wa::Conversation::default();
    plain_conv.id = ANA.into();
    plain_conv.messages = vec![history_entry("PLAIN", 100, false, wa::Message::text("hi"))];
    let mut plain_sync = wa::HistorySync::default();
    plain_sync.conversations = vec![plain_conv];
    rt.block_on(async {
        let notified = core.expiry_wake_notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        ingest::history(&core, &plain_sync);
        let timed_out = tokio::time::timeout(std::time::Duration::from_millis(25), notified).await;
        assert!(timed_out.is_err());
    });

    let mut eph_info_entry = history_entry("EPH1", 200, false, wa::Message::text("vanish"));
    eph_info_entry.message.as_option_mut().unwrap().ephemeral_duration = Some(60);
    let mut eph_conv = wa::Conversation::default();
    eph_conv.id = ANA.into();
    eph_conv.messages = vec![eph_info_entry];
    let mut eph_sync = wa::HistorySync::default();
    eph_sync.conversations = vec![eph_conv];
    rt.block_on(async {
        let notified = core.expiry_wake_notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        ingest::history(&core, &eph_sync);
        let woke = tokio::time::timeout(std::time::Duration::from_millis(200), notified).await;
        assert!(woke.is_ok());
    });
}

#[test]
fn m12_remove_message_and_remove_chat_flush_pending_file_deletes_and_status_thumb_is_private() {
    let (store, core, _app, _db) = sqlite_core();
    std::fs::create_dir_all(&core.media_dir).unwrap();

    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let f1 = core.media_dir.join("rm-msg.jpg");
    std::fs::write(&f1, b"bytes").unwrap();
    store.upsert_message(&media_item(&chat, "RM-F1", 100, f1.clone())).unwrap();
    ingest::remove_message(&core, &chat, &MessageId::new("RM-F1"));
    assert!(!f1.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());

    let f2 = core.media_dir.join("rm-chat-keep.jpg");
    std::fs::write(&f2, b"bytes").unwrap();
    store.upsert_message(&media_item(&chat, "RM-F2", 110, f2.clone())).unwrap();
    ingest::remove_chat(&core, &chat, 200, true, true);
    assert!(!f2.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());

    let chat2 = ChatId::new(BOB);
    store.upsert_chat(&core.blank_chat(&chat2)).unwrap();
    let f3 = core.media_dir.join("rm-chat-drop.jpg");
    std::fs::write(&f3, b"bytes").unwrap();
    let mut item3 = media_item(&chat2, "RM-F3", 120, f3.clone());
    item3.sender_id = UserId::new(BOB);
    store.upsert_message(&item3).unwrap();
    ingest::remove_chat(&core, &chat2, 200, false, true);
    assert!(!f3.exists());
    assert!(store.get_chat(&chat2).unwrap().is_none());
    assert!(store.pending_file_deletes().unwrap().is_empty());

    let mut image = wa::message::ImageMessage::default();
    image.jpeg_thumbnail = Some(b"thumb".to_vec());
    image.mimetype = Some("image/jpeg".into());
    image.url = Some("https://example.invalid/s.jpg".into());
    let mut status_msg = wa::Message::default();
    status_msg.image_message = MessageField::some(image);
    let inbound = dm_inbound(
        "ST-THUMB",
        ANA,
        "status@broadcast",
        false,
        300,
        status_msg,
    );
    ingest::status_message(&core, &inbound);
    let thumb = core
        .status_media_path(&MessageId::new("ST-THUMB"), "jpg")
        .with_extension("thumb.jpg");
    assert!(thumb.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&thumb).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn l1_second_history_chunk_repeating_unread_count_does_not_add_extra_unread() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);

    let mut conv1 = wa::Conversation::default();
    conv1.id = ANA.into();
    conv1.conversation_timestamp = Some(200);
    conv1.unread_count = Some(1);
    conv1.messages = vec![history_entry("M2", 200, false, wa::Message::text("newer"))];
    let mut sync1 = wa::HistorySync::default();
    sync1.conversations = vec![conv1];
    ingest::history(&core, &sync1);
    assert_eq!(
        store.get_message(&chat, &MessageId::new("M2")).unwrap().unwrap().receipt,
        ReceiptState::Delivered
    );
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    let mut conv2 = wa::Conversation::default();
    conv2.id = ANA.into();
    conv2.conversation_timestamp = Some(200);
    conv2.unread_count = Some(1);
    conv2.messages = vec![history_entry("M1", 100, false, wa::Message::text("older"))];
    let mut sync2 = wa::HistorySync::default();
    sync2.conversations = vec![conv2];
    ingest::history(&core, &sync2);

    assert_eq!(
        store.get_message(&chat, &MessageId::new("M1")).unwrap().unwrap().receipt,
        ReceiptState::Read
    );
    assert_eq!(
        store.get_message(&chat, &MessageId::new("M2")).unwrap().unwrap().receipt,
        ReceiptState::Delivered
    );
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);
}

#[test]
fn l6_remove_message_preserves_marked_unread_flag() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.unread_count = 2;
    summary.last_message_ts = 200;
    store.upsert_chat(&summary).unwrap();
    store.set_marked_unread(&chat, true).unwrap();
    store
        .upsert_message(&make_text_item(&chat, "MK1", 100, false, "one"))
        .unwrap();
    store
        .upsert_message(&make_text_item(&chat, "MK2", 200, false, "two"))
        .unwrap();

    ingest::remove_message(&core, &chat, &MessageId::new("MK2"));
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);
    ingest::remove_message(&core, &chat, &MessageId::new("MK1"));
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    let plain = ChatId::new(BOB);
    let mut plain_summary = core.blank_chat(&plain);
    plain_summary.unread_count = 1;
    store.upsert_chat(&plain_summary).unwrap();
    let mut plain_msg = make_text_item(&plain, "PL1", 100, false, "gone");
    plain_msg.sender_id = UserId::new(BOB);
    store.upsert_message(&plain_msg).unwrap();
    ingest::remove_message(&core, &plain, &MessageId::new("PL1"));
    assert_eq!(store.get_chat(&plain).unwrap().unwrap().unread_count, 0);
}
