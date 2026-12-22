use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::privacy_settings::DisallowedListAction;

fn test_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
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

fn drain_errors(app: &bridge::AppBridge) -> Vec<String> {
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

#[test]
fn channel_metadata_preview_followers_admin_info_and_media_kind() {
    let (core, _store, _app) = test_core();
    let metadata = whatsapp_rust::NewsletterMetadata::builder()
        .jid("120363000000000123@newsletter".parse().unwrap())
        .name("Design Weekly".to_owned())
        .maybe_description(Some("Product updates".to_owned()))
        .subscriber_count(128_400)
        .verification(whatsapp_rust::NewsletterVerification::Verified)
        .state(whatsapp_rust::NewsletterState::Active)
        .maybe_role(Some(whatsapp_rust::NewsletterRole::Owner))
        .maybe_invite_code(Some("AbCd1234".to_owned()))
        .build();
    let preview = channel_invite_preview_from_metadata("AbCd1234", &metadata);
    assert_eq!(preview.name, "Design Weekly");
    assert!(preview.verified);
    assert_eq!(preview.subscriber_count, 128_400);

    let follower = whatsapp_rust::NewsletterFollower::builder()
        .jid("999000111@lid".parse().unwrap())
        .maybe_phone_jid(Some("15550002222@s.whatsapp.net".parse().unwrap()))
        .maybe_display_name(Some("Bob Martínez".to_owned()))
        .maybe_username(Some("bobm".to_owned()))
        .maybe_role(Some(whatsapp_rust::NewsletterRole::Admin))
        .maybe_follow_time(Some(1_700_000_000))
        .build();
    let mapped = channel_follower_from_wire(&core, &follower);
    assert_eq!(mapped.user_id.as_str(), "15550002222@s.whatsapp.net");
    assert_eq!(mapped.name, "Bob Martínez");
    assert_eq!(mapped.role, ChannelRole::Admin);
    assert_eq!(mapped.follow_time, Some(1_700_000_000));

    let admin_info = whatsapp_rust::NewsletterAdminInfo::builder()
        .maybe_admin_count(Some(2))
        .maybe_admin_profile(Some(
            whatsapp_rust::NewsletterAdminProfile::builder()
                .name("Alex Rivera".to_owned())
                .build(),
        ))
        .maybe_admin_profiles_enabled(Some(true))
        .build();
    let mapped_info = channel_admin_info_from_wire(&admin_info, Some(&metadata));
    assert_eq!(mapped_info.admin_count, Some(2));
    assert_eq!(mapped_info.admin_profile_name.as_deref(), Some("Alex Rivera"));
    assert_eq!(mapped_info.admin_profiles_enabled, Some(true));

    assert_eq!(
        channel_media_kind(std::path::Path::new("photo.jpg")),
        Some(ChannelMediaKind::Image)
    );
    assert_eq!(
        channel_media_kind(std::path::Path::new("clip.mp4")),
        Some(ChannelMediaKind::Video)
    );
    assert_eq!(channel_media_kind(std::path::Path::new("notes.txt")), None);
}

#[tokio::test]
async fn channel_admin_actions_fail_cleanly_offline() {
    let (core, _store, app) = test_core();
    let channel = ChatId::new("120363000000000123@newsletter");
    let user = UserId::new(ANA);
    preview_channel_invite(core.clone(), None, "AbCd1234".into()).await;
    set_channel_avatar(core.clone(), None, channel.clone(), None).await;
    load_channel_followers(core.clone(), None, channel.clone()).await;
    load_channel_admin_info(core.clone(), None, channel.clone()).await;
    set_channel_follower_muted(core.clone(), None, channel.clone(), true).await;
    demote_channel_admin(core.clone(), None, channel.clone(), user.clone()).await;
    transfer_channel_ownership(core.clone(), None, channel.clone(), user).await;
    edit_channel_post(core.clone(), None, channel.clone(), 100, "New text".into()).await;
    send_channel_media(
        core.clone(),
        None,
        channel.clone(),
        std::path::PathBuf::from("photo.jpg"),
        None,
    )
    .await;
    let errors = drain_errors(&app);
    assert!(errors.len() >= 8, "{errors:?}");
    assert!(errors.iter().all(|message| message.contains("offline")));
}

#[test]
fn status_audience_filters_contacts_except_and_only_with() {
    let contacts = vec![
        "15550001111@s.whatsapp.net".to_owned(),
        "15550002222@s.whatsapp.net".to_owned(),
        "15550003333@s.whatsapp.net".to_owned(),
    ];
    let own = Some("15559999999@s.whatsapp.net");
    let canonical = |raw: &str| raw.to_owned();
    let except = StatusAudience {
        mode: StatusAudienceMode::ContactsExcept,
        users: vec![UserId::new("15550002222@s.whatsapp.net")],
    };
    let (privacy, recipients) =
        status_audience_recipients(own, &contacts, &except, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::DenyList);
    assert!(recipients.contains(&"15550001111@s.whatsapp.net".to_owned()));
    assert!(recipients.contains(&"15550003333@s.whatsapp.net".to_owned()));
    assert!(!recipients.contains(&"15550002222@s.whatsapp.net".to_owned()));

    let only = StatusAudience {
        mode: StatusAudienceMode::OnlyWith,
        users: vec![UserId::new("15550002222@s.whatsapp.net")],
    };
    let (privacy, recipients) = status_audience_recipients(own, &contacts, &only, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::AllowList);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550002222@s.whatsapp.net".to_owned(),
        ]
    );

    let contacts_only = StatusAudience::default();
    let (privacy, recipients) =
        status_audience_recipients(own, &contacts, &contacts_only, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::Contacts);
    assert_eq!(recipients.len(), 4);
}

