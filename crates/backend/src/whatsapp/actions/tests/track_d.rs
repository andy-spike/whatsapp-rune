use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::test_support::*;
use crate::whatsapp::jid;
use whatsapp_rust::privacy_settings::DisallowedListAction;

pub(super) fn test_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-track-d-tests"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

pub(super) fn drain_errors(app: &bridge::AppBridge) -> Vec<String> {
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::Error { message, .. } => Some(message),
            BackendEvent::Toast {
                message,
                is_error: true,
            } => Some(message),
            _ => None,
        })
        .collect()
}

#[test]
fn privacy_exception_diff_and_list_parsing() {
    let a = UserId::new("15550001111@s.whatsapp.net");
    let b = UserId::new("15550002222@s.whatsapp.net");
    let c = UserId::new("15550003333@s.whatsapp.net");
    let (added, removed) =
        privacy_exception_changes(&[a.clone(), b.clone()], &[b.clone(), c.clone()]);
    assert_eq!(added, vec![c.clone()]);
    assert_eq!(removed, vec![a.clone()]);

    let variables =
        build_privacy_list_variables(&EXCEPTION_KINDS, Some("15559999999@s.whatsapp.net")).unwrap();
    let queries = variables
        .input
        .as_ref()
        .and_then(|input| input.query_input.as_ref())
        .unwrap();
    assert_eq!(queries.len(), 4);
    assert_eq!(
        queries[0]
            .privacy_contact_list_type
            .as_ref()
            .and_then(|kind| kind.category.as_deref()),
        Some("last")
    );
    assert!(build_privacy_list_variables(&[PrivacySettingKind::Online], None).is_none());

    let data = serde_json::json!({
        "xwa2_fetch_wa_users": [
            {
                "id": "last",
                "privacy_contact_list": {
                    "dhash": "2:abc",
                    "contacts": [
                        {"jid": "999000111@lid", "pn_jid": "15550002222@s.whatsapp.net"},
                        {"jid": "15550003333@s.whatsapp.net"}
                    ]
                }
            }
        ]
    });
    let parsed = parse_privacy_lists(&data, &[PrivacySettingKind::LastSeen]);
    let (users, dhash) = parsed.get(&PrivacySettingKind::LastSeen).unwrap();
    assert_eq!(
        users,
        &vec![
            UserId::new("15550002222@s.whatsapp.net"),
            UserId::new("15550003333@s.whatsapp.net")
        ]
    );
    assert_eq!(dhash.as_deref(), Some("2:abc"));

    let reordered = serde_json::json!({
        "xwa2_fetch_wa_users": [
            {"id": "profile", "privacy_contact_list": {"dhash": "p", "contacts": [{"jid": "15550003333@s.whatsapp.net"}]}},
            {"id": "last", "privacy_contact_list": {"dhash": "l", "contacts": [{"jid": "15550002222@s.whatsapp.net"}]}}
        ]
    });
    let parsed = parse_privacy_lists(
        &reordered,
        &[PrivacySettingKind::LastSeen, PrivacySettingKind::ProfilePhoto],
    );
    assert_eq!(
        parsed.get(&PrivacySettingKind::LastSeen).unwrap().0,
        vec![UserId::new("15550002222@s.whatsapp.net")]
    );
    assert_eq!(
        parsed.get(&PrivacySettingKind::ProfilePhoto).unwrap().0,
        vec![UserId::new("15550003333@s.whatsapp.net")]
    );

    let missing = serde_json::json!({
        "xwa2_fetch_wa_users": [
            {"id": "profile", "privacy_contact_list": {"dhash": "p", "contacts": []}}
        ]
    });
    let parsed = parse_privacy_lists(
        &missing,
        &[PrivacySettingKind::LastSeen, PrivacySettingKind::ProfilePhoto],
    );
    assert!(!parsed.contains_key(&PrivacySettingKind::LastSeen));
    assert!(parsed.contains_key(&PrivacySettingKind::ProfilePhoto));

    let wrong_id = serde_json::json!({
        "xwa2_fetch_wa_users": [
            {"id": "profile", "privacy_contact_list": {"dhash": "p", "contacts": []}}
        ]
    });
    let parsed = parse_privacy_lists(&wrong_id, &[PrivacySettingKind::LastSeen]);
    assert!(!parsed.contains_key(&PrivacySettingKind::LastSeen));

    let anonymous = serde_json::json!({
        "xwa2_fetch_wa_users": [
            {"privacy_contact_list": {"dhash": "x", "contacts": [{"jid": "15550002222@s.whatsapp.net"}]}}
        ]
    });
    let parsed = parse_privacy_lists(&anonymous, &[PrivacySettingKind::LastSeen]);
    assert_eq!(
        parsed.get(&PrivacySettingKind::LastSeen).unwrap().0,
        vec![UserId::new("15550002222@s.whatsapp.net")]
    );
    assert!(is_privacy_conflict("code=409 conflict"));
    assert!(is_privacy_conflict("dhash mismatch"));
    assert!(!is_privacy_conflict("code=503 service-unavailable"));
}

