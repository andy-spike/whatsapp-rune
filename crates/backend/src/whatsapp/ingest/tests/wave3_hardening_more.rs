use super::wave3_hardening::*;
use crate::storage::{
    IncomingScheduledEnvelope, PendingMutationKind, PendingScheduledReveal, StoredChatFlags,
};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::types::events::{
    BatchOrigin, InboundMessage, MessageBatch, OwnUsernameInfo, OwnUsernameUpdate,
    ScheduledMessageRevealed, ServerAck,
};
use whatsapp_rust::waproto::protobuf::Message as _;

#[test]
fn remote_revoke_and_server_ack_scrub_deleted_messages_and_pop_pending_actions() {
    let (store, core, _app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let media_file = core.media_dir.join("revoke-me.bin");
    std::fs::create_dir_all(&core.media_dir).unwrap();
    std::fs::write(&media_file, b"secret-bytes").unwrap();
    let mut item = make_text_item(&chat, "RM1", 100, false, "sensitive text");
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(12),
            width: None,
            height: None,
            local_path: Some(media_file.clone()),
            thumbnail_path: None,
            remote_ref: None,
            status: MediaStatus::Ready,
        },
        caption: Some("sensitive caption".into()),
    };
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &item.id, b"raw-secret").unwrap();
    let author = ingest::Author { id: ANA.into(), from_me: false };
    ingest::revoke(&core, &chat, &item.id, &author, false, 120);
    let scrubbed = store.get_message(&chat, &item.id).unwrap().unwrap();
    assert!(scrubbed.deleted);
    assert_eq!(scrubbed.kind, MessageKind::Text(String::new()));
    assert!(store.get_raw_message(&chat, &item.id).unwrap().is_none());
    assert!(!media_file.exists());

    let own_file = core.media_dir.join("own-revoke.bin");
    std::fs::write(&own_file, b"own-secret").unwrap();
    let mut own_item = make_text_item(&chat, "OWN1", 200, true, "own sensitive");
    own_item.kind = MessageKind::Document {
        media: MediaMeta {
            mime_type: "application/pdf".into(),
            size_bytes: Some(10),
            width: None,
            height: None,
            local_path: Some(own_file.clone()),
            thumbnail_path: None,
            remote_ref: None,
            status: MediaStatus::Ready,
        },
        file_name: "doc.pdf".into(),
        caption: Some("secret doc".into()),
    };
    store.upsert_message(&own_item).unwrap();
    store.set_raw_message(&chat, &own_item.id, b"own-raw").unwrap();
    assert!(core.take_nack_or_register(
        "ACK-REV".into(),
        crate::whatsapp::core::PendingAction::Revoke {
            chat: chat.clone(),
            id: own_item.id.clone(),
        },
    ).is_none());
    assert!(!store.get_message(&chat, &own_item.id).unwrap().unwrap().deleted);
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ACK-REV".into())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .build(),
    );
    assert!(core.take_pending_action("ACK-REV").is_none());
    let own_scrubbed = store.get_message(&chat, &own_item.id).unwrap().unwrap();
    assert!(own_scrubbed.deleted);
    assert_eq!(own_scrubbed.kind, MessageKind::Text(String::new()));
    assert!(store.get_raw_message(&chat, &own_item.id).unwrap().is_none());
    assert!(!own_file.exists());

    assert!(core.take_nack_or_register(
        "ACK-EDIT".into(),
        crate::whatsapp::core::PendingAction::Edit {
            chat: chat.clone(),
            id: MessageId::new("E1"),
            new_body: "new".into(),
            new_mentions: Vec::new(),
            new_raw: Vec::new(),
            edited_at: 100,
        },
    ).is_none());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ACK-EDIT".into())
            .class("message".into())
            .build(),
    );
    assert!(core.take_pending_action("ACK-EDIT").is_none());

    let nack_item = make_text_item(&chat, "NACK1", 300, true, "keep me");
    store.upsert_message(&nack_item).unwrap();
    assert!(core.take_nack_or_register(
        "NACK-REV".into(),
        crate::whatsapp::core::PendingAction::Revoke {
            chat: chat.clone(),
            id: nack_item.id.clone(),
        },
    ).is_none());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("NACK-REV".into())
            .class("message".into())
            .error("479".into())
            .build(),
    );
    let restored = store.get_message(&chat, &nack_item.id).unwrap().unwrap();
    assert!(!restored.deleted);
    assert_eq!(restored.kind, MessageKind::Text("keep me".into()));
}

