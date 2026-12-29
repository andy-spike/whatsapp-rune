use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::types::events::{
    EncDecryptFailed, EncDecryptFailureReason, InboundMessage, ReachoutTimelock,
    ReachoutTimelockUpdate, StatusPrivacyUpdate, UsernameDelete, UsernameSet,
};
use whatsapp_rust::waproto::protobuf::{EnumValue, Message as _};

fn sqlite_core() -> (Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-wave3-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (store, core, app)
}

fn drain_events(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

fn stub_entry(
    id: &str,
    ts: u64,
    stub: wa::web_message_info::StubType,
    params: &[&str],
) -> wa::HistorySyncMsg {
    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some(id.into());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message_timestamp = Some(ts);
    info.message_stub_type = Some(stub);
    info.message_stub_parameters = params.iter().map(|p| (*p).to_owned()).collect();
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    entry
}

fn dm_info(id: &str) -> MessageInfo {
    let ana = jid::parse(ANA).unwrap();
    MessageInfo {
        source: MessageSource {
            chat: ana.clone(),
            sender: ana,
            ..MessageSource::default()
        },
        id: id.into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(1_700_000_000),
        ..MessageInfo::default()
    }
}

#[test]
fn ingests_unrecognized_user_message_as_unsupported_with_raw_proto() {
    let (store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);

    let mut album = wa::message::AlbumMessage::default();
    album.expected_image_count = Some(4);
    let mut msg = wa::Message::default();
    msg.album_message = MessageField::some(album);
    let expected_raw = msg.encode_to_vec();

    let inbound = InboundMessage::builder()
        .message(Arc::new(msg))
        .info(Arc::new(dm_info("UNREC1")))
        .build();
    ingest::message_with_mode(&core, &inbound, ingest::IngestMode::Live);

    let saved = store.get_message(&chat, &MessageId::new("UNREC1")).unwrap().unwrap();
    assert_eq!(saved.kind, MessageKind::Unsupported);
    let raw = store.get_raw_message(&chat, &MessageId::new("UNREC1")).unwrap().unwrap();
    assert!(!raw.is_empty());
    assert_eq!(raw, expected_raw);

    let mut replacement = wa::Message::text("later");
    replacement.message_context_info = MessageField::none();
    let inbound_replace = InboundMessage::builder()
        .message(Arc::new(replacement))
        .info(Arc::new(dm_info("UNREC1")))
        .build();
    ingest::message_with_mode(&core, &inbound_replace, ingest::IngestMode::Live);

    let after = store.get_message(&chat, &MessageId::new("UNREC1")).unwrap().unwrap();
    assert_eq!(after.kind, MessageKind::Unsupported);
}

#[test]
fn handles_status_privacy_update_without_coercing_unknown_modes() {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let (_store, core, app) = sqlite_core();
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_000);

    let mut contacts_action = wa::sync_action_value::StatusPrivacyAction::default();
    contacts_action.mode = Some(EnumValue::from(Mode::CONTACTS));
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(contacts_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let mut deny_action = wa::sync_action_value::StatusPrivacyAction::default();
    deny_action.mode = Some(EnumValue::from(Mode::DENY_LIST));
    deny_action.user_jid = vec![ANA.into()];
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(deny_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let mut allow_action = wa::sync_action_value::StatusPrivacyAction::default();
    allow_action.mode = Some(EnumValue::from(Mode::ALLOW_LIST));
    allow_action.user_jid = vec![BOB.into()];
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(allow_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let mut custom_action = wa::sync_action_value::StatusPrivacyAction::default();
    custom_action.mode = Some(EnumValue::from(Mode::CUSTOM_LIST));
    let mut selected_list =
        wa::sync_action_value::status_privacy_action::CustomList::default();
    selected_list.is_selected = Some(true);
    selected_list.user_jid = vec![ANA.into()];
    let mut unselected_list =
        wa::sync_action_value::status_privacy_action::CustomList::default();
    unselected_list.is_selected = Some(false);
    unselected_list.user_jid = vec![BOB.into()];
    custom_action.custom_lists = vec![selected_list, unselected_list];
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(custom_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let mut unknown_action = wa::sync_action_value::StatusPrivacyAction::default();
    unknown_action.mode = Some(EnumValue::from(999));
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(unknown_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let missing_mode_action = wa::sync_action_value::StatusPrivacyAction::default();
    ingest::handle(
        &core,
        &Event::StatusPrivacyUpdate(
            StatusPrivacyUpdate::builder()
                .timestamp(ts)
                .action(Box::new(missing_mode_action))
                .from_full_sync(false)
                .build(),
        ),
    );

    let syncs: Vec<StatusAudienceSync> = drain_events(&app)
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::StatusAudienceLoaded(sync) => Some(sync),
            _ => None,
        })
        .collect();
    assert_eq!(
        syncs,
        vec![
            StatusAudienceSync::Known(StatusAudience {
                mode: StatusAudienceMode::Contacts,
                users: Vec::new(),
            }),
            StatusAudienceSync::Known(StatusAudience {
                mode: StatusAudienceMode::ContactsExcept,
                users: vec![UserId::new(ANA)],
            }),
            StatusAudienceSync::Known(StatusAudience {
                mode: StatusAudienceMode::OnlyWith,
                users: vec![UserId::new(BOB)],
            }),
            StatusAudienceSync::Known(StatusAudience {
                mode: StatusAudienceMode::OnlyWith,
                users: vec![UserId::new(ANA)],
            }),
            StatusAudienceSync::Unknown,
            StatusAudienceSync::Unknown,
        ]
    );
}

#[test]
fn handles_username_set_and_delete_events() {
    let (store, core, app) = sqlite_core();
    let ana_lid = jid::parse("777001@lid").unwrap();
    let ana = jid::parse(ANA).unwrap();
    core.learn(&ana_lid, &ana);
    store.upsert_chat(&core.blank_chat(&ChatId::new(ANA))).unwrap();

    ingest::handle(
        &core,
        &Event::UsernameSet(
            UsernameSet::builder()
                .lid(ana_lid.clone())
                .username("  ana_dev  ".into())
                .build(),
        ),
    );
    let stored = store.get_contact(&UserId::new(ANA)).unwrap().unwrap();
    assert_eq!(stored.username.as_deref(), Some("ana_dev"));
    let events = drain_events(&app);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(contact)
            if contact.id == UserId::new(ANA) && contact.username.as_deref() == Some("ana_dev")
    )));

    ingest::handle(
        &core,
        &Event::UsernameDelete(
            UsernameDelete::builder()
                .lid(ana_lid.clone())
                .display_name("Ana Silva".into())
                .build(),
        ),
    );
    let cleared = store.get_contact(&UserId::new(ANA)).unwrap().unwrap();
    assert_eq!(cleared.username, None);
    assert_eq!(cleared.push_name.as_deref(), Some("Ana Silva"));
    assert_eq!(store.get_chat(&ChatId::new(ANA)).unwrap().unwrap().title, "Ana Silva");
    let events = drain_events(&app);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(contact)
            if contact.id == UserId::new(ANA)
                && contact.username.is_none()
                && contact.push_name.as_deref() == Some("Ana Silva")
    )));

    let mut existing = cleared;
    existing.push_name = Some("Existing Push".into());
    existing.username = Some("ana_again".into());
    store.upsert_contact(&existing).unwrap();
    ingest::handle(
        &core,
        &Event::UsernameDelete(
            UsernameDelete::builder()
                .lid(ana_lid)
                .display_name("Should Not Override".into())
                .build(),
        ),
    );
    let after = store.get_contact(&UserId::new(ANA)).unwrap().unwrap();
    assert_eq!(after.username, None);
    assert_eq!(after.push_name.as_deref(), Some("Existing Push"));
}

