use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn a_new_message_updates_the_chat_and_notifies_once() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let events = rig.events();
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.sender_name == "Ana")));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Notify(n) if n.body == "hi" && n.title == "Ana")));
    let chat = rig.chat(ANA);
    assert_eq!((chat.unread_count, chat.title.as_str()), (1, "Ana"));
    assert!(rig.store.get_raw_message(&chat.id, &MessageId::new("M1")).unwrap().is_some());
    rig.receive(dm("M1"), wa::Message::text("hi"));
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    assert_eq!(rig.chat(ANA).unread_count, 1);
    rig.core.set_flags(&ChatId::new(ANA), ChatFlags { muted_until: Some(Some(MUTED_FOREVER)), ..ChatFlags::default() });
    rig.receive(dm("M2"), wa::Message::text("again"));
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
}

#[test]
fn only_the_author_can_edit_or_revoke() {
    let rig = Rig::new();
    let from = |id, sender| Incoming {
        id,
        chat: GROUP,
        sender,
        sender_alt: None,
        from_me: false,
    };
    rig.receive(from("M1", ANA), wa::Message::text("original"));
    rig.receive(from("R1", BOB), revoke("M1"));
    assert!(!rig.stored(GROUP, "M1").unwrap().deleted);

    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key("M1");
    reaction.text = Some("👍".into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    rig.receive(from("X1", BOB), message);
    assert_eq!(rig.stored(GROUP, "M1").unwrap().reactions[0].emoji, "👍");

    let mut edit = wa::message::ProtocolMessage::default();
    edit.key = key("M1");
    edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit.edited_message = MessageField::some(wa::Message::text("edited"));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(edit);
    rig.receive(from("E1", ANA), message);
    let stored = rig.stored(GROUP, "M1").unwrap();
    assert!(stored.edited);
    assert_eq!(rig.chat(GROUP).last_message_preview, "edited");

    rig.receive(from("R2", ANA), revoke("M1"));
    assert!(rig.stored(GROUP, "M1").unwrap().deleted);
}

#[test]
fn out_of_order_edit_revoke_and_reaction_apply_when_target_arrives() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.receive(dm("E-LIVE"), edit("LIVE1", "edited live"));
    rig.receive(dm("X-LIVE"), reaction("LIVE1", "👍"));
    rig.receive(dm("R-LIVE"), revoke("LIVE2"));
    rig.receive(
        Incoming {
            id: "E-BOB",
            chat: ANA,
            sender: BOB,
            sender_alt: None,
            from_me: false,
        },
        edit("LIVE1", "bob hacked"),
    );
    assert_eq!(rig.store.data().pending_mutations.len(), 4);
    let _ = rig.events();

    rig.receive(dm("LIVE1"), wa::Message::text("original live"));
    let live = rig.stored(ANA, "LIVE1").unwrap();
    assert!(live.edited);
    assert_eq!(live.kind, MessageKind::Text("edited live".into()));
    assert_eq!(
        live.reactions
            .iter()
            .map(|r| r.emoji.as_str())
            .collect::<Vec<_>>(),
        vec!["👍"]
    );
    assert!(rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.message_id.as_str() == "LIVE1" && n.body == "edited live"
    )));
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("LIVE1"))
            .unwrap()
            .is_empty()
    );

    let _ = rig.events();
    rig.receive(dm("LIVE2"), wa::Message::text("to revoke"));
    assert!(rig.stored(ANA, "LIVE2").unwrap().deleted);
    assert!(!rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.message_id.as_str() == "LIVE2"
    )));
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("LIVE2"))
            .unwrap()
            .is_empty()
    );

    rig.receive(dm("E-H1"), edit("H1", "edited history"));
    rig.receive(dm("X-H1"), reaction("H1", "🎉"));
    rig.receive(dm("R-H2"), revoke("H2"));
    assert_eq!(rig.store.data().pending_mutations.len(), 3);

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
    conversation.messages = vec![
        entry("H2", 200, wa::Message::text("to revoke history")),
        entry("H1", 100, wa::Message::text("original history")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);

    let history = rig.stored(ANA, "H1").unwrap();
    assert!(history.edited);
    assert_eq!(history.kind, MessageKind::Text("edited history".into()));
    assert_eq!(
        history
            .reactions
            .iter()
            .map(|r| r.emoji.as_str())
            .collect::<Vec<_>>(),
        vec!["🎉"]
    );
    assert!(rig.stored(ANA, "H2").unwrap().deleted);
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("H1"))
            .unwrap()
            .is_empty()
    );
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("H2"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn pending_edit_waits_for_unavailable_placeholder_to_be_replaced() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "U-EDIT".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info)
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    assert_eq!(
        rig.stored(ANA, "U-EDIT").unwrap().kind,
        MessageKind::Unavailable
    );

    rig.receive(dm("E-U"), edit("U-EDIT", "edited after decrypt"));
    assert_eq!(
        rig.stored(ANA, "U-EDIT").unwrap().kind,
        MessageKind::Unavailable
    );
    assert_eq!(rig.store.data().pending_mutations.len(), 1);

    rig.receive(dm("U-EDIT"), wa::Message::text("original secret"));
    let stored = rig.stored(ANA, "U-EDIT").unwrap();
    assert_eq!(
        stored.kind,
        MessageKind::Text("edited after decrypt".into())
    );
    assert!(stored.edited);
    assert!(
        rig.store
            .take_pending_mutations(&ChatId::new(ANA), &MessageId::new("U-EDIT"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn lid_and_phone_addresses_share_one_chat() {
    let rig = Rig::new();
    let lid = "777000@lid";
    let by_lid = |id, alt| Incoming {
        id,
        chat: lid,
        sender: lid,
        sender_alt: alt,
        from_me: false,
    };
    rig.receive(by_lid("M1", None), wa::Message::text("one"));
    assert_eq!(rig.store.list_chats(ChatFilter::All).unwrap().len(), 1);
    rig.receive(by_lid("M2", Some(ANA)), wa::Message::text("two"));
    rig.receive(by_lid("M3", None), wa::Message::text("three"));
    let chats = rig.store.list_chats(ChatFilter::All).unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].id.as_str(), ANA);
    assert_eq!(chats[0].unread_count, 3);
    assert!(rig.stored(ANA, "M1").is_some() && rig.stored(ANA, "M3").is_some());
}

#[test]
fn undecryptable_message_stores_placeholder_and_replaces_when_resent() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "u1".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info.clone())
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);

    let placeholder = rig.stored(ANA, "u1").unwrap();
    assert_eq!(placeholder.kind, MessageKind::Unavailable);
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.receive(dm("u1"), wa::Message::text("finally decrypted"));

    let replaced = rig.stored(ANA, "u1").unwrap();
    assert_eq!(replaced.kind, MessageKind::Text("finally decrypted".into()));
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