#[test]
fn scheduled_envelopes_reveals_and_pending_mutations_are_non_destructive_on_failure() {
    let (store, core, _app, db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let (sealed_msg, _right_key) = sealed_hey("rk-bad", [0x11; 32]);
    let wrong_key = whatsapp_rust::wacore::scheduled::ScheduledRevealKey::from_bytes([0xff; 32]);
    store
        .save_incoming_scheduled_envelope(&IncomingScheduledEnvelope {
            reveal_key_id: "rk-bad".into(),
            chat_id: chat.clone(),
            message_id: MessageId::new("SCH-BAD"),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            wire_sender: Some(ANA.into()),
            outgoing: false,
            timestamp: 100,
            scheduled_at: 200,
            raw_proto: sealed_msg.encode_to_vec(),
            created_at: 100,
            ephemeral_expiration: 0,
        })
        .unwrap();
    ingest::handle(
        &core,
        &Event::ScheduledMessageRevealed(Box::new(
            ScheduledMessageRevealed::builder()
                .reveal_key_id("rk-bad".into())
                .reveal_key(wrong_key.clone())
                .chat(jid::parse(ANA).unwrap())
                .scheduled_at(200)
                .build(),
        )),
    );
    assert!(store.get_incoming_scheduled_envelope_for_chat(&chat, "rk-bad").unwrap().is_some());

    store
        .save_pending_scheduled_reveal(&PendingScheduledReveal {
            reveal_key_id: "rk-bad-env".into(),
            chat_id: Some(chat.clone()),
            reveal_key: wrong_key.as_bytes().to_vec(),
            scheduled_at: Some(250),
            created_at: 200,
        })
        .unwrap();
    let (bad_env_msg, _) = sealed_hey("rk-bad-env", [0x12; 32]);
    receive_live(
        &core,
        MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        "SCH-BAD-ENV",
        250,
        bad_env_msg,
    );
    assert!(store.get_pending_scheduled_reveal_for_chat(&chat, "rk-bad-env").unwrap().is_some());

    let msg = make_text_item(&chat, "PM1", 100, false, "hello");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.upsert_message(&msg).unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: msg.id.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 110,
            kind: PendingMutationKind::Star { starred: true },
        })
        .unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: msg.id.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 120,
            kind: PendingMutationKind::Edit { body: "edited".into() },
        })
        .unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_star BEFORE UPDATE OF starred ON messages
         BEGIN SELECT RAISE(ABORT, 'star fail'); END;",
    )
    .unwrap();
    ingest::apply_pending_mutations(&core, &chat, &msg.id);
    assert_eq!(store.get_message(&chat, &msg.id).unwrap().unwrap().kind, MessageKind::Text("edited".into()));
    let remaining = store.list_pending_mutations(&chat, &msg.id).unwrap();
    assert_eq!(remaining.len(), 1);
    assert!(matches!(remaining[0].1.kind, PendingMutationKind::Star { starred: true }));

    conn.execute_batch("DROP TRIGGER fail_star;").unwrap();
    ingest::apply_pending_mutations(&core, &chat, &msg.id);
    assert!(store.get_message(&chat, &msg.id).unwrap().unwrap().starred);
    assert!(store.list_pending_mutations(&chat, &msg.id).unwrap().is_empty());
}