#[test]
fn handles_reachout_timelock_and_enc_decrypt_failed_events() {
    let (_store, core, app) = sqlite_core();

    let mut active_state = ReachoutTimelock::default();
    active_state.is_active = Some(true);
    active_state.time_enforcement_ends = Some("1700003600".into());
    ingest::handle(
        &core,
        &Event::ReachoutTimelockUpdate(
            ReachoutTimelockUpdate::builder()
                .state(active_state)
                .build(),
        ),
    );

    let mut active_no_end = ReachoutTimelock::default();
    active_no_end.is_active = Some(true);
    ingest::handle(
        &core,
        &Event::ReachoutTimelockUpdate(
            ReachoutTimelockUpdate::builder()
                .state(active_no_end)
                .build(),
        ),
    );

    let mut inactive_state = ReachoutTimelock::default();
    inactive_state.is_active = Some(false);
    ingest::handle(
        &core,
        &Event::ReachoutTimelockUpdate(
            ReachoutTimelockUpdate::builder()
                .state(inactive_state)
                .build(),
        ),
    );

    let unknown_state = ReachoutTimelock::default();
    ingest::handle(
        &core,
        &Event::ReachoutTimelockUpdate(
            ReachoutTimelockUpdate::builder()
                .state(unknown_state)
                .build(),
        ),
    );

    let enc_failed = EncDecryptFailed::builder()
        .info(Arc::new(dm_info("ENC1")))
        .enc_index(0)
        .reason(EncDecryptFailureReason::MalformedNode)
        .build();
    assert!(ingest::handle(&core, &Event::EncDecryptFailed(enc_failed)).is_empty());

    let updates: Vec<(bool, Option<String>)> = drain_events(&app)
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::ReachoutTimelockUpdated { active, detail } => Some((active, detail)),
            _ => None,
        })
        .collect();
    assert_eq!(updates.len(), 3);
    assert!(updates[0].0);
    assert!(
        updates[0]
            .1
            .as_deref()
            .is_some_and(|detail| detail.contains("1700003600"))
    );
    assert!(updates[1].0);
    assert!(updates[1].1.is_some());
    assert_eq!(updates[2], (false, None));
}