#[test]
fn group_undecryptable_placeholder_remembers_wire_sender_for_retry() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let group = "120363000000000001@g.us";
    let lid = "203040904720543@lid";
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(group).unwrap(),
            sender: jid::parse(lid).unwrap(),
            is_group: true,
            ..MessageSource::default()
        },
        id: "U-GROUP".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    });
    let event = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info)
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    let placeholder = rig.stored(group, "U-GROUP").unwrap();
    assert_eq!(placeholder.kind, MessageKind::Unavailable);
    assert_eq!(rig.core.wire_sender(&placeholder), lid);
}

#[test]
fn durability_hook_persists_once_and_announces_on_live_batch() {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};

    let rig = Rig::new();
    let info = MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        id: "d1".into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    };
    let msg = InboundMessage::builder()
        .message(Arc::new(wa::Message::text("durable hello")))
        .info(Arc::new(info))
        .build();
    ingest::persist_batch(&rig.core, std::slice::from_ref(&msg));
    let _ = rig.events();

    let signals = ingest::handle(
        &rig.core,
        &Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from(vec![msg]))
                .origin(BatchOrigin::Live)
                .hook_committed(true)
                .build(),
        ),
    );
    assert!(signals.is_empty());
    assert_eq!(rig.chat(ANA).unread_count, 1);
    assert!(
        rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.message_id.as_str() == "d1"))
    );
}