#[test]
fn deferred_flags_survive_history_apply_state_and_revealed_envelope_announces_committed() {
    let (store, core, app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    store
        .save_deferred_chat_flags(
            &chat,
            &StoredChatFlags {
                pinned: Some(false),
                archived: Some(false),
                muted_until: Some(None),
                locked: Some(true),
                favorite: Some(true),
            },
        )
        .unwrap();
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some(500);
    conv.pinned = Some(1);
    conv.archived = Some(true);
    conv.mute_end_time = Some(u64::MAX);
    conv.messages = vec![history_entry("H1", 500, false, wa::Message::text("old"))];
    let mut sync = wa::HistorySync::default();
    sync.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);
    let summary = store.get_chat(&chat).unwrap().unwrap();
    assert!(!summary.pinned);
    assert!(!summary.archived);
    assert_eq!(summary.muted_until, None);
    assert!(summary.locked);
    assert!(summary.favorite);
    assert_eq!(store.get_deferred_chat_flags(&chat).unwrap(), None);

    drain_events(&app);
    let (sealed_msg, reveal_key) = sealed_hey("rk-commit", [0x33; 32]);
    let now_ts = crate::whatsapp::core::now();
    store
        .save_pending_scheduled_reveal(&PendingScheduledReveal {
            reveal_key_id: "rk-commit".into(),
            chat_id: Some(chat.clone()),
            reveal_key: reveal_key.as_bytes().to_vec(),
            scheduled_at: Some(now_ts),
            created_at: now_ts,
        })
        .unwrap();
    let ana = jid::parse(ANA).unwrap();
    let inbound = InboundMessage::builder()
        .message(Arc::new(sealed_msg))
        .info(Arc::new(MessageInfo {
            source: MessageSource {
                chat: ana.clone(),
                sender: ana,
                ..MessageSource::default()
            },
            id: "SCH-COMMIT".into(),
            push_name: "Ana".into(),
            timestamp: whatsapp_rust::time::from_secs_or_now(now_ts),
            ..MessageInfo::default()
        }))
        .build();
    ingest::persist_batch(&core, std::slice::from_ref(&inbound));
    assert!(store.get_pending_scheduled_reveal_for_chat(&chat, "rk-commit").unwrap().is_none());
    let committed_event = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound.clone()]))
            .origin(BatchOrigin::Live)
            .hook_committed(true)
            .build(),
    );
    ingest::handle(&core, &committed_event);
    assert!(
        drain_events(&app)
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.message_id == MessageId::new("SCH-COMMIT")))
    );
    assert!(!core.take_committed_message(&chat, &MessageId::new("SCH-COMMIT")));

    core.record_committed_message(chat.clone(), MessageId::new("SCH-COMMIT"));
    ingest::drain_committed(&core, std::slice::from_ref(&inbound));
    assert!(!core.take_committed_message(&chat, &MessageId::new("SCH-COMMIT")));
}

