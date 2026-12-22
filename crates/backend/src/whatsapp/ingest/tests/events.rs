use crate::whatsapp::test_support::*;

#[test]
fn group_ticks_turn_blue_only_when_everyone_read() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let member = |id: &str| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "G".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![member("me"), member(ANA), member(BOB)],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        })
        .unwrap();
    let ids = [MessageId::new("M1")];
    assert!(
        rig.core
            .group_reads(&chat, &ids, &UserId::new(ANA))
            .0
            .is_empty()
    );
    assert_eq!(rig.core.group_reads(&chat, &ids, &UserId::new(BOB)).0, ids);
}

#[test]
fn ingests_pins_keeps_ephemeral_view_once_and_link_previews() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hello"));

    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = key("M1");
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(pin);
    let mut info = wa::MessageContextInfo::default();
    info.message_add_on_duration_in_secs = Some(86_400);
    message.message_context_info = MessageField::some(info);
    rig.receive(dm("PIN1"), message);
    let summary = rig.chat(ANA);
    assert_eq!(summary.pinned_message_id, Some(MessageId::new("M1")));
    let until = summary.pinned_until.unwrap();
    assert!(until > crate::whatsapp::core::now());

    let mut unpin = wa::message::PinInChatMessage::default();
    unpin.key = key("M1");
    unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(unpin);
    rig.receive(dm("PIN2"), message);
    assert_eq!(rig.chat(ANA).pinned_message_id, None);

    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key("M1");
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(keep);
    rig.receive(dm("KEEP1"), message);
    assert!(rig.stored(ANA, "M1").unwrap().kept);

    let mut undo = wa::message::KeepInChatMessage::default();
    undo.key = key("M1");
    undo.keep_type = Some(wa::KeepType::UndoKeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(undo);
    rig.receive(dm("KEEP2"), message);
    assert!(!rig.stored(ANA, "M1").unwrap().kept);

    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
    protocol.ephemeral_expiration = Some(604_800);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    rig.receive(dm("EPH1"), message);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 604_800);

    let mut context = wa::ContextInfo::default();
    context.expiration = Some(86_400);
    rig.receive(
        dm("EPH2"),
        wa::Message::text_with_context("disappearing", context),
    );
    assert_eq!(
        rig.stored(ANA, "EPH2").unwrap().ephemeral_expiration,
        86_400
    );

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.view_once = Some(true);
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut view_once = wa::Message::default();
    view_once.view_once_message_v2 = MessageField::some(wrapper);
    rig.receive(dm("VO1"), view_once);
    let stored = rig.stored(ANA, "VO1").unwrap();
    assert!(stored.view_once);
    assert!(matches!(stored.kind, MessageKind::Image { .. }));

    let mut extended = wa::message::ExtendedTextMessage::default();
    extended.text = Some("see https://example.com".into());
    extended.matched_text = Some("https://example.com".into());
    extended.title = Some("Example".into());
    extended.description = Some("An example page".into());
    extended.jpeg_thumbnail = Some(vec![1, 2, 3]);
    let mut link = wa::Message::default();
    link.extended_text_message = MessageField::some(extended);
    rig.receive(dm("LP1"), link);
    let stored = rig.stored(ANA, "LP1").unwrap();
    let preview = stored.link_preview.unwrap();
    assert_eq!(preview.url, "https://example.com");
    assert_eq!(preview.title.as_deref(), Some("Example"));
    assert_eq!(preview.description.as_deref(), Some("An example page"));
    let thumbnail = preview.thumbnail_path.unwrap();
    assert_eq!(std::fs::read(&thumbnail).unwrap(), [1, 2, 3]);
    let _ = std::fs::remove_file(thumbnail);
}