#[test]
fn announcement_comments_attach_to_parent_and_stay_out_of_main_timeline() {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};

    let rig = Rig::new();
    rig.receive(
        from("POST1", GROUP, ANA),
        wa::Message::text("Community post"),
    );
    let _ = rig.events();
    let source = MessageSource {
        chat: jid::parse(GROUP).unwrap(),
        sender: jid::parse(BOB).unwrap(),
        is_group: true,
        ..MessageSource::default()
    };
    let info = MessageInfo {
        source,
        id: "C1".into(),
        push_name: "Bob".into(),
        ..MessageInfo::default()
    };
    let mut parent_key = wa::MessageKey::default();
    parent_key.id = Some("POST1".into());
    let inbound = InboundMessage::builder()
        .message(Arc::new(wa::Message::text("Nice post!")))
        .info(Arc::new(info))
        .comment_target(Box::new(parent_key))
        .build();
    let event = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound.clone()]))
            .origin(BatchOrigin::Live)
            .build(),
    );
    ingest::handle(&rig.core, &event);
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST1");
    assert!(rig.stored(GROUP, "C1").is_none());
    assert_eq!(rig.store.list_messages(&chat, None, 10).unwrap().len(), 1);
    let comments = rig.core.comments(&chat, &parent);
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "Nice post!");
    assert_eq!(comments[0].sender_name, "Bob");
    assert!(!comments[0].outgoing);
    assert_eq!(comments[0].parent_message_id, parent);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageCommentsLoaded {
            chat: event_chat,
            parent_message_id,
            comments,
        } if event_chat == &chat && parent_message_id == &parent && comments.len() == 1
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CommentCountsUpdated { chat: event_chat, counts }
            if event_chat == &chat && counts == &vec![(parent.clone(), 1)]
    )));
    assert_eq!(rig.chat(GROUP).unread_count, 1);
    assert_eq!(rig.chat(GROUP).last_message_preview, "Community post");

    let duplicate = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound]))
            .origin(BatchOrigin::Live)
            .build(),
    );
    ingest::handle(&rig.core, &duplicate);
    assert_eq!(rig.core.comments(&chat, &parent).len(), 1);
    assert!(
        !rig.events()
            .iter()
            .any(|event| matches!(event, BackendEvent::MessageCommentsLoaded { .. }))
    );
}

#[test]
fn live_media_messages_index_plaintext_sha256() {
    let rig = Rig::new();
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.direct_path = Some("/direct/image".into());
    image.media_key = Some(vec![7; 32]);
    image.file_sha256 = Some(vec![9; 32]);
    image.file_enc_sha256 = Some(vec![8; 32]);
    image.file_length = Some(123);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    rig.receive(dm("MEDIA1"), message);
    let found = rig
        .core
        .store
        .find_media_by_sha256(
            &[9u8; 32],
            &ChatId::new("none@s.whatsapp.net"),
            &MessageId::new("missing"),
            10,
        )
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].chat_id, ChatId::new(ANA));
    assert_eq!(found[0].message_id, MessageId::new("MEDIA1"));
    assert!(found[0].raw_proto.is_some());
}

