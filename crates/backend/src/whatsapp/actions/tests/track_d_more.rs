use super::track_d::{drain_errors, test_core};
use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use crate::domain::{
    AccountNotices, AuthPrompt, ChannelRole, PrivacyListLoadState,
    PrivacySettingKind, PrivacySettings, StatusAudience, StatusAudienceChoice, StatusAudienceMode,
    UsernameLookupOutcome,
};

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
        StatusAudienceChoice::PhoneSetting,
    )
    .await;
    post_media_status(
        core.clone(),
        None,
        std::path::PathBuf::from("missing.jpg"),
        None,
        StatusAudienceChoice::PhoneSetting,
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
fn phone_audience_deny_and_allow_lists_filter_recipients() {
    use whatsapp_rust::waproto::whatsapp as wa;
    use whatsapp_rust::waproto::protobuf::EnumValue;
    let canonical = |raw: &str| raw.to_owned();
    let contacts = vec![
        "15550001111@s.whatsapp.net".to_owned(),
        "15550002222@s.whatsapp.net".to_owned(),
        "15550003333@s.whatsapp.net".to_owned(),
    ];
    let own = Some("15559999999@s.whatsapp.net");
    let mut deny = wa::sync_action_value::StatusPrivacyAction::default();
    deny.mode = Some(EnumValue::from(
        wa::sync_action_value::status_privacy_action::StatusDistributionMode::DENY_LIST,
    ));
    deny.user_jid = vec!["15550002222@s.whatsapp.net".to_owned()];
    let effective = resolve_status_audience(
        &StatusAudienceChoice::PhoneSetting,
        Some(&deny),
        &canonical,
    )
    .unwrap();
    assert_eq!(effective.mode, StatusAudienceMode::ContactsExcept);
    let (privacy, recipients) =
        status_audience_recipients(own, &contacts, &effective, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::DenyList);
    assert!(!recipients.contains(&"15550002222@s.whatsapp.net".to_owned()));
    assert!(recipients.contains(&"15550001111@s.whatsapp.net".to_owned()));
    assert!(recipients.contains(&"15550003333@s.whatsapp.net".to_owned()));

    let mut allow = wa::sync_action_value::StatusPrivacyAction::default();
    allow.mode = Some(EnumValue::from(
        wa::sync_action_value::status_privacy_action::StatusDistributionMode::ALLOW_LIST,
    ));
    allow.user_jid = vec!["15550002222@s.whatsapp.net".to_owned()];
    let effective = resolve_status_audience(
        &StatusAudienceChoice::PhoneSetting,
        Some(&allow),
        &canonical,
    )
    .unwrap();
    let (privacy, recipients) =
        status_audience_recipients(own, &contacts, &effective, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::AllowList);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550002222@s.whatsapp.net".to_owned(),
        ]
    );

    let mut close = wa::sync_action_value::StatusPrivacyAction::default();
    close.mode = Some(EnumValue::from(
        wa::sync_action_value::status_privacy_action::StatusDistributionMode::CLOSE_FRIENDS,
    ));
    close.user_jid = vec!["15550001111@s.whatsapp.net".to_owned()];
    let mut selected = wa::sync_action_value::status_privacy_action::CustomList::default();
    selected.is_selected = Some(true);
    selected.user_jid = vec!["15550003333@s.whatsapp.net".to_owned()];
    let mut unselected = wa::sync_action_value::status_privacy_action::CustomList::default();
    unselected.is_selected = Some(false);
    unselected.user_jid = vec!["15550002222@s.whatsapp.net".to_owned()];
    close.custom_lists = vec![selected, unselected];
    let effective = resolve_status_audience(
        &StatusAudienceChoice::PhoneSetting,
        Some(&close),
        &canonical,
    )
    .unwrap();
    assert_eq!(effective.mode, StatusAudienceMode::OnlyWith);
    assert!(effective.users.contains(&UserId::new("15550001111@s.whatsapp.net")));
    assert!(effective.users.contains(&UserId::new("15550003333@s.whatsapp.net")));
    assert!(!effective.users.contains(&UserId::new("15550002222@s.whatsapp.net")));

    assert!(resolve_status_audience(&StatusAudienceChoice::PhoneSetting, None, &canonical).is_err());
    assert!(
        resolve_status_audience(
            &StatusAudienceChoice::Custom(StatusAudience {
                mode: StatusAudienceMode::OnlyWith,
                users: Vec::new(),
            }),
            None,
            &canonical,
        )
        .is_err()
    );
}

