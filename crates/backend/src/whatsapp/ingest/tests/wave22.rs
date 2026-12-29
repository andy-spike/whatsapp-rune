use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::types::events::{
    BatchOrigin, DecryptFailMode, InboundMessage, MessageBatch, ScheduledMessageRevealed,
    UnavailableType, UndecryptableMessage,
};
use whatsapp_rust::types::presence::ReceiptType;
use whatsapp_rust::waproto::protobuf::Message as _;

fn sqlite_core() -> (Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-wave22-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (store, core, app)
}

fn receive_live(core: &Core, source: MessageSource, id: &str, ts: i64, msg: wa::Message) {
    let info = MessageInfo {
        source,
        id: id.into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(ts),
        ..MessageInfo::default()
    };
    let inbound = InboundMessage::builder()
        .message(Arc::new(msg))
        .info(Arc::new(info))
        .build();
    ingest::handle(
        core,
        &Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from(vec![inbound]))
                .origin(BatchOrigin::Live)
                .build(),
        ),
    );
}

fn history_entry(id: &str, ts: u64, from_me: bool, msg: wa::Message) -> wa::HistorySyncMsg {
    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some(id.into());
    msg_key.from_me = Some(from_me);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(msg);
    info.message_timestamp = Some(ts);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    entry
}

fn edit_msg(target: &str, edited: wa::Message) -> wa::Message {
    let mut proto = wa::message::ProtocolMessage::default();
    proto.key = key(target);
    proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    proto.edited_message = MessageField::some(edited);
    let mut outer = wa::Message::default();
    outer.protocol_message = MessageField::some(proto);
    outer
}

fn drain_events(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

fn sealed_hey(
    reveal_key_id: &str,
    secret: [u8; 32],
) -> (wa::Message, whatsapp_rust::wacore::scheduled::ScheduledRevealKey) {
    let mut reveal = wa::message::ConditionalRevealMessage::default();
    reveal.conditional_reveal_message_type = Some(
        wa::message::conditional_reveal_message::ConditionalRevealMessageType::SCHEDULED_MESSAGE,
    );
    reveal.reveal_key_id = Some(reveal_key_id.into());
    reveal.enc_iv = Some(vec![0x5a; 12]);
    reveal.enc_payload = Some(vec![
        0x8d, 0x33, 0x8c, 0x3b, 0xcb, 0x28, 0x6b, 0x3e, 0x8b, 0xa2, 0xda, 0x1a, 0x3e, 0x1a,
        0x8e, 0xa7, 0xf4, 0x69, 0x99, 0x6d, 0xd3,
    ]);
    let mut ctx = wa::MessageContextInfo::default();
    ctx.message_secret = Some(secret.to_vec());
    let mut outer = wa::Message::default();
    outer.conditional_reveal_message = MessageField::some(reveal);
    outer.message_context_info = MessageField::some(ctx);
    let key = whatsapp_rust::wacore::scheduled::ScheduledRevealKey::from_bytes(
        std::array::from_fn(|i| i as u8),
    );
    (outer, key)
}

#[test]
fn broadcast_list_messages_and_undecryptable_route_to_sender_direct_chat() {
    let (store, core, _app) = sqlite_core();
    let broadcast = jid::parse("1700000000@broadcast").unwrap();
    let sender_lid = jid::parse("888001@lid").unwrap();
    let ana = jid::parse(ANA).unwrap();

    receive_live(
        &core,
        MessageSource {
            chat: broadcast.clone(),
            sender: sender_lid.clone(),
            sender_alt: Some(ana.clone()),
            is_from_me: false,
            ..MessageSource::default()
        },
        "BC1",
        1_700_000_010,
        wa::Message::text("broadcast hello"),
    );
    let stored = store
        .get_message(&ChatId::new(ANA), &MessageId::new("BC1"))
        .unwrap()
        .unwrap();
    assert_eq!(stored.kind, MessageKind::Text("broadcast hello".into()));
    assert!(store.get_chat(&ChatId::new("1700000000@broadcast")).unwrap().is_none());

    let undecryptable = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(Arc::new(MessageInfo {
                source: MessageSource {
                    chat: broadcast.clone(),
                    sender: sender_lid,
                    sender_alt: Some(ana.clone()),
                    is_from_me: false,
                    ..MessageSource::default()
                },
                id: "BC-U1".into(),
                push_name: "Ana".into(),
                timestamp: whatsapp_rust::time::from_secs_or_now(1_700_000_020),
                ..MessageInfo::default()
            }))
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&core, &undecryptable);
    assert_eq!(
        store
            .get_message(&ChatId::new(ANA), &MessageId::new("BC-U1"))
            .unwrap()
            .unwrap()
            .kind,
        MessageKind::Unavailable
    );

    receive_live(
        &core,
        MessageSource {
            chat: broadcast.clone(),
            sender: jid::parse("15559999999@s.whatsapp.net").unwrap(),
            is_from_me: true,
            ..MessageSource::default()
        },
        "BC-OUT-NONE",
        1_700_000_030,
        wa::Message::text("echo"),
    );
    assert!(
        store
            .get_message(&ChatId::new(ANA), &MessageId::new("BC-OUT-NONE"))
            .unwrap()
            .is_none()
    );

    receive_live(
        &core,
        MessageSource {
            chat: broadcast,
            sender: jid::parse("15559999999@s.whatsapp.net").unwrap(),
            recipient_alt: Some(jid::parse(BOB).unwrap()),
            is_from_me: true,
            ..MessageSource::default()
        },
        "BC-OUT-BOB",
        1_700_000_040,
        wa::Message::text("echo to bob"),
    );
    assert_eq!(
        store
            .get_message(&ChatId::new(BOB), &MessageId::new("BC-OUT-BOB"))
            .unwrap()
            .unwrap()
            .kind,
        MessageKind::Text("echo to bob".into())
    );
}