#[test]
fn history_edit_replaces_unavailable_remove_chat_counts_exact_unread_and_own_username_updates() {
    let (store, core, app, _db) = sqlite_core();
    let chat = ChatId::new(ANA);
    let mut placeholder = make_text_item(&chat, "U1", 100, false, "");
    placeholder.kind = MessageKind::Unavailable;
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.upsert_message(&placeholder).unwrap();

    let mut proto = wa::message::ProtocolMessage::default();
    proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    proto.key = key("U1");
    proto.edited_message = MessageField::some(wa::Message::text("recovered edit"));
    let mut edit_outer = wa::Message::default();
    edit_outer.protocol_message = MessageField::some(proto);
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![history_entry("U1", 100, false, edit_outer)];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);
    let replaced = store.get_message(&chat, &MessageId::new("U1")).unwrap().unwrap();
    assert!(replaced.edited);
    assert_eq!(replaced.kind, MessageKind::Text("recovered edit".into()));

    let big_chat = ChatId::new(BOB);
    let mut big_summary = core.blank_chat(&big_chat);
    big_summary.unread_count = 60;
    store.upsert_chat(&big_summary).unwrap();
    for i in 1..=55 {
        let mut msg = make_text_item(&big_chat, &format!("B{i}"), 1_000 + i, false, "msg");
        msg.sender_id = UserId::new(BOB);
        msg.deleted = i <= 5;
        store.upsert_message(&msg).unwrap();
    }
    let big_lid = ChatId::new("999003@lid");
    core.merge_chats(&big_lid, &big_chat);
    ingest::remove_chat(&core, &big_lid, 500, true, true);
    assert_eq!(store.get_chat(&big_chat).unwrap().unwrap().unread_count, 50);

    let marked_chat = ChatId::new(GROUP);
    let mut marked_summary = core.blank_chat(&marked_chat);
    marked_summary.unread_count = 1;
    store.upsert_chat(&marked_summary).unwrap();
    store.set_marked_unread(&marked_chat, true).unwrap();
    let mut old_in = make_text_item(&marked_chat, "MK1", 100, false, "old");
    old_in.receipt = ReceiptState::Read;
    store.upsert_message(&old_in).unwrap();
    ingest::remove_chat(&core, &marked_chat, 50, true, true);
    assert_eq!(store.get_chat(&marked_chat).unwrap().unwrap().unread_count, 1);

    let merged_lid = ChatId::new("999004@lid");
    let merged_pn = ChatId::new(ANA);
    let mg_ts = crate::whatsapp::core::now();
    let mut m_item = make_text_item(&merged_pn, "MG1", mg_ts, false, "initial");
    m_item.ephemeral_expiration = 86_400;
    store.upsert_message(&m_item).unwrap();
    core.merge_chats(&merged_lid, &merged_pn);
    let ana_author = ingest::Author { id: ANA.into(), from_me: false };
    ingest::edit(&core, &merged_lid, &MessageId::new("MG1"), &ana_author, "edited-via-lid", mg_ts + 10);
    assert_eq!(store.get_message(&merged_pn, &MessageId::new("MG1")).unwrap().unwrap().kind, MessageKind::Text("edited-via-lid".into()));
    ingest::react(&core, &merged_lid, &MessageId::new("MG1"), &ana_author, "👍".into(), mg_ts + 20, false);
    assert_eq!(store.get_message(&merged_pn, &MessageId::new("MG1")).unwrap().unwrap().reactions.len(), 1);
    ingest::keep_changed(&core, &merged_lid, &MessageId::new("MG1"), true, false, &ana_author);
    assert!(store.get_message(&merged_pn, &MessageId::new("MG1")).unwrap().unwrap().kept);
    let comment_in = InboundMessage::builder()
        .message(Arc::new(wa::Message::text("nice")))
        .info(Arc::new(MessageInfo {
            source: MessageSource {
                chat: jid::parse("999004@lid").unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..MessageSource::default()
            },
            id: "CM1".into(),
            push_name: "Ana".into(),
            timestamp: whatsapp_rust::time::from_secs_or_now(230),
            ..MessageInfo::default()
        }))
        .build();
    ingest::ingest_comment(&core, &comment_in, &merged_lid, &ana_author, "MG1", 230);
    assert_eq!(core.comments(&merged_pn, &MessageId::new("MG1")).len(), 1);
    ingest::stage_poll_vote(&core, &merged_lid, &MessageId::new("MG-POLL"), &ana_author, ANA, &[1], &[2], 240);
    ingest::stage_event_response(&core, &merged_lid, &MessageId::new("MG-EV"), &ana_author, ANA, &[3], &[4], 250);
    assert_eq!(store.list_pending_mutations(&merged_pn, &MessageId::new("MG-POLL")).unwrap().len(), 1);
    assert_eq!(store.list_pending_mutations(&merged_pn, &MessageId::new("MG-EV")).unwrap().len(), 1);
    ingest::revoke(&core, &merged_lid, &MessageId::new("MG1"), &ana_author, false, 260);
    assert!(store.get_message(&merged_pn, &MessageId::new("MG1")).unwrap().unwrap().deleted);
    let mut staged_rev = PendingMutation {
        chat_id: merged_pn.clone(),
        target_id: MessageId::new("MG-STAGED"),
        author_id: UserId::new(ANA),
        from_me: false,
        timestamp: 270,
        kind: PendingMutationKind::Star { starred: true },
    };
    staged_rev.chat_id = merged_pn.clone();
    store.upsert_message(&make_text_item(&merged_pn, "MG-STAGED", 265, false, "star me")).unwrap();
    store.save_pending_mutation(&staged_rev).unwrap();
    ingest::apply_pending_mutations(&core, &merged_lid, &MessageId::new("MG-STAGED"));
    assert!(store.get_message(&merged_pn, &MessageId::new("MG-STAGED")).unwrap().unwrap().starred);

    let own_lid = jid::parse("123456@lid").unwrap();
    drain_events(&app);
    ingest::handle(
        &core,
        &Event::OwnUsernameUpdate(
            OwnUsernameUpdate::builder()
                .lid(own_lid.clone())
                .info(
                    OwnUsernameInfo::builder()
                        .username("  my_handle  ".into())
                        .state("ACTIVE".into())
                        .build(),
                )
                .build(),
        ),
    );
    let own_id = UserId::new("15559999999@s.whatsapp.net");
    assert_eq!(store.get_contact(&own_id).unwrap().unwrap().username.as_deref(), Some("my_handle"));
    assert_eq!(core.own_username().as_deref(), Some("my_handle"));
    let events = drain_events(&app);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ContactInfoLoaded(c) if c.id == own_id && c.username.as_deref() == Some("my_handle")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::OwnProfileLoaded(p) if p.username.as_deref() == Some("my_handle")
    )));

    ingest::handle(
        &core,
        &Event::OwnUsernameUpdate(
            OwnUsernameUpdate::builder()
                .lid(own_lid.clone())
                .build(),
        ),
    );
    assert_eq!(core.own_username().as_deref(), Some("my_handle"));

    ingest::handle(
        &core,
        &Event::OwnUsernameUpdate(
            OwnUsernameUpdate::builder()
                .lid(own_lid)
                .info(
                    OwnUsernameInfo::builder()
                        .username("my_handle".into())
                        .context("REVOKED".into())
                        .build(),
                )
                .build(),
        ),
    );
    assert_eq!(store.get_contact(&own_id).unwrap().unwrap().username, None);
    assert_eq!(core.own_username(), None);
}