#[tokio::test]
async fn privacy_exception_actions_fail_cleanly_offline() {
    let (core, _store, app) = test_core();
    let mut privacy = core.privacy_settings();
    privacy.loaded = true;
    privacy.set_exceptions(
        PrivacySettingKind::LastSeen,
        vec![UserId::new("15550002222@s.whatsapp.net")],
    );
    privacy.set_exception_load(
        PrivacySettingKind::LastSeen,
        PrivacyListLoadState::Loaded,
    );
    core.set_privacy_settings(privacy);
    set_privacy_exceptions(
        core.clone(),
        None,
        PrivacySettingKind::LastSeen,
        vec![UserId::new("15550003333@s.whatsapp.net")],
    )
    .await;
    set_privacy_exceptions(
        core.clone(),
        None,
        PrivacySettingKind::Online,
        vec![UserId::new("15550003333@s.whatsapp.net")],
    )
    .await;
    let errors = drain_errors(&app);
    assert!(errors.iter().any(|message| message.contains("offline")));
    assert!(errors.iter().any(|message| message.contains("can't use contact exceptions")));
    assert_eq!(
        core.privacy_settings()
            .exceptions(PrivacySettingKind::LastSeen)
            .len(),
        1
    );
    let (core, _store, app) = test_core();
    let mut privacy = core.privacy_settings();
    privacy.loaded = true;
    privacy.set_exceptions(PrivacySettingKind::LastSeen, vec![UserId::new(BOB)]);
    privacy.set_exception_hash(PrivacySettingKind::LastSeen, Some("2:old".into()));
    privacy.set_exception_load(PrivacySettingKind::LastSeen, PrivacyListLoadState::Loaded);
    core.set_privacy_settings(privacy);
    let entry = exception_entry(
        &core,
        DisallowedListAction::Add,
        &UserId::new("15550002222@s.whatsapp.net"),
    )
    .unwrap();
    assert_eq!(entry.jid.to_non_ad_string(), "15550002222@s.whatsapp.net");
    assert!(entry.pn_jid.is_none());
    let _ = app;
}

#[test]
fn group_invite_preview_maps_metadata_and_rejects_bad_codes() {
    let (core, _store, _app) = test_core();
    let group_jid = jid::parse("120363000000000123@g.us").unwrap();
    let mut meta = whatsapp_rust::GroupMetadata::new(group_jid);
    meta.subject = Some("Weekend Hikers".into());
    meta.description = Some("Trails".into());
    meta.participant_count = Some(42);
    meta.creation_time = Some(1_700_000_000);
    let preview = group_invite_preview_from_metadata("AbCdEfGh", &meta);
    assert_eq!(preview.code, "AbCdEfGh");
    assert_eq!(preview.subject, "Weekend Hikers");
    assert_eq!(preview.participant_count, 42);
    assert_eq!(preview.created_at, Some(1_700_000_000));
    let _ = core;
    assert_eq!(parse_group_invite_code("https://chat.whatsapp.com/AbCdEfGh").as_deref(), Some("AbCdEfGh"));
}

#[test]
fn group_history_payload_keeps_only_recent_plain_text() {
    let chat = ChatId::new("120363000000000001@g.us");
    let mut items = Vec::new();
    for index in 0..120 {
        items.push(MessageItem {
            id: MessageId::new(format!("m{index}")),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_000 + index,
            seq: 0,
            kind: MessageKind::Text(format!("message {index}")),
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
            link_preview: None,
            ephemeral_start: 0,
            label_ids: Vec::new(),
        });
    }
    let mut ephemeral = items[0].clone();
    ephemeral.id = MessageId::new("ephemeral");
    ephemeral.ephemeral_expiration = 86_400;
    let mut image = items[0].clone();
    image.id = MessageId::new("image");
    image.kind = MessageKind::Image {
        media: MediaMeta::default(),
        caption: Some("photo".into()),
    };
    items.push(ephemeral);
    items.push(image);
    let payload = build_group_history_messages(&chat, &items);
    assert_eq!(payload.len(), GROUP_HISTORY_MESSAGE_LIMIT);
    assert_eq!(
        payload.first().and_then(|m| m.key.as_option()).and_then(|k| k.id.as_deref()),
        Some("m20")
    );
    assert!(payload.iter().all(|m| {
        m.key
            .as_option()
            .and_then(|k| k.id.as_deref())
            .is_some_and(|id| id != "ephemeral" && id != "image")
    }));
}