#[test]
fn chat_preview_tracks_latest_message_mentions_and_clears_when_deleted() {
    let rig = Rig::new();
    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec![ANA.into()];
    let message = wa::Message::text_with_context("@15550001111 hi", context);
    rig.receive(
        Incoming {
            id: "M-MENTION",
            chat: GROUP,
            sender: BOB,
            sender_alt: None,
            from_me: false,
        },
        message,
    );
    assert_eq!(
        rig.chat(GROUP).last_mentions,
        vec![Mention {
            token: "15550001111".into(),
            user: Some(UserId::new(ANA)),
            wire: Some(ANA.into()),
        }]
    );
    rig.receive(
        Incoming {
            id: "R-MENTION",
            chat: GROUP,
            sender: BOB,
            sender_alt: None,
            from_me: false,
        },
        revoke("M-MENTION"),
    );
    assert!(rig.chat(GROUP).last_mentions.is_empty());
}

#[test]
fn load_chats_canonicalizes_lid_mentions() {
    let rig = Rig::new();
    let group = ChatId::new(GROUP);
    let mut summary = rig.core.blank_chat(&group);
    summary.last_message_preview = "@888000 hi".into();
    summary.last_mentions = vec![Mention {
        token: "888000".into(),
        user: Some(UserId::new("888000@lid")),
        wire: Some("888000@lid".into()),
    }];
    rig.store.upsert_chat(&summary).unwrap();
    rig.core.learn(
        &jid::parse("888000@lid").unwrap(),
        &jid::parse(BOB).unwrap(),
    );
    let _ = rig.events();
    rig.core.load_chats(ChatFilter::All);
    let chats = rig.events().into_iter().find_map(|event| match event {
        BackendEvent::ChatsLoaded { chats, .. } => Some(chats),
        _ => None,
    });
    let loaded = chats.expect("chats loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(
        loaded[0].last_mentions,
        vec![Mention {
            token: "888000".into(),
            user: Some(UserId::new(BOB)),
            wire: Some("888000@lid".into()),
        }]
    );
}

#[test]
fn incoming_mentions_resolve_lids_and_everyone() {
    let rig = Rig::new();
    rig.core.learn(
        &jid::parse("888000@lid").unwrap(),
        &jid::parse(BOB).unwrap(),
    );
    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec!["888000@lid".into(), ANA.into()];
    context.non_jid_mentions = Some(1);
    let message = wa::Message::text_with_context("@888000 and @15550001111, @all hi", context);
    let from = Incoming {
        id: "G1",
        chat: GROUP,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    };
    rig.receive(from, message);

    let stored = rig.stored(GROUP, "G1").unwrap();
    assert_eq!(
        stored.mentions,
        vec![
            Mention {
                token: "888000".into(),
                user: Some(UserId::new(BOB)),
                wire: Some("888000@lid".into()),
            },
            Mention {
                token: "15550001111".into(),
                user: Some(UserId::new(ANA)),
                wire: Some(ANA.into()),
            },
            Mention::everyone("all"),
        ]
    );
}


fn undecryptable_event(chat: &str, sender: &str, id: &str, ts: i64, from_me: bool) -> Event {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..MessageSource::default()
    };
    let info = Arc::new(MessageInfo {
        source,
        id: id.into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::Timestamp::from_secs(ts).unwrap(),
        ..MessageInfo::default()
    });
    Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(info)
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    )
}

