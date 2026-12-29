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
    let mut m1 = wa::Message::text("hello");
    m1.set_ephemeral_expiration(86_400);
    rig.receive(dm("M1"), m1);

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

fn sqlite_core() -> (Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    static NEXT_DIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-appstate-test-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    core.set_own(crate::whatsapp::jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (store, core, app)
}

#[test]
fn favorite_chat_ids_preserves_unfetched_favorites_when_toggling_another() {
    use crate::whatsapp::actions;
    let rig = Rig::new();
    let unfetched = ChatId::new("15558888888@s.whatsapp.net");
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    rig.store.upsert_chat(&rig.core.blank_chat(&ana)).unwrap();
    rig.store.upsert_chat(&rig.core.blank_chat(&bob)).unwrap();
    rig.store
        .replace_favorite_chats(&[unfetched.clone(), ana.clone()])
        .unwrap();

    let mut ids = actions::favorite_chat_ids(&rig.core);
    ids.sort();
    assert_eq!(ids, vec![ANA.to_owned(), unfetched.0.clone()]);

    rig.core.set_chat_favorite(&bob, true);
    let mut after = actions::favorite_chat_ids(&rig.core);
    after.sort();
    assert_eq!(
        after,
        vec![ANA.to_owned(), BOB.to_owned(), unfetched.0.clone()]
    );
}

#[test]
fn deferred_chat_flags_persist_across_core_recreation() {
    use whatsapp_rust::types::events::FavoritesUpdate;
    let (store, core1, _app1) = sqlite_core();
    let pending = ChatId::new(ANA);
    core1.set_flags(
        &pending,
        ChatFlags {
            pinned: Some(true),
            muted_until: Some(None),
            archived: Some(true),
            ..ChatFlags::default()
        },
    );
    core1.set_chat_locked(&pending, true);
    core1.set_chat_favorite(&pending, true);
    drop(core1);

    let (app2, worker2) = bridge::channel(None);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-appstate-recreate-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core2 = Arc::new(Core::new(store.clone(), worker2.sink(), dir));
    let materialized = core2.blank_chat(&pending);
    assert!(materialized.pinned);
    assert_eq!(materialized.muted_until, None);
    assert!(materialized.archived);
    assert!(materialized.locked);
    assert!(materialized.favorite);
    assert!(store.get_deferred_chat_flags(&pending).unwrap().is_some());
    store.upsert_chat_clearing_deferred(&materialized).unwrap();
    assert_eq!(store.get_deferred_chat_flags(&pending).unwrap(), None);

    let cleared = ChatId::new(BOB);
    core2.set_chat_favorite(&cleared, true);
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_000);
    crate::whatsapp::ingest::handle(
        &core2,
        &Event::FavoritesUpdate(
            FavoritesUpdate::builder()
                .timestamp(ts)
                .action(Box::new(wa::sync_action_value::FavoritesAction::default()))
                .from_full_sync(false)
                .build(),
        ),
    );
    let after_clear = core2.blank_chat(&cleared);
    assert!(!after_clear.favorite);
    drop(app2);
}

