use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn history_sync_ingests_conversations_and_keeps_early_flags() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.core.set_flags(
        &chat,
        ChatFlags {
            pinned: Some(true),
            ..ChatFlags::default()
        },
    );
    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.name = Some("Ana Pérez".into());
    conversation.unread_count = Some(2);
    conversation.mute_end_time = Some(u64::MAX);
    conversation.messages = vec![
        entry("H3", 300, revoke("H2")),
        entry("H2", 200, wa::Message::text("second")),
        entry("H1", 100, wa::Message::text("first")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    assert_eq!(ingest::history(&rig.core, &sync), vec![(chat, 2)]);

    let summary = rig.chat(ANA);
    assert_eq!(summary.title, "Ana Pérez");
    assert_eq!(summary.unread_count, 1);
    assert_eq!(summary.last_message_ts, 200);
    assert_eq!(summary.last_message_preview, "This message was deleted");
    assert_eq!(summary.muted_until, Some(MUTED_FOREVER));
    assert!(summary.pinned);
    assert!(rig.stored(ANA, "H2").unwrap().deleted);
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
}

#[test]
fn history_conversation_batches_existing_updates_new_messages_and_wire_senders() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Core::new(store.clone(), worker.sink(), dir);
    let own_str = "15559999999@s.whatsapp.net";
    let own = jid::parse(own_str).unwrap();
    core.set_own(Some(&own), None);
    let chat = ChatId::new(GROUP);

    store
        .upsert_message(&MessageItem {
            id: MessageId::new("H1"),
            chat_id: chat.clone(),
            sender_id: UserId::new(own_str),
            sender_name: "You".into(),
            outgoing: true,
            timestamp: 100,
            seq: 0,
            kind: MessageKind::Text("existing".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Sent,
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
        })
        .unwrap();
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("H2"),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 250,
            seq: 0,
            kind: MessageKind::Unavailable,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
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
        })
        .unwrap();

    let lid = "777111@lid";
    let pn = "15550003333@s.whatsapp.net";
    let info =
        |id: &str, ts: u64, from_me: bool, participant: Option<&str>, message: wa::Message| {
            let mut key = wa::MessageKey::default();
            key.id = Some(id.into());
            key.from_me = Some(from_me);
            key.participant = participant.map(str::to_owned);
            let mut info = wa::WebMessageInfo::default();
            info.key = MessageField::some(key);
            info.message = MessageField::some(message);
            info.message_timestamp = Some(ts);
            info
        };
    let wrap = |info: wa::WebMessageInfo| {
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };

    let mut h1 = info("H1", 100, true, None, wa::Message::text("existing"));
    h1.starred = Some(true);
    h1.status = Some(wa::web_message_info::Status::DELIVERY_ACK);
    let mut conversation = wa::Conversation::default();
    conversation.id = GROUP.into();
    conversation.name = Some("Team Sync".into());
    conversation.unread_count = Some(2);
    conversation.conversation_timestamp = Some(300);
    conversation.messages = vec![
        wrap(h1),
        wrap(info(
            "H2",
            200,
            false,
            Some(ANA),
            wa::Message::text("replaced placeholder"),
        )),
        wrap(info(
            "H3",
            300,
            false,
            Some(lid),
            wa::Message::text("fresh group message"),
        )),
    ];
    let mut mapping = wa::PhoneNumberToLIDMapping::default();
    mapping.pn_jid = Some(pn.into());
    mapping.lid_jid = Some(lid.into());
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    sync.phone_number_to_lid_mappings = vec![mapping];

    assert_eq!(ingest::history(&core, &sync), vec![(chat.clone(), 2)]);

    let h1 = store
        .get_message(&chat, &MessageId::new("H1"))
        .unwrap()
        .unwrap();
    assert!(h1.starred);
    assert_eq!(h1.receipt, ReceiptState::Delivered);
    assert_eq!(h1.kind, MessageKind::Text("existing".into()));

    let h2 = store
        .get_message(&chat, &MessageId::new("H2"))
        .unwrap()
        .unwrap();
    assert_eq!(h2.kind, MessageKind::Text("replaced placeholder".into()));
    assert_eq!(h2.timestamp, 200);

    let h3 = store
        .get_message(&chat, &MessageId::new("H3"))
        .unwrap()
        .unwrap();
    assert_eq!(h3.kind, MessageKind::Text("fresh group message".into()));
    assert_eq!(h3.sender_id, UserId::new(pn));
    assert_eq!(h3.timestamp, 300);
    assert!(
        store
            .get_raw_message(&chat, &MessageId::new("H3"))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.get_wire_sender(&chat, &MessageId::new("H3")).unwrap(),
        Some(lid.to_owned())
    );

    let summary = store.get_chat(&chat).unwrap().unwrap();
    assert_eq!(summary.title, "Team Sync");
    assert_eq!(summary.last_message_ts, 300);
    assert_eq!(summary.last_message_preview, "fresh group message");
    assert_eq!(summary.unread_count, 2);
}

fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65_535).collect()
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunks.len();
        out.push(u8::from(last));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

#[test]
fn on_demand_history_sync_reports_session_and_added_messages() {
    use whatsapp_rust::types::events::LazyHistorySync;
    use whatsapp_rust::waproto::protobuf::Message as _;

    let rig = Rig::new();
    let mut key = wa::MessageKey::default();
    key.id = Some("H1".into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text("older"));
    info.message_timestamp = Some(100);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);
    let event = Event::HistorySync(Box::new(
        LazyHistorySync::new(compressed.into(), raw.len(), 3, None, None)
            .with_peer_data_request_session_id(Some("session-1".into())),
    ));

    let signals = ingest::handle(&rig.core, &event);
    assert!(signals.contains(&ingest::Signal::OnDemandHistorySynced {
        session_id: "session-1".into(),
        chats: vec![(ChatId::new(ANA), 1)],
    }));
    assert_eq!(
        ingest::history(&rig.core, &sync),
        vec![(ChatId::new(ANA), 0)]
    );
}

#[test]
fn history_stream_ingests_conversations_applies_lid_mappings_and_marks_staged_chunk_ingested() {
    use whatsapp_rust::types::events::LazyHistorySync;
    use whatsapp_rust::waproto::protobuf::Message as _;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);

    let lid = "777123@lid";
    let mut key = wa::MessageKey::default();
    key.id = Some("LH1".into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text("hello from lid"));
    info.message_timestamp = Some(100);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = lid.into();
    conversation.messages = vec![entry];

    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let mut mapping = wa::PhoneNumberToLIDMapping::default();
    mapping.pn_jid = Some(ANA.into());
    mapping.lid_jid = Some(lid.into());
    sync.phone_number_to_lid_mappings = vec![mapping];
    let mut pushname = wa::Pushname::default();
    pushname.id = Some(ANA.into());
    pushname.pushname = Some("Ana Push".into());
    sync.pushnames = vec![pushname];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);

    let staged = StagedHistoryKey {
        chat: "15559999999@s.whatsapp.net".into(),
        sender: "15559999999@s.whatsapp.net".into(),
        id: "sync-chunk-1".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(100),
        progress: Some(100),
        session_id: Some("session-1".into()),
    };
    store
        .stage_history_chunk(&staged, &meta, &compressed, 50)
        .unwrap();

    let event = Event::HistorySync(Box::new(
        LazyHistorySync::new(compressed.into(), raw.len(), 0, Some(100), Some(100))
            .with_peer_data_request_session_id(Some("session-1".into())),
    ));
    let signals = ingest::handle(&core, &event);
    assert!(signals.contains(&ingest::Signal::OnDemandHistorySynced {
        session_id: "session-1".into(),
        chats: vec![(ChatId::new(ANA), 1)],
    }));
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    let chat = ChatId::new(ANA);
    assert_eq!(core.canonical_str(lid), ANA);
    assert!(core.get_chat(&ChatId::new(lid)).is_none());
    let stored = core.get_message(&chat, &MessageId::new("LH1")).unwrap();
    assert_eq!(stored.kind, MessageKind::Text("hello from lid".into()));
    assert_eq!(stored.sender_id, UserId::new(ANA));
    assert_eq!(
        core.contact(ANA).and_then(|contact| contact.push_name),
        Some("Ana Push".into())
    );
}