#[test]
fn resent_placeholder_keeps_original_time_and_chat_order_in_direct_chat() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    ingest::handle(&rig.core, &undecryptable_event(ANA, ANA, "U1", base, false));
    rig.receive_at(dm("N1"), base + 5, wa::Message::text("five"));
    rig.receive_at(dm("N2"), base + 16, wa::Message::text("sixteen"));
    assert_eq!(rig.chat(ANA).last_message_preview, "sixteen");
    assert_eq!(rig.chat(ANA).last_message_ts, base + 16);
    let _ = rig.events();
    rig.receive_at(dm("U1"), base + 10_000, wa::Message::text("original greeting"));
    let stored = rig.stored(ANA, "U1").unwrap();
    assert_eq!(stored.kind, MessageKind::Text("original greeting".into()));
    assert_eq!(stored.timestamp, base);
    let page = rig.store.list_messages(&ChatId::new(ANA), None, 10).unwrap();
    let ordering: Vec<(&str, i64)> = page.iter().map(|m| (m.id.as_str(), m.timestamp)).collect();
    assert_eq!(ordering, vec![("U1", base), ("N1", base + 5), ("N2", base + 16)]);
    let summary = rig.chat(ANA);
    assert_eq!(summary.last_message_preview, "sixteen");
    assert_eq!(summary.last_message_ts, base + 16);
    assert_eq!(summary.unread_count, 3);
    let upserts: Vec<ChatSummary> = rig
        .events()
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::ChatUpserted(chat) => Some(chat),
            _ => None,
        })
        .collect();
    let last = upserts.last().unwrap();
    assert_eq!(last.last_message_preview, "sixteen");
    assert_eq!(last.last_message_ts, base + 16);
}

#[test]
fn resent_placeholder_keeps_original_time_in_group_chat() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    ingest::handle(&rig.core, &undecryptable_event(GROUP, ANA, "UG", base, false));
    rig.receive_at(from("NG1", GROUP, ANA), base + 5, wa::Message::text("five"));
    rig.receive_at(from("NG2", GROUP, ANA), base + 16, wa::Message::text("sixteen"));
    rig.receive_at(from("UG", GROUP, ANA), base + 10_000, wa::Message::text("group hi"));
    let stored = rig.stored(GROUP, "UG").unwrap();
    assert_eq!(stored.kind, MessageKind::Text("group hi".into()));
    assert_eq!(stored.timestamp, base);
    let page = rig.store.list_messages(&ChatId::new(GROUP), None, 10).unwrap();
    assert_eq!(
        page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["UG", "NG1", "NG2"]
    );
    let summary = rig.chat(GROUP);
    assert_eq!(summary.last_message_preview, "sixteen");
    assert_eq!(summary.last_message_ts, base + 16);
}

#[test]
fn resent_own_placeholder_keeps_original_time_and_existing_own_message_ignores_late_resend() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    let mine = |id| Incoming { id, chat: ANA, sender: ANA, sender_alt: None, from_me: true };
    ingest::handle(&rig.core, &undecryptable_event(ANA, ANA, "UO", base, true));
    rig.receive_at(mine("UO"), base + 10_000, wa::Message::text("my message"));
    let stored = rig.stored(ANA, "UO").unwrap();
    assert_eq!(stored.kind, MessageKind::Text("my message".into()));
    assert_eq!(stored.timestamp, base);
    rig.receive_at(mine("MINE"), base, wa::Message::text("sent"));
    rig.receive_at(mine("MINE"), base + 10_000, wa::Message::text("sent"));
    assert_eq!(rig.stored(ANA, "MINE").unwrap().timestamp, base);
    rig.receive_at(mine("MINE"), base + 120, wa::Message::text("sent"));
    assert_eq!(rig.stored(ANA, "MINE").unwrap().timestamp, base + 120);
}

#[test]
fn placeholder_later_than_resend_or_with_zero_time_uses_new_time() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    ingest::handle(&rig.core, &undecryptable_event(ANA, ANA, "LATE", base + 50, false));
    rig.receive_at(dm("LATE"), base, wa::Message::text("earlier"));
    assert_eq!(rig.stored(ANA, "LATE").unwrap().timestamp, base);
    ingest::handle(&rig.core, &undecryptable_event(ANA, ANA, "ZERO", 0, false));
    rig.receive_at(dm("ZERO"), base + 3, wa::Message::text("fresh"));
    let zero = rig.stored(ANA, "ZERO").unwrap();
    assert_eq!(zero.timestamp, base + 3);
    assert_eq!(rig.chat(ANA).last_message_preview, "fresh");
    assert_eq!(rig.chat(ANA).last_message_ts, base + 3);
}