#[test]
fn poll_votes_decrypt_and_last_vote_wins_and_pending_votes_apply() {
    let rig = Rig::new();
    let secret = [0x44u8; 32];
    rig.receive(from("POLL1", GROUP, ANA), poll_message(&secret));
    let group = ChatId::new(GROUP);
    assert_eq!(
        rig.store
            .get_message_secret(&group, &MessageId::new("POLL1"))
            .unwrap(),
        Some(secret.to_vec())
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    assert!(matches!(
        &stored.kind,
        MessageKind::Poll { question, options, votes, .. }
            if question == "Lunch?"
                && options.len() == 2
                && votes.is_empty()
    ));

    rig.receive(
        from("V1", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &["Yes"]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].voter_id, UserId::new(BOB));
    assert_eq!(votes[0].voter_name.as_deref(), Some("Ana"));
    assert_eq!(votes[0].selected, vec!["Yes".to_owned()]);

    rig.receive(
        from("V2", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &["No"]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].selected, vec!["No".to_owned()]);

    rig.receive(
        from("V3", GROUP, BOB),
        poll_update("POLL1", &secret, ANA, BOB, &[]),
    );
    let stored = rig.stored(GROUP, "POLL1").unwrap();
    assert!(matches!(&stored.kind, MessageKind::Poll { votes, .. } if votes.is_empty()));

    rig.receive(
        from("V-PENDING", GROUP, BOB),
        poll_update("POLL2", &secret, ANA, BOB, &["Yes"]),
    );
    assert!(rig.stored(GROUP, "POLL2").is_none());
    assert_eq!(rig.store.data().pending_mutations.len(), 1);
    rig.receive(from("POLL2", GROUP, ANA), poll_message(&secret));
    let stored = rig.stored(GROUP, "POLL2").unwrap();
    let MessageKind::Poll { votes, .. } = &stored.kind else {
        panic!("poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].voter_id, UserId::new(BOB));
    assert!(rig.store.data().pending_mutations.is_empty());
}

#[test]
fn event_responses_decrypt_and_last_response_wins_and_pending_applies() {
    use wa::message::event_response_message::EventResponseType;
    let rig = Rig::new();
    let secret = [0x66u8; 32];
    rig.receive(from("EV1", GROUP, ANA), event_message(&secret));
    let group = ChatId::new(GROUP);
    assert_eq!(
        rig.store
            .get_message_secret(&group, &MessageId::new("EV1"))
            .unwrap(),
        Some(secret.to_vec())
    );
    rig.receive(
        from("R1", GROUP, BOB),
        event_response(
            "EV1",
            &secret,
            ANA,
            BOB,
            EventResponseType::Going,
            1_700_000_000_000,
            2,
        ),
    );
    let stored = rig.stored(GROUP, "EV1").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].user_id, UserId::new(BOB));
    assert_eq!(responses[0].status, EventRsvpStatus::Going);
    assert_eq!(responses[0].extra_guests, 2);
    assert_eq!(responses[0].timestamp, 1_700_000_000);

    rig.receive(
        from("R2", GROUP, BOB),
        event_response(
            "EV1",
            &secret,
            ANA,
            BOB,
            EventResponseType::Maybe,
            1_700_000_010_000,
            0,
        ),
    );
    let stored = rig.stored(GROUP, "EV1").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, EventRsvpStatus::Maybe);
    assert_eq!(responses[0].timestamp, 1_700_000_010);

    rig.receive(
        from("R-PENDING", GROUP, BOB),
        event_response(
            "EV2",
            &secret,
            ANA,
            BOB,
            EventResponseType::NotGoing,
            1_700_000_020_000,
            0,
        ),
    );
    assert!(rig.stored(GROUP, "EV2").is_none());
    rig.receive(from("EV2", GROUP, ANA), event_message(&secret));
    let stored = rig.stored(GROUP, "EV2").unwrap();
    let MessageKind::Event { responses, .. } = &stored.kind else {
        panic!("event");
    };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, EventRsvpStatus::NotGoing);
    assert!(rig.store.data().pending_mutations.is_empty());
}