#[test]
fn recover_staged_chunks_ingests_persisted_chunk_on_startup() {
    use whatsapp_rust::waproto::protobuf::Message as _;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);

    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some("RS1".into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(wa::Message::text("recovered"));
    info.message_timestamp = Some(200);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);

    let key = StagedHistoryKey {
        chat: "15559999999@s.whatsapp.net".into(),
        sender: "15559999999@s.whatsapp.net".into(),
        id: "sync-recover-1".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(3),
        chunk_order: Some(0),
        progress: Some(100),
        session_id: None,
    };
    store
        .stage_history_chunk(&key, &meta, &compressed, crate::whatsapp::core::now())
        .unwrap();

    crate::whatsapp::worker::recover_staged_chunks(&core);
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    let stored = core
        .get_message(&ChatId::new(ANA), &MessageId::new("RS1"))
        .unwrap();
    assert_eq!(stored.kind, MessageKind::Text("recovered".into()));

    let bad_key = StagedHistoryKey {
        id: "sync-recover-2".into(),
        ..key
    };
    store
        .stage_history_chunk(
            &bad_key,
            &meta,
            b"not a zlib payload",
            crate::whatsapp::core::now(),
        )
        .unwrap();
    crate::whatsapp::worker::recover_staged_chunks(&core);
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_pending_staged_history_notifications(i64::MAX)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn history_sync_ingests_ephemeral_timers_and_pin_keep_actions() {
    let rig = Rig::new();
    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = key("H1");
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut pin_message = wa::Message::default();
    pin_message.pin_in_chat_message = MessageField::some(pin);
    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key("H1");
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    let mut keep_message = wa::Message::default();
    keep_message.keep_in_chat_message = MessageField::some(keep);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.ephemeral_expiration = Some(86_400);
    let base = crate::whatsapp::core::now() as u64;
    let mut h1 = wa::Message::text("first");
    h1.set_ephemeral_expiration(86_400);
    conversation.messages = vec![
        entry("H1", base - 100, h1),
        entry("H2", base - 50, pin_message),
        entry("H3", base - 40, keep_message),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 86_400);
    assert_eq!(rig.chat(ANA).pinned_message_id, Some(MessageId::new("H1")));
    assert!(rig.stored(ANA, "H1").unwrap().kept);
}

#[test]
fn history_metadata_deduplicates_pushnames_and_keeps_last_non_empty() {
    let rig = Rig::new();
    let pushname = |id: &str, name: Option<&str>| {
        let mut entry = wa::Pushname::default();
        entry.id = Some(id.into());
        entry.pushname = name.map(str::to_owned);
        entry
    };
    let mut sync = wa::HistorySync::default();
    sync.pushnames = vec![
        pushname(ANA, Some("First")),
        pushname("15550001111:4@s.whatsapp.net", Some("Second")),
        pushname(ANA, Some("")),
        pushname(ANA, None),
    ];
    ingest::apply_history_metadata(&rig.core, &sync);
    assert_eq!(
        rig.core.contact(ANA).and_then(|contact| contact.push_name),
        Some("Second".into())
    );
}