#[test]
fn undecryptable_ignores_hide_mode_and_respects_read_watermarks() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};
    let rig = Rig::new();
    let make = |id: &str, ts: i64, mode: DecryptFailMode| {
        let info = Arc::new(MessageInfo {
            source: MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..MessageSource::default()
            },
            id: id.into(),
            push_name: "Ana".into(),
            timestamp: whatsapp_rust::Timestamp::from_secs(ts).unwrap(),
            ..MessageInfo::default()
        });
        Event::UndecryptableMessage(
            UndecryptableMessage::builder()
                .info(info)
                .is_unavailable(true)
                .unavailable_type(UnavailableType::Unknown)
                .decrypt_fail_mode(mode)
                .build(),
        )
    };
    ingest::handle(&rig.core, &make("HIDE1", 200, DecryptFailMode::Hide));
    assert!(rig.stored(ANA, "HIDE1").is_none());
    assert!(rig.store.get_chat(&ChatId::new(ANA)).unwrap().is_none());
    rig.core.record_read_inclusive(&ChatId::new(ANA), 300);
    ingest::handle(&rig.core, &make("READ1", 250, DecryptFailMode::Show));
    assert_eq!(rig.stored(ANA, "READ1").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 0);
}

#[test]
fn committed_live_dedupes_skips_revoked_and_notifies_reactions() {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};
    let rig = Rig::new();
    let make = |id: &str, msg: wa::Message, from_me: bool| {
        let info = MessageInfo {
            source: MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                is_from_me: from_me,
                ..MessageSource::default()
            },
            id: id.into(),
            push_name: "Ana".into(),
            ..MessageInfo::default()
        };
        InboundMessage::builder().message(Arc::new(msg)).info(Arc::new(info)).build()
    };
    let commit = |msg: InboundMessage, origin: BatchOrigin| {
        ingest::handle(
            &rig.core,
            &Event::Messages(
                MessageBatch::builder()
                    .messages(Arc::from(vec![msg]))
                    .origin(origin)
                    .hook_committed(true)
                    .build(),
            ),
        )
    };
    let m1 = make("C1", wa::Message::text("once"), false);
    ingest::persist_batch(&rig.core, std::slice::from_ref(&m1));
    let _ = rig.events();
    commit(m1.clone(), BatchOrigin::Live);
    assert_eq!(
        rig.events().iter().filter(|e| matches!(e, BackendEvent::Notify(_))).count(),
        1
    );
    ingest::persist_batch(&rig.core, std::slice::from_ref(&m1));
    let _ = rig.events();
    commit(m1, BatchOrigin::Live);
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let m2 = make("C2", wa::Message::text("revoked"), false);
    ingest::persist_batch(&rig.core, std::slice::from_ref(&m2));
    rig.receive(dm("REV-C2"), revoke("C2"));
    let _ = rig.events();
    commit(m2, BatchOrigin::Live);
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let m3 = make("C3", wa::Message::text("offline"), false);
    ingest::persist_batch(&rig.core, std::slice::from_ref(&m3));
    let _ = rig.events();
    commit(m3.clone(), BatchOrigin::OfflineDrain);
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    ingest::persist_batch(&rig.core, std::slice::from_ref(&m3));
    commit(m3, BatchOrigin::Live);
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let own = make("OUT-C", wa::Message::text("mine"), true);
    ingest::persist_batch(&rig.core, std::slice::from_ref(&own));
    let _ = rig.events();
    let rx = make("RX-C", reaction("OUT-C", "🔥"), false);
    ingest::persist_batch(&rig.core, std::slice::from_ref(&rx));
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    commit(rx.clone(), BatchOrigin::Live);
    assert!(
        rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(n) if n.body.contains("reacted 🔥")))
    );
    ingest::persist_batch(&rig.core, std::slice::from_ref(&rx));
    commit(rx, BatchOrigin::Live);
    assert!(!rig.events().iter().any(|e| matches!(e, BackendEvent::Notify(_))));
}