#[test]
fn status_audience_matches_lid_and_pn_in_both_directions() {
    let (core, _store, _app) = test_core();
    let lid = jid::parse("999000111@lid").unwrap();
    let pn = jid::parse("15550002222@s.whatsapp.net").unwrap();
    core.learn(&pn, &lid);
    let canonical = |raw: &str| core.canonical_str(raw);
    let contacts = vec![lid.to_non_ad_string(), ANA.to_owned()];
    let own = Some("15559999999@s.whatsapp.net");
    let mut deny = wa::sync_action_value::StatusPrivacyAction::default();
    deny.mode = Some(whatsapp_rust::waproto::protobuf::EnumValue::from(
        whatsapp_rust::waproto::whatsapp::sync_action_value::status_privacy_action::StatusDistributionMode::DENY_LIST,
    ));
    deny.user_jid = vec![pn.to_non_ad_string()];
    let effective =
        resolve_status_audience(&StatusAudienceChoice::PhoneSetting, Some(&deny), &canonical)
            .unwrap();
    let (_, recipients) = status_audience_recipients(own, &contacts, &effective, &canonical);
    assert!(!recipients.contains(&pn.to_non_ad_string()));
    assert!(recipients.contains(&ANA.to_owned()));

    let mut deny_lid = deny.clone();
    deny_lid.user_jid = vec![lid.to_non_ad_string()];
    let effective_lid =
        resolve_status_audience(&StatusAudienceChoice::PhoneSetting, Some(&deny_lid), &canonical)
            .unwrap();
    let pn_contacts = vec![pn.to_non_ad_string(), ANA.to_owned()];
    let (_, recipients_lid) =
        status_audience_recipients(own, &pn_contacts, &effective_lid, &canonical);
    assert!(!recipients_lid.contains(&pn.to_non_ad_string()));
    assert!(recipients_lid.contains(&ANA.to_owned()));
}

#[test]
fn revoke_uses_stored_audience_even_when_phone_setting_changes() {
    use whatsapp_rust::waproto::protobuf::EnumValue;
    let canonical = |raw: &str| raw.to_owned();
    let stored = StatusAudience {
        mode: StatusAudienceMode::ContactsExcept,
        users: vec![UserId::new("15550002222@s.whatsapp.net")],
    };
    let mut changed_phone = whatsapp_rust::waproto::whatsapp::sync_action_value::StatusPrivacyAction::default();
    changed_phone.mode = Some(EnumValue::from(
        whatsapp_rust::waproto::whatsapp::sync_action_value::status_privacy_action::StatusDistributionMode::CONTACTS,
    ));
    let resolved =
        resolve_revoke_audience(Some(&stored), Some(&changed_phone), &canonical).unwrap();
    assert_eq!(resolved, stored);
    let resolved_without_phone = resolve_revoke_audience(Some(&stored), None, &canonical).unwrap();
    assert_eq!(resolved_without_phone, stored);
    assert!(resolve_revoke_audience(None, None, &canonical).is_err());
}

#[test]
fn privacy_list_load_failures_are_tracked_and_block_saving() {
    let (core, _store, _app) = test_core();
    let mut settings = PrivacySettings::default();
    settings.set_exceptions(PrivacySettingKind::LastSeen, vec![UserId::new(ANA)]);
    apply_fetched_privacy_lists(
        &core,
        &mut settings,
        Err("offline".to_owned()),
        &[PrivacySettingKind::LastSeen, PrivacySettingKind::ProfilePhoto],
    );
    assert_eq!(
        settings.exception_load(PrivacySettingKind::LastSeen),
        PrivacyListLoadState::Failed
    );
    assert_eq!(
        settings.exception_load(PrivacySettingKind::ProfilePhoto),
        PrivacyListLoadState::Failed
    );
    let mut partial = std::collections::HashMap::new();
    partial.insert(
        PrivacySettingKind::ProfilePhoto,
        (vec![UserId::new(BOB)], Some("2:new".to_owned())),
    );
    apply_fetched_privacy_lists(
        &core,
        &mut settings,
        Ok(partial),
        &[PrivacySettingKind::LastSeen, PrivacySettingKind::ProfilePhoto],
    );
    assert_eq!(
        settings.exception_load(PrivacySettingKind::LastSeen),
        PrivacyListLoadState::Failed
    );
    assert_eq!(
        settings.exception_load(PrivacySettingKind::ProfilePhoto),
        PrivacyListLoadState::Loaded
    );
    assert_eq!(
        settings.exceptions(PrivacySettingKind::ProfilePhoto),
        &[UserId::new(BOB)]
    );
    assert_eq!(
        settings.exception_hash(PrivacySettingKind::ProfilePhoto),
        Some("2:new")
    );
}

#[tokio::test]
async fn saving_unloaded_privacy_list_is_rejected() {
    let (core, _store, app) = test_core();
    let mut settings = PrivacySettings::default();
    settings.set_exception_load(PrivacySettingKind::LastSeen, PrivacyListLoadState::Failed);
    core.set_privacy_settings(settings);
    set_privacy_exceptions(
        core.clone(),
        None,
        PrivacySettingKind::LastSeen,
        vec![UserId::new(ANA)],
    )
    .await;
    let errors = drain_errors(&app);
    assert!(errors.iter().any(|message| message.contains("Retry before saving")));
    assert!(core.privacy_settings().exceptions(PrivacySettingKind::LastSeen).is_empty());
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