#[test]
fn history_repairs_earlier_timestamp_of_existing_incoming_message() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    rig.receive_at(dm("WRONG"), base + 10_000, wa::Message::text("original"));
    assert_eq!(rig.stored(ANA, "WRONG").unwrap().timestamp, base + 10_000);
    let entry = |ts: u64| {
        let mut key = wa::MessageKey::default();
        key.id = Some("WRONG".into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(wa::Message::text("original"));
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let sync_at = |ts: u64| {
        let mut conversation = wa::Conversation::default();
        conversation.id = ANA.into();
        conversation.messages = vec![entry(ts)];
        let mut sync = wa::HistorySync::default();
        sync.conversations = vec![conversation];
        sync
    };
    ingest::history(&rig.core, &sync_at(base as u64));
    assert_eq!(rig.stored(ANA, "WRONG").unwrap().timestamp, base);
    assert_eq!(rig.chat(ANA).last_message_ts, base);
    assert_eq!(rig.chat(ANA).last_message_preview, "original");

    ingest::history(&rig.core, &sync_at((base + 5_000) as u64));
    assert_eq!(rig.stored(ANA, "WRONG").unwrap().timestamp, base);
}

#[test]
fn history_same_second_ties_are_saved_oldest_first_from_newest_first_stream() {
    let rig = Rig::new();
    let entry = |id: &str, ts: u64, order: Option<u64>| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(wa::Message::text(id));
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry.msg_order_id = order;
        entry
    };
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![
        entry("newest", 1_700_000_100, None),
        entry("older-2", 1_700_000_100, None),
        entry("older-3", 1_700_000_100, None),
        entry("oldest", 1_700_000_100, None),
        entry("next-second", 1_700_000_101, None),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);
    let page = rig
        .store
        .list_messages(&ChatId::new(ANA), None, 10)
        .unwrap();
    assert_eq!(
        page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["oldest", "older-3", "older-2", "newest", "next-second"]
    );
    let seqs: Vec<i64> = page.iter().map(|m| m.seq).collect();
    assert_eq!(seqs, [1, 2, 3, 4, 5]);

    let rig = Rig::new();
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![
        entry("third", 1_700_000_200, Some(3)),
        entry("first", 1_700_000_200, Some(1)),
        entry("second", 1_700_000_200, Some(2)),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);
    let page = rig
        .store
        .list_messages(&ChatId::new(ANA), None, 10)
        .unwrap();
    assert_eq!(
        page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["first", "second", "third"]
    );

    let rig = Rig::new();
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![
        entry("third", 1_700_000_300, Some(3)),
        entry("no-order", 1_700_000_300, None),
        entry("first", 1_700_000_300, Some(1)),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);
    let page = rig
        .store
        .list_messages(&ChatId::new(ANA), None, 10)
        .unwrap();
    assert_eq!(
        page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["first", "no-order", "third"]
    );
}

#[test]
fn history_stream_prepass_resolves_lid_participants_and_pushnames_before_conversations() {
    use whatsapp_rust::waproto::protobuf::Message as _;

    let rig = Rig::new();
    let lid = "888222@lid";
    let mut key = wa::MessageKey::default();
    key.id = Some("G-LID".into());
    key.from_me = Some(false);
    key.participant = Some(lid.into());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text("from lid participant"));
    info.message_timestamp = Some(1_700_000_500);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = GROUP.into();
    conversation.messages = vec![entry];
    let mut mapping = wa::PhoneNumberToLIDMapping::default();
    mapping.pn_jid = Some(ANA.into());
    mapping.lid_jid = Some(lid.into());
    let mut pushname = wa::Pushname::default();
    pushname.id = Some(lid.into());
    pushname.pushname = Some("Ana Prepass".into());
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    sync.phone_number_to_lid_mappings = vec![mapping];
    sync.pushnames = vec![pushname];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);
    ingest::history_stream(&rig.core, &compressed, raw.len() as u64).unwrap();
    let stored = rig.stored(GROUP, "G-LID").unwrap();
    assert_eq!(stored.sender_id, UserId::new(ANA));
    assert_eq!(stored.sender_name, "Ana Prepass");
}