#[tokio::test]
async fn posting_status_offline_reports_clear_error() {
    let (core, _store, app) = test_core();
    post_text_status(
        core.clone(),
        None,
        "Hello".into(),
        0xFF1E6E4F,
        0,
        StatusAudience::default(),
    )
    .await;
    post_media_status(
        core.clone(),
        None,
        std::path::PathBuf::from("missing.jpg"),
        None,
        StatusAudience::default(),
    )
    .await;
    let errors = drain_errors(&app);
    assert!(!errors.is_empty());
    assert!(errors.iter().any(|message| message.contains("offline") || message.contains("photo")));
}

#[test]
fn account_notice_mapping_and_plain_language() {
    let mut notices = AccountNotices::default();
    apply_reachout_fields(
        &mut notices,
        Some("NEW_CHAT_MESSAGES".to_owned()),
        Some(true),
        Some("1700007200"),
    );
    assert!(notices.reachout_active);
    assert_eq!(notices.reachout_ends_at, Some(1_700_007_200));
    apply_capping_fields(
        &mut notices,
        Some("CAPPED".to_owned()),
        Some(50),
        Some(50),
        Some(1_700_100_000),
        None,
        None,
    );
    assert_eq!(notices.remaining_quota, Some(0));
    assert!(notices.capping_restricts_new_chats());
    let lines = notices.plain_lines(1_700_000_000);
    assert!(lines.iter().any(|line| line.contains("temporarily limited")));
    assert!(lines.iter().any(|line| line.contains("reached the limit")));
    assert!(lines.iter().all(|line| !line.contains("INDIVIDUAL")));

    let mut warning = AccountNotices::default();
    apply_capping_fields(
        &mut warning,
        Some("FIRST_WARNING".to_owned()),
        Some(50),
        Some(46),
        None,
        None,
        None,
    );
    let lines = warning.plain_lines(0);
    assert!(lines[0].contains("4 more new chats"));
    assert!(parse_reachout_end(Some("not-a-number")).is_none());
    assert_eq!(parse_reachout_end(Some("1700000000")), Some(1_700_000_000));
}

#[tokio::test]
async fn offline_account_notices_emit_loaded_state_with_errors() {
    let (core, _store, app) = test_core();
    load_account_notices(core.clone(), None).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::AccountNoticesLoaded(notices)
            if notices.loaded && notices.reachout_error.is_some() && notices.capping_error.is_some()
    )));
}

#[test]
fn username_validation_and_friendly_errors() {
    assert_eq!(normalize_username_query("  @Ada.Lovelace "), "ada.lovelace");
    assert_eq!(validate_username_query("@adalovelace").unwrap(), "adalovelace");
    assert!(validate_username_query("ab").is_err());
    assert!(validate_username_query("has space").is_err());
    assert!(validate_username_query("   ").is_err());
    assert_eq!(
        friendly_username_error("username length 2 is outside"),
        "Usernames must be between 3 and 35 characters"
    );
    assert_eq!(
        friendly_username_error("Not connected to WhatsApp"),
        "You're offline. Check your connection and try again."
    );
}

#[tokio::test]
async fn username_lookup_offline_and_invalid_emit_outcome() {
    let (core, _store, app) = test_core();
    find_by_username(core.clone(), None, "@adalovelace".into(), None).await;
    find_by_username(core.clone(), None, "ab".into(), None).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::UsernameLookupFinished {
            username,
            outcome: UsernameLookupOutcome::Failed(message)
        } if username == "adalovelace" && message.contains("offline")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::UsernameLookupFinished {
            outcome: UsernameLookupOutcome::Failed(message),
            ..
        } if message.contains("3 and 35")
    )));
}

#[test]
fn passkey_link_request_explains_qr_or_phone_fallback() {
    let (core, _store, app) = test_core();
    let request = whatsapp_rust::types::events::PairPasskeyRequest::builder()
        .request_options_json("{\"challenge\":\"AQID\"}".into())
        .build();
    ingest::handle(&core, &whatsapp_rust::types::events::Event::PairPasskeyRequest(request));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Auth(AuthPrompt::Error(message))
            if message.contains("QR code") && message.contains("phone number")
    )));
}