#[test]
fn out_of_order_star_delete_for_me_and_message_label_stage_and_apply() {
    use whatsapp_rust::types::events::{
        DeleteMessageForMeUpdate, MessageLabelAssociationUpdate, StarUpdate,
    };
    let (store, core, _app) = sqlite_core();
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_050);
    let ana_jid = crate::whatsapp::jid::parse(ANA).unwrap();
    let ana_chat = ChatId::new(ANA);

    let mut star_action = wa::sync_action_value::StarAction::default();
    star_action.starred = Some(true);
    crate::whatsapp::ingest::handle(
        &core,
        &Event::StarUpdate(
            StarUpdate::builder()
                .chat_jid(ana_jid.clone())
                .message_id("M-LBL".into())
                .from_me(false)
                .timestamp(ts)
                .action(Box::new(star_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let mut label_action = wa::sync_action_value::LabelAssociationAction::default();
    label_action.labeled = Some(true);
    crate::whatsapp::ingest::handle(
        &core,
        &Event::MessageLabelAssociationUpdate(
            MessageLabelAssociationUpdate::builder()
                .label_id("vip".into())
                .chat_jid(ana_jid.clone())
                .message_id("M-LBL".into())
                .timestamp(ts)
                .action(Box::new(label_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    crate::whatsapp::ingest::handle(
        &core,
        &Event::DeleteMessageForMeUpdate(
            DeleteMessageForMeUpdate::builder()
                .chat_jid(ana_jid.clone())
                .message_id("M-DEL".into())
                .from_me(false)
                .timestamp(ts)
                .action(Box::new(wa::sync_action_value::DeleteMessageForMeAction::default()))
                .from_full_sync(false)
                .build(),
        ),
    );

    assert_eq!(core.storage_failures(), 0);
    assert!(store.get_message(&ana_chat, &MessageId::new("M-LBL")).unwrap().is_none());

    let receive = |id: &str| {
        let info = MessageInfo {
            source: MessageSource {
                chat: ana_jid.clone(),
                sender: ana_jid.clone(),
                is_from_me: false,
                is_group: false,
                ..MessageSource::default()
            },
            id: id.into(),
            push_name: "Ana".into(),
            timestamp: ts,
            ..MessageInfo::default()
        };
        crate::whatsapp::ingest::handle(&core, &batch(wa::Message::text(id), info));
    };

    receive("M-LBL");
    let saved = store
        .get_message(&ana_chat, &MessageId::new("M-LBL"))
        .unwrap()
        .unwrap();
    assert!(saved.starred);
    assert_eq!(saved.label_ids, vec!["vip".to_owned()]);

    receive("M-DEL");
    assert!(store.get_message(&ana_chat, &MessageId::new("M-DEL")).unwrap().is_none());
}

#[test]
fn stale_edit_and_reaction_timestamps_do_not_clobber_message() {
    let rig = Rig::new();
    rig.receive_at(dm("M1"), 200, wa::Message::text("original"));

    rig.receive_at(dm("E-SKEW"), 150, edit("M1", "skew-edit"));
    rig.receive_at(dm("R-SKEW"), 150, reaction("M1", "👎"));
    let after_skew = rig.stored(ANA, "M1").unwrap();
    assert_eq!(after_skew.kind, MessageKind::Text("skew-edit".into()));
    assert!(after_skew.edited);
    assert_eq!(after_skew.reactions[0].emoji, "👎");

    rig.receive_at(dm("E-NEW"), 205, edit("M1", "v2"));
    assert_eq!(
        rig.stored(ANA, "M1").unwrap().kind,
        MessageKind::Text("v2".into())
    );

    rig.receive_at(dm("E-OLD"), 200, edit("M1", "clobber"));
    assert_eq!(
        rig.stored(ANA, "M1").unwrap().kind,
        MessageKind::Text("v2".into())
    );

    rig.receive_at(dm("E-NEWER"), 210, edit("M1", "v3"));
    assert_eq!(
        rig.stored(ANA, "M1").unwrap().kind,
        MessageKind::Text("v3".into())
    );

    rig.receive_at(dm("R-NEW"), 200, reaction("M1", "👍"));
    assert_eq!(rig.stored(ANA, "M1").unwrap().reactions[0].emoji, "👍");
    rig.receive_at(dm("R-OLD-RM"), 180, reaction("M1", ""));
    assert_eq!(rig.stored(ANA, "M1").unwrap().reactions[0].emoji, "👍");
    rig.receive_at(dm("R-RM"), 220, reaction("M1", ""));
    assert!(rig.stored(ANA, "M1").unwrap().reactions.is_empty());
    rig.receive_at(dm("R-STALE"), 210, reaction("M1", "🔥"));
    assert!(rig.stored(ANA, "M1").unwrap().reactions.is_empty());
}