#[test]
fn history_edited_media_stores_media_kind_raw_proto_and_sha256() {
    let (store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.file_sha256 = Some(vec![7; 32]);
    image.direct_path = Some("/v/img".into());
    let mut img_inner = wa::Message::default();
    img_inner.image_message = MessageField::some(image);

    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    video.caption = Some("clip caption".into());
    let mut vid_inner = wa::Message::default();
    vid_inner.video_message = MessageField::some(video);

    let mut doc = wa::message::DocumentMessage::default();
    doc.mimetype = Some("application/pdf".into());
    doc.file_name = Some("spec.pdf".into());
    let mut doc_inner = wa::Message::default();
    doc_inner.document_message = MessageField::some(doc);

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![
        history_entry("H-IMG", 100, false, edit_msg("H-IMG", img_inner)),
        history_entry("H-VID", 110, false, edit_msg("H-VID", vid_inner)),
        history_entry("H-DOC", 120, false, edit_msg("H-DOC", doc_inner)),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    let img_saved = store.get_message(&chat, &MessageId::new("H-IMG")).unwrap().unwrap();
    assert!(img_saved.edited);
    assert!(matches!(img_saved.kind, MessageKind::Image { caption: None, .. }));
    let img_raw = whatsapp_rust::waproto::codec::message_decode(
        &store.get_raw_message(&chat, &MessageId::new("H-IMG")).unwrap().unwrap(),
    )
    .unwrap();
    assert!(img_raw.image_message.as_option().is_some());
    assert!(img_raw.protocol_message.as_option().is_none());
    let found = store
        .find_media_by_sha256(&[7u8; 32], &ChatId::new("x@s.whatsapp.net"), &MessageId::new("x"), 5)
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].message_id, MessageId::new("H-IMG"));

    let vid_saved = store.get_message(&chat, &MessageId::new("H-VID")).unwrap().unwrap();
    assert!(vid_saved.edited);
    assert!(matches!(
        vid_saved.kind,
        MessageKind::Video { caption: Some(c), .. } if c == "clip caption"
    ));

    let doc_saved = store.get_message(&chat, &MessageId::new("H-DOC")).unwrap().unwrap();
    assert!(doc_saved.edited);
    assert!(matches!(
        doc_saved.kind,
        MessageKind::Document { file_name, caption: None, .. } if file_name == "spec.pdf"
    ));
}