#[test]
fn older_history_preserves_app_state_poll_votes_event_rsvps_and_skips_expired_pins() {
    let rig = Rig::new();
    let base = crate::whatsapp::core::now();
    let chat = ChatId::new(ANA);
    let secret = [42u8; 32];
    rig.receive_at(dm("P1"), base - 300, poll_message(&secret));
    rig.receive_at(dm("PV1"), base - 290, poll_update("P1", &secret, ANA, ANA, &["Yes"]));
    rig.receive_at(dm("EV1"), base - 280, event_message(&secret));
    rig.receive_at(
        dm("ER1"),
        base - 270,
        event_response(
            "EV1",
            &secret,
            ANA,
            ANA,
            wa::message::event_response_message::EventResponseType::Going,
            (base - 260) * 1000,
            2,
        ),
    );
    rig.receive_at(dm("LATEST"), base - 10, wa::Message::text("latest"));
    rig.core.set_flags(
        &chat,
        ChatFlags {
            pinned: Some(true),
            archived: Some(true),
            muted_until: Some(Some(MUTED_FOREVER)),
            ..ChatFlags::default()
        },
    );
    rig.core.set_chat_ephemeral(&chat, 604_800);
    let wrap = |id: &str, ts: u64, msg: wa::Message, emoji: Option<&str>| {
        let mut msg_key = wa::MessageKey::default();
        msg_key.id = Some(id.into());
        msg_key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(msg_key);
        info.message = MessageField::some(msg);
        info.message_timestamp = Some(ts);
        if let Some(text) = emoji {
            let mut r = wa::Reaction::default();
            r.key = key(id);
            r.text = Some(text.into());
            info.reactions = vec![r];
        }
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut expired_pin = wa::message::PinInChatMessage::default();
    expired_pin.key = key("OLD1");
    expired_pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut expired_pin_msg = wa::Message::default();
    expired_pin_msg.pin_in_chat_message = MessageField::some(expired_pin);
    let mut pin_ctx = wa::MessageContextInfo::default();
    pin_ctx.message_add_on_duration_in_secs = Some(60);
    expired_pin_msg.message_context_info = MessageField::some(pin_ctx);
    let mut ephemeral = wa::message::ProtocolMessage::default();
    ephemeral.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
    ephemeral.ephemeral_expiration = Some(3_600);
    let mut eph_msg = wa::Message::default();
    eph_msg.protocol_message = MessageField::some(ephemeral);
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some((base - 400) as u64);
    conv.pinned = Some(0);
    conv.archived = Some(false);
    conv.mute_end_time = Some(0);
    conv.ephemeral_expiration = Some(3_600);
    conv.unread_count = Some(9);
    conv.messages = vec![
        wrap("OLD1", (base - 500) as u64, wa::Message::text("old"), None),
        wrap("EXPPIN", (base - 450) as u64, expired_pin_msg, None),
        wrap("EPH1", (base - 440) as u64, eph_msg, None),
        wrap("P1", (base - 300) as u64, poll_message(&secret), Some("👍")),
        wrap("EV1", (base - 280) as u64, event_message(&secret), Some("🎉")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.sync_type = wa::history_sync::HistorySyncType::ON_DEMAND;
    sync.conversations = vec![conv];
    ingest::history(&rig.core, &sync);
    let summary = rig.chat(ANA);
    assert!(summary.pinned);
    assert!(summary.archived);
    assert_eq!(summary.muted_until, Some(MUTED_FOREVER));
    assert_eq!(summary.ephemeral_expiration, 604_800);
    assert_eq!(summary.unread_count, 3);
    assert_eq!(summary.pinned_message_id, None);
    assert_eq!(rig.stored(ANA, "OLD1").unwrap().receipt, ReceiptState::Read);
    let poll = rig.stored(ANA, "P1").unwrap();
    assert_eq!(poll.reactions[0].emoji, "👍");
    assert!(matches!(&poll.kind, MessageKind::Poll { votes, .. } if votes.len() == 1));
    let event = rig.stored(ANA, "EV1").unwrap();
    assert_eq!(event.reactions[0].emoji, "🎉");
    assert!(matches!(&event.kind, MessageKind::Event { responses, .. } if responses.len() == 1));
    let empty_rig = Rig::new();
    let mut only_chat = empty_rig.core.blank_chat(&chat);
    only_chat.last_message_ts = base - 10;
    empty_rig.store.upsert_chat(&only_chat).unwrap();
    let mut empty_conv = wa::Conversation::default();
    empty_conv.id = ANA.into();
    assert_eq!(
        ingest::write_history_summary_locked(
            &empty_rig.core,
            &chat,
            false,
            &empty_conv,
            false,
            Some(only_chat),
        )
        .unwrap()
        .last_message_ts,
        base - 10
    );
}