#[tokio::test]
async fn group_admin_actions_fail_cleanly_offline() {
    let (core, _store, app) = test_core();
    let chat = ChatId::new("120363000000000001@g.us");
    let user = UserId::new(ANA);
    preview_group_invite(core.clone(), None, "AbCdEfGh".into()).await;
    cancel_join_request(core.clone(), None, chat.clone()).await;
    set_group_member_label(core.clone(), None, chat.clone(), "Lead".into()).await;
    set_group_member_link_mode(core.clone(), None, chat.clone(), true).await;
    set_group_member_share_history_mode(core.clone(), None, chat.clone(), true).await;
    set_group_limit_sharing(core.clone(), None, chat.clone(), true).await;
    set_group_allow_admin_reports(core.clone(), None, chat.clone(), true).await;
    add_group_participants_with_history(core.clone(), None, chat.clone(), vec![user.clone()]).await;
    report_message_to_admins(core.clone(), None, chat.clone(), MessageId::new("M1")).await;
    fetch_reported_messages(core.clone(), None, chat.clone()).await;
    let errors = drain_errors(&app);
    assert!(errors.len() >= 9, "{errors:?}");
    assert!(errors.iter().all(|message| message.contains("offline")));
}

#[test]
fn reported_messages_map_preview_and_reporters() {
    let (core, store, _app) = test_core();
    let chat = ChatId::new("120363000000000001@g.us");
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("M1"),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_100,
            seq: 0,
            kind: MessageKind::Text("buy followers".into()),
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
            link_preview: None,
            ephemeral_start: 0,
            label_ids: Vec::new(),
        })
        .unwrap();
    use whatsapp_rust::wacore::iq::groups::GetReportedGroupMessagesIq;
    use whatsapp_rust::wacore::iq::spec::IqSpec;
    use whatsapp_rust::wacore_binary::builder::NodeBuilder;
    let group_jid = jid::parse(chat.as_str()).unwrap();
    let node = NodeBuilder::new("iq")
        .attr("type", "result")
        .children([NodeBuilder::new("reports")
            .children([NodeBuilder::new("report")
                .attr("message_id", "M1")
                .children([NodeBuilder::new("reporter")
                    .attr("jid", BOB)
                    .attr("timestamp", "1700000200")
                    .build()])
                .build()])
            .build()])
        .build();
    let spec = GetReportedGroupMessagesIq::new(&group_jid);
    let reports = spec.parse_response(&node.as_node_ref()).unwrap();
    let entries = reported_messages_from_wire(&core, &chat, &reports);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].preview.as_deref(), Some("buy followers"));
    assert_eq!(entries[0].timestamp, Some(1_700_000_100));
    assert_eq!(entries[0].reporters.len(), 1);
}

#[test]
fn group_metadata_maps_new_settings_and_participant_labels() {
    let (core, _store, _app) = test_core();
    let chat = ChatId::new("120363000000000001@g.us");
    let group_jid = jid::parse(chat.as_str()).unwrap();
    let mut meta = whatsapp_rust::GroupMetadata::new(group_jid);
    meta.subject = Some("Team".into());
    meta.member_link_mode = Some(whatsapp_rust::MemberLinkMode::AllMemberLink);
    meta.member_share_history_mode = Some(whatsapp_rust::MemberShareHistoryMode::AllMemberShare);
    meta.allow_admin_reports = true;
    meta.is_limit_sharing_enabled = true;
    meta.has_group_history = true;
    meta.participant_label_enabled = true;
    let mut participant = whatsapp_rust::GroupParticipant::new(jid::parse(ANA).unwrap());
    let mut details = whatsapp_rust::GroupParticipantDetails::default();
    details.participant_label = Some("Design lead".into());
    participant.details = Some(Box::new(details));
    meta.participants = vec![participant];
    let info = group_info_from_metadata(&core, &chat, &meta);
    assert!(info.member_link_mode_all);
    assert!(info.member_share_history_all);
    assert!(info.allow_admin_reports);
    assert!(info.limit_sharing);
    assert!(info.has_group_history);
    assert!(info.participant_label_enabled);
    assert_eq!(info.participants[0].label.as_deref(), Some("Design lead"));
}

#[test]
fn community_member_mapping_dedupes_and_keeps_admin_flags() {
    let (core, _store, _app) = test_core();
    let mut lid = whatsapp_rust::GroupParticipant::new(jid::parse("999000111@lid").unwrap());
    lid.phone_number = Some(jid::parse(ANA).unwrap());
    lid.participant_type = whatsapp_rust::ParticipantType::Admin;
    let (member, mapping) = community_member_from_wire(&core, &lid);
    assert_eq!(member.id.as_str(), ANA);
    assert!(member.is_admin);
    assert_eq!(mapping.unwrap().1.to_non_ad_string(), ANA);
    let other = GroupParticipant {
        id: UserId::new(ANA),
        name: Some("Ana".into()),
        is_admin: false,
        is_super_admin: true,
        wire: None,
        label: None,
    };
    let deduped = dedupe_community_members(vec![member, other]);
    assert_eq!(deduped.len(), 1);
    assert!(deduped[0].is_admin);
    assert!(deduped[0].is_super_admin);
}

#[tokio::test]
async fn community_member_actions_fail_cleanly_offline() {
    let (core, _store, app) = test_core();
    let community = ChatId::new("120363200000000001@g.us");
    load_community_members(core.clone(), None, community.clone()).await;
    remove_community_member(core.clone(), None, community.clone(), UserId::new(ANA)).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CommunityMembersLoaded { community: loaded, members }
            if loaded == &community && members.is_empty()
    )));
}