#[test]
fn document_caption_edit_out_of_order_edit_reaction_tombstone_and_event_edit() {
    let (store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ana = jid::parse(ANA).unwrap();
    let source = MessageSource {
        chat: ana.clone(),
        sender: ana.clone(),
        ..MessageSource::default()
    };

    let mut doc = wa::message::DocumentMessage::default();
    doc.mimetype = Some("application/pdf".into());
    doc.file_name = Some("report.pdf".into());
    doc.caption = Some("draft".into());
    let mut doc_msg = wa::Message::default();
    doc_msg.document_message = MessageField::some(doc);
    receive_live(&core, source.clone(), "DOC1", 100, doc_msg);

    receive_live(&core, source.clone(), "E2", 220, edit_msg("DOC1", wa::Message::text("final")));
    receive_live(&core, source.clone(), "E1", 210, edit_msg("DOC1", wa::Message::text("middle")));
    let after = store.get_message(&chat, &MessageId::new("DOC1")).unwrap().unwrap();
    assert!(matches!(
        after.kind,
        MessageKind::Document { caption: Some(c), .. } if c == "final"
    ));
    let raw = whatsapp_rust::waproto::codec::message_decode(
        &store.get_raw_message(&chat, &MessageId::new("DOC1")).unwrap().unwrap(),
    )
    .unwrap();
    assert_eq!(
        raw.document_message.as_option().and_then(|d| d.caption.as_deref()),
        Some("final")
    );

    receive_live(&core, source.clone(), "E3", 230, edit_msg("DOC1", wa::Message::text("")));
    let cleared = store.get_message(&chat, &MessageId::new("DOC1")).unwrap().unwrap();
    assert!(matches!(cleared.kind, MessageKind::Document { caption: None, .. }));
    let raw_cleared = whatsapp_rust::waproto::codec::message_decode(
        &store.get_raw_message(&chat, &MessageId::new("DOC1")).unwrap().unwrap(),
    )
    .unwrap();
    assert_eq!(
        raw_cleared.document_message.as_option().and_then(|d| d.caption.as_deref()),
        None
    );

    receive_live(&core, source.clone(), "RM", 250, reaction("DOC1", ""));
    receive_live(&core, source.clone(), "RX-OLD", 240, reaction("DOC1", "👍"));
    assert!(
        store
            .get_message(&chat, &MessageId::new("DOC1"))
            .unwrap()
            .unwrap()
            .reactions
            .is_empty()
    );

    let mut existing_rx_new = wa::Reaction::default();
    existing_rx_new.key = key("DOC1");
    existing_rx_new.text = Some("🔥".into());
    existing_rx_new.sender_timestamp_ms = Some(300_000);
    let mut existing_rx_old = wa::Reaction::default();
    existing_rx_old.key = key("DOC1");
    existing_rx_old.text = Some("👎".into());
    existing_rx_old.sender_timestamp_ms = Some(290_000);
    let mut h_entry = history_entry("DOC1", 100, false, wa::Message::text("ignored"));
    h_entry.message.get_or_insert_default().reactions = vec![existing_rx_new, existing_rx_old];
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![h_entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);
    let doc_after_history = store.get_message(&chat, &MessageId::new("DOC1")).unwrap().unwrap();
    assert_eq!(doc_after_history.reactions[0].emoji, "🔥");

    let secret = [0x55u8; 32];
    receive_live(&core, source.clone(), "EV1", 400, event_message(&secret));
    receive_live(
        &core,
        source.clone(),
        "EV1-R",
        410,
        event_response(
            "EV1",
            &secret,
            ANA,
            ANA,
            wa::message::event_response_message::EventResponseType::Going,
            410_000,
            1,
        ),
    );
    let mut updated_event = wa::message::EventMessage::default();
    updated_event.name = Some("Updated Meetup".into());
    updated_event.description = Some("New venue".into());
    updated_event.start_time = Some(1_700_010_000);
    updated_event.is_canceled = Some(true);
    let mut event_inner = wa::Message::default();
    event_inner.event_message = MessageField::some(updated_event);
    receive_live(
        &core,
        MessageSource {
            chat: ana.clone(),
            sender: jid::parse(BOB).unwrap(),
            ..MessageSource::default()
        },
        "EV1-BAD",
        415,
        edit_msg("EV1", event_inner.clone()),
    );
    let still_orig = store.get_message(&chat, &MessageId::new("EV1")).unwrap().unwrap();
    assert!(matches!(&still_orig.kind, MessageKind::Event { canceled: false, .. }));

    receive_live(&core, source, "EV1-EDIT", 420, edit_msg("EV1", event_inner));
    let ev_after = store.get_message(&chat, &MessageId::new("EV1")).unwrap().unwrap();
    let MessageKind::Event {
        name,
        description,
        start_time,
        canceled,
        responses,
        ..
    } = ev_after.kind
    else {
        panic!("expected event");
    };
    assert_eq!(name, "Updated Meetup");
    assert_eq!(description.as_deref(), Some("New venue"));
    assert_eq!(start_time, 1_700_010_000);
    assert!(canceled);
    assert_eq!(responses.len(), 1);
}

#[test]
fn scheduled_messages_work_envelope_first_reveal_first_and_history_sync() {
    use whatsapp_rust::wacore::scheduled::ScheduledMessageMetadata;

    let (store, core, app) = sqlite_core();
    let ana = jid::parse(ANA).unwrap();
    let chat = ChatId::new(ANA);
    let source = MessageSource {
        chat: ana.clone(),
        sender: ana.clone(),
        ..MessageSource::default()
    };

    let (sealed1_msg, reveal_key1) = sealed_hey("rk-1", [0x11; 32]);
    let info1 = MessageInfo {
        source: source.clone(),
        id: "SCH1".into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(1_700_000_100),
        meta_info: Some(Box::new(whatsapp_rust::types::message::MsgMetaInfo {
            scheduled: Some(Box::new(ScheduledMessageMetadata::new(
                "rk-1",
                1_700_000_200,
                reveal_key1.clone(),
            ))),
            ..Default::default()
        })),
        ..MessageInfo::default()
    };
    let env1 = InboundMessage::builder()
        .message(Arc::new(sealed1_msg))
        .info(Arc::new(info1))
        .build();
    ingest::handle(
        &core,
        &Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from(vec![env1]))
                .origin(BatchOrigin::Live)
                .build(),
        ),
    );
    assert!(store.get_message(&chat, &MessageId::new("SCH1")).unwrap().is_none());
    drain_events(&app);

    let reveal1 = Event::ScheduledMessageRevealed(Box::new(
        ScheduledMessageRevealed::builder()
            .reveal_key_id("rk-1".into())
            .reveal_key(reveal_key1)
            .chat(ana.clone())
            .scheduled_at(1_700_000_200)
            .build(),
    ));
    ingest::handle(&core, &reveal1);
    let saved1 = store.get_message(&chat, &MessageId::new("SCH1")).unwrap().unwrap();
    assert_eq!(saved1.kind, MessageKind::Text("hey".into()));
    assert_eq!(saved1.timestamp, 1_700_000_200);
    assert_eq!(
        store.get_message_secret(&chat, &MessageId::new("SCH1")).unwrap(),
        Some(vec![0x11; 32])
    );
    assert!(
        drain_events(&app)
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.message_id == MessageId::new("SCH1")))
    );

    let (sealed2_msg, reveal_key2) = sealed_hey("rk-2", [0x22; 32]);
    let reveal2 = Event::ScheduledMessageRevealed(Box::new(
        ScheduledMessageRevealed::builder()
            .reveal_key_id("rk-2".into())
            .reveal_key(reveal_key2)
            .chat(ana.clone())
            .scheduled_at(1_700_000_300)
            .build(),
    ));
    ingest::handle(&core, &reveal2);
    assert!(store.get_message(&chat, &MessageId::new("SCH2")).unwrap().is_none());
    receive_live(&core, source, "SCH2", 1_700_000_250, sealed2_msg);
    let saved2 = store.get_message(&chat, &MessageId::new("SCH2")).unwrap().unwrap();
    assert_eq!(saved2.kind, MessageKind::Text("hey".into()));
    assert_eq!(saved2.timestamp, 1_700_000_300);
    assert_eq!(
        store.get_message_secret(&chat, &MessageId::new("SCH2")).unwrap(),
        Some(vec![0x22; 32])
    );
    assert!(
        drain_events(&app)
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.message_id == MessageId::new("SCH2")))
    );

    let (sealed3_msg, reveal_key3) = sealed_hey("rk-h1", [0x33; 32]);
    let mut entry = history_entry("SCH-H1", 1_700_000_400, true, sealed3_msg);
    let info = entry.message.get_or_insert_default();
    info.message_stub_type = Some(wa::web_message_info::StubType::SCHEDULED_MESSAGE_CREATED);
    let meta = info.scheduled_message_metadata.get_or_insert_default();
    meta.reveal_key_id = Some("rk-h1".into());
    meta.reveal_key = Some(reveal_key3.as_bytes().to_vec());
    meta.scheduled_time = Some(1_700_001_000);
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);
    let list = store.list_scheduled_messages(Some(&chat)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].reveal_key_id, "rk-h1");
    assert_eq!(list[0].preview, "hey");
    assert_eq!(list[0].send_at, 1_700_001_000);
    assert!(
        drain_events(&app)
            .iter()
            .any(|e| matches!(e, BackendEvent::ScheduledMessagesLoaded(items) if items.len() == 1))
    );
    ingest::history(&core, &sync);
    assert_eq!(store.list_scheduled_messages(Some(&chat)).unwrap().len(), 1);
}