#[test]
fn ingests_group_history_stubs_and_admin_revoke() {
    use wa::web_message_info::StubType;
    let (store, core, _app) = sqlite_core();
    let group = ChatId::new(GROUP);
    core.update_contact(ANA, Some("Ana"), None);
    core.update_contact(BOB, Some("Bob"), None);

    let mut conv = wa::Conversation::default();
    conv.id = GROUP.into();
    conv.messages = vec![
        stub_entry("G1", 100, StubType::GROUP_CREATE, &["Core Team"]),
        stub_entry("G2", 101, StubType::GROUP_CHANGE_SUBJECT, &["Renamed Team"]),
        stub_entry("G3", 102, StubType::GROUP_CHANGE_ICON, &[]),
        stub_entry("G4", 103, StubType::GROUP_CHANGE_ICON, &["remove"]),
        stub_entry("G5", 104, StubType::GROUP_CHANGE_DESCRIPTION, &[]),
        stub_entry("G6", 105, StubType::GROUP_CHANGE_INVITE_LINK, &[]),
        stub_entry("G7", 106, StubType::GROUP_CHANGE_ANNOUNCE, &["on"]),
        stub_entry("G8", 107, StubType::GROUP_CHANGE_ANNOUNCE, &["off"]),
        stub_entry("G9", 108, StubType::GROUP_CHANGE_RESTRICT, &["on"]),
        stub_entry("G10", 109, StubType::GROUP_CHANGE_RESTRICT, &["off"]),
        stub_entry(
            "G11",
            110,
            StubType::GROUP_MEMBERSHIP_JOIN_APPROVAL_MODE,
            &["on"],
        ),
        stub_entry(
            "G12",
            111,
            StubType::GROUP_MEMBERSHIP_JOIN_APPROVAL_MODE,
            &["off"],
        ),
        stub_entry("G13", 112, StubType::GROUP_PARTICIPANT_ADD, &[ANA, BOB]),
        stub_entry(
            "G14",
            113,
            StubType::GROUP_PARTICIPANT_REMOVE,
            &["15559999999@s.whatsapp.net"],
        ),
        stub_entry("G15", 114, StubType::GROUP_PARTICIPANT_LEAVE, &[BOB]),
        stub_entry("G16", 115, StubType::GROUP_PARTICIPANT_PROMOTE, &[ANA]),
        stub_entry("G17", 116, StubType::GROUP_PARTICIPANT_DEMOTE, &[ANA]),
        stub_entry("G18", 117, StubType::GROUP_PARTICIPANT_INVITE, &[BOB]),
        stub_entry(
            "G19",
            118,
            StubType::GROUP_PARTICIPANT_CHANGE_NUMBER,
            &[ANA],
        ),
        stub_entry("G20", 119, StubType::INDIVIDUAL_CHANGE_NUMBER, &[]),
        stub_entry("G21", 120, StubType::CHANGE_EPHEMERAL_SETTING, &["0"]),
        stub_entry("G22", 121, StubType::CHANGE_EPHEMERAL_SETTING, &["604800"]),
        stub_entry("G23", 122, StubType::GROUP_DELETE, &[]),
        stub_entry("G24", 123, StubType::COMMUNITY_CREATE, &[]),
        stub_entry("G25", 124, StubType::COMMUNITY_LINK_SUB_GROUP, &[]),
        stub_entry("G26", 125, StubType::COMMUNITY_UNLINK_SUB_GROUP, &[]),
        stub_entry("G27", 126, StubType::GROUP_CREATE, &[]),
        stub_entry("G28", 127, StubType::GROUP_CHANGE_ANNOUNCE, &[]),
        stub_entry("G29", 128, StubType::ADMIN_REVOKE, &[]),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    let system_text = |id: &str| {
        let msg = store
            .get_message(&group, &MessageId::new(id))
            .unwrap()
            .unwrap();
        match msg.kind {
            MessageKind::System(text) => text,
            other => panic!("expected system message for {id}, got {other:?}"),
        }
    };
    assert_eq!(system_text("G1"), "Group \"Core Team\" created");
    assert_eq!(system_text("G2"), "Group name changed to \"Renamed Team\"");
    assert_eq!(system_text("G3"), "Group icon changed");
    assert_eq!(system_text("G4"), "Group icon removed");
    assert_eq!(system_text("G5"), "Group description changed");
    assert_eq!(system_text("G6"), "Group invite link reset");
    assert_eq!(system_text("G7"), "Only admins can send messages");
    assert_eq!(system_text("G8"), "All members can send messages");
    assert_eq!(system_text("G9"), "Only admins can edit group info");
    assert_eq!(system_text("G10"), "All members can edit group info");
    assert_eq!(
        system_text("G11"),
        "Admin approval for new members turned on"
    );
    assert_eq!(
        system_text("G12"),
        "Admin approval for new members turned off"
    );
    assert_eq!(system_text("G13"), "Ana, Bob added to the group");
    assert_eq!(system_text("G14"), "You removed from the group");
    assert_eq!(system_text("G15"), "Bob left the group");
    assert_eq!(system_text("G16"), "Ana is now an admin");
    assert_eq!(system_text("G17"), "Ana is no longer an admin");
    assert_eq!(system_text("G18"), "Bob joined the group");
    assert_eq!(system_text("G19"), "Phone number changed");
    assert_eq!(system_text("G20"), "Phone number changed");
    assert_eq!(system_text("G21"), "Disappearing messages turned off");
    assert_eq!(system_text("G22"), "Disappearing messages updated");
    assert_eq!(system_text("G23"), "Group deleted");
    assert_eq!(system_text("G24"), "Community created");
    assert_eq!(system_text("G25"), "Group added to community");
    assert_eq!(system_text("G26"), "Group removed from community");
    assert_eq!(system_text("G27"), "Group created");
    assert_eq!(system_text("G28"), "Group send settings changed");

    let revoked = store
        .get_message(&group, &MessageId::new("G29"))
        .unwrap()
        .unwrap();
    assert!(revoked.deleted);
    assert_eq!(revoked.kind, MessageKind::System(String::new()));
}