#[test]
fn unread_bootstrap_overlap_revoke_marked_unread_normalize_unarchive_and_sweep() {
    let (store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ana = jid::parse(ANA).unwrap();
    let source = MessageSource {
        chat: ana.clone(),
        sender: ana.clone(),
        ..MessageSource::default()
    };

    receive_live(&core, source.clone(), "L1", 300, wa::Message::text("live"));
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some(200);
    conv.unread_count = Some(2);
    conv.pinned = Some(1);
    conv.archived = Some(true);
    conv.mute_end_time = Some(u64::MAX);
    conv.ephemeral_expiration = Some(86_400);
    conv.messages = vec![
        history_entry("H1", 100, false, wa::Message::text("old read")),
        history_entry("H2", 200, false, wa::Message::text("overlap unread")),
        history_entry("L1", 300, false, wa::Message::text("live")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    let summary = store.get_chat(&chat).unwrap().unwrap();
    assert!(summary.pinned);
    assert!(summary.archived);
    assert_eq!(summary.muted_until, Some(MUTED_FOREVER));
    assert_eq!(summary.ephemeral_expiration, 86_400);
    assert_eq!(
        store.get_message(&chat, &MessageId::new("H1")).unwrap().unwrap().receipt,
        ReceiptState::Read
    );
    assert_eq!(
        store.get_message(&chat, &MessageId::new("H2")).unwrap().unwrap().receipt,
        ReceiptState::Delivered
    );
    assert_eq!(summary.unread_count, 2);

    receive_live(&core, source.clone(), "REV-H2", 310, revoke("H2"));
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    let mut mark_action = wa::sync_action_value::MarkChatAsReadAction::default();
    mark_action.read = Some(false);
    let mark_unread = Event::MarkChatAsReadUpdate(
        whatsapp_rust::types::events::MarkChatAsReadUpdate::builder()
            .jid(ana.clone())
            .timestamp(whatsapp_rust::time::from_secs_or_now(320))
            .action(Box::new(mark_action))
            .from_full_sync(false)
            .build(),
    );
    ingest::handle(&core, &mark_unread);
    assert!(store.is_marked_unread(&chat).unwrap());

    receive_live(&core, source.clone(), "REV-L1", 330, revoke("L1"));
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 1);

    ingest::read_elsewhere(&core, &chat, &[MessageId::new("L1")], 340);
    assert!(!store.is_marked_unread(&chat).unwrap());
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 0);

    let mut settings = core.settings();
    settings.keep_chats_archived = true;
    core.set_settings(settings.clone());
    receive_live(&core, source.clone(), "ARCH1", 400, wa::Message::text("stay archived"));
    assert!(store.get_chat(&chat).unwrap().unwrap().archived);

    settings.keep_chats_archived = false;
    core.set_settings(settings);
    receive_live(&core, source.clone(), "ARCH2", 410, wa::Message::text("unarchive me"));
    assert!(!store.get_chat(&chat).unwrap().unwrap().archived);

    let future = crate::whatsapp::core::now() + 5 * 86_400;
    assert_eq!(ingest::normalize_secs(future as u64), Some(future));
    assert_eq!(
        ingest::normalize_secs((future as u64) * 1_000),
        Some(future)
    );
    assert_eq!(
        ingest::normalize_secs(ingest::MAX_VALID_SECS as u64 + 50_000),
        Some(ingest::MAX_VALID_SECS)
    );

    let mut mu_conv = wa::Conversation::default();
    mu_conv.id = BOB.into();
    mu_conv.conversation_timestamp = Some(500);
    mu_conv.marked_as_unread = Some(true);
    let mut mu_sync = wa::HistorySync::default();
    mu_sync.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
    mu_sync.conversations = vec![mu_conv];
    ingest::history(&core, &mu_sync);
    assert!(store.is_marked_unread(&ChatId::new(BOB)).unwrap());
    assert_eq!(store.get_chat(&ChatId::new(BOB)).unwrap().unwrap().unread_count, 1);

    let _ = ingest::handle(
        &core,
        &receipt_event(ANA, ANA, None, true, ReceiptType::ReadSelf, &["ARCH2"], 420),
    );
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 0);

    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat.clone(),
            target_id: MessageId::new("ARCH1"),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 500,
            kind: crate::storage::PendingMutationKind::Star { starred: true },
        })
        .unwrap();
    let empty_sync = wa::HistorySync::default();
    let raw = empty_sync.encode_to_vec();
    let mut compressed = vec![0x78, 0x01, 0x01];
    let len = raw.len() as u16;
    compressed.extend_from_slice(&len.to_le_bytes());
    compressed.extend_from_slice(&(!len).to_le_bytes());
    compressed.extend_from_slice(&raw);
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    compressed.extend_from_slice(&((b << 16) | a).to_be_bytes());
    ingest::history_stream(&core, &compressed, raw.len() as u64).unwrap();
    assert!(
        store
            .get_message(&chat, &MessageId::new("ARCH1"))
            .unwrap()
            .unwrap()
            .starred
    );
}
