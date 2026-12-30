use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use whatsapp_rust::waproto::protobuf::EnumValue;

pub type PrivacyAction = wa::sync_action_value::StatusPrivacyAction;
pub type Mode = wa::sync_action_value::status_privacy_action::StatusDistributionMode;

pub fn privacy_action(mode: Option<Mode>, listed: &[&str]) -> PrivacyAction {
    let mut action = PrivacyAction::default();
    action.mode = mode.map(EnumValue::from);
    action.user_jid = listed.iter().map(|jid| (*jid).to_owned()).collect();
    action
}

#[test]
pub fn status_recipients_filter_allow_deny_and_canonical_aliases() {
    let contacts = vec![
        "15550001111@s.whatsapp.net".to_owned(),
        "15550002222@s.whatsapp.net".to_owned(),
        "999@lid".to_owned(),
        "status@broadcast".to_owned(),
    ];
    let own = Some("15559999999@s.whatsapp.net");
    let canonical = |raw: &str| match raw {
        "999@lid" => "15550009999@s.whatsapp.net".to_owned(),
        other => other.to_owned(),
    };
    let (privacy, recipients) = status_recipients(own, &contacts, None, &canonical);
    assert_eq!(privacy, StatusPrivacySetting::Contacts);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550001111@s.whatsapp.net".to_owned(),
            "15550002222@s.whatsapp.net".to_owned(),
            "15550009999@s.whatsapp.net".to_owned(),
        ]
    );

    let allow = privacy_action(
        Some(Mode::ALLOW_LIST),
        &["15550001111@s.whatsapp.net", "999@lid"],
    );
    let (privacy, recipients) = status_recipients(own, &contacts, Some(&allow), &canonical);
    assert_eq!(privacy, StatusPrivacySetting::AllowList);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550001111@s.whatsapp.net".to_owned(),
            "15550009999@s.whatsapp.net".to_owned(),
        ]
    );

    let deny = privacy_action(Some(Mode::DENY_LIST), &["15550002222@s.whatsapp.net"]);
    let (privacy, recipients) = status_recipients(own, &contacts, Some(&deny), &canonical);
    assert_eq!(privacy, StatusPrivacySetting::DenyList);
    assert!(recipients.contains(&"15550001111@s.whatsapp.net".to_owned()));
    assert!(recipients.contains(&"15550009999@s.whatsapp.net".to_owned()));
    assert!(!recipients.contains(&"15550002222@s.whatsapp.net".to_owned()));

    let close_friends = privacy_action(Some(Mode::CLOSE_FRIENDS), &["15550002222@s.whatsapp.net"]);
    let (privacy, recipients) = status_recipients(own, &contacts, Some(&close_friends), &canonical);
    assert_eq!(privacy, StatusPrivacySetting::AllowList);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550002222@s.whatsapp.net".to_owned(),
        ]
    );

    let mut unknown = privacy_action(None, &["15550001111@s.whatsapp.net"]);
    unknown.mode = Some(EnumValue::from(99));
    let (privacy, recipients) = status_recipients(own, &contacts, Some(&unknown), &canonical);
    assert_eq!(privacy, StatusPrivacySetting::AllowList);
    assert_eq!(
        recipients,
        vec![
            "15559999999@s.whatsapp.net".to_owned(),
            "15550001111@s.whatsapp.net".to_owned(),
        ]
    );
}

pub fn status_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-status-tests"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

pub fn item(id: &str, author: &str, timestamp: i64, outgoing: bool, viewed: bool) -> StatusItem {
    StatusItem {
        id: MessageId::new(id),
        author: UserId::new(author),
        author_name: "Item".into(),
        wire_author: Some(author.to_owned()),
        outgoing,
        timestamp,
        content: StatusContent::Text {
            text: format!("status {id}"),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
        viewed,
        raw_proto: None,
        audience: None,
    }
}

#[tokio::test]
pub async fn load_statuses_groups_orders_prunes_and_resolves_contacts() {
    let (core, store, app) = status_core();
    let own = "15559999999@s.whatsapp.net";
    let ana = "15550001111@s.whatsapp.net";
    let bob = "15550002222@s.whatsapp.net";
    let mia = "15550003333@s.whatsapp.net";
    let dave = "15550004444@s.whatsapp.net";
    let avatar = PathBuf::from("/tmp/ana-avatar.jpg");
    store
        .upsert_contact(&ContactInfo {
            id: UserId::new(ana),
            name: Some("Ana Lovelace".into()),
            push_name: Some("Ana".into()),
            phone: Some("15550001111".into()),
            about: None,
            avatar_path: Some(avatar.clone()),
        username: None,
        })
        .unwrap();
    store
        .upsert_contact(&ContactInfo {
            id: UserId::new(bob),
            name: None,
            push_name: Some("Bobby".into()),
            phone: Some("15550002222".into()),
            about: None,
            avatar_path: None,
        username: None,
        })
        .unwrap();
    let now = now();
    store
        .upsert_status(&item("own-1", own, now - 500, true, true), Some(&[1]))
        .unwrap();
    store
        .upsert_status(&item("ana-2", ana, now - 100, false, false), None)
        .unwrap();
    store
        .upsert_status(&item("ana-1", ana, now - 300, false, false), None)
        .unwrap();
    store
        .upsert_status(&item("bob-1", bob, now - 200, false, true), None)
        .unwrap();
    store
        .upsert_status(&item("mia-1", mia, now - 900, false, false), None)
        .unwrap();
    store
        .upsert_status(
            &item("dave-old", dave, now - STATUS_TTL_SECS - 10, false, false),
            None,
        )
        .unwrap();
    store.set_status_muted(&UserId::new(mia), true).unwrap();
    core.observe_authoritative_server_timestamp(now);
    load_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let groups = events
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups),
            _ => None,
        })
        .expect("statuses loaded");
    assert_eq!(
        groups
            .iter()
            .map(|group| group.author.as_str())
            .collect::<Vec<_>>(),
        [own, ana, bob, mia]
    );
    assert!(groups[0].is_own);
    assert_eq!(groups[0].unviewed_count, 0);
    let ana_group = &groups[1];
    assert_eq!(ana_group.author_name, "Ana Lovelace");
    assert_eq!(ana_group.avatar_path.as_deref(), Some(avatar.as_path()));
    assert_eq!(ana_group.unviewed_count, 2);
    assert_eq!(
        ana_group
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["ana-1", "ana-2"]
    );
    assert_eq!(ana_group.latest_timestamp, now - 100);
    assert_eq!(groups[2].author_name, "Bobby");
    assert_eq!(groups[2].unviewed_count, 0);
    assert!(groups[3].muted);
    assert_eq!(groups[3].unviewed_count, 1);
    assert!(
        store
            .list_active_statuses(0)
            .unwrap()
            .iter()
            .all(|item| item.id.as_str() != "dave-old")
    );

    let first_ana = ana_group.items[0].clone();
    mark_status_viewed(core, None, first_ana.id.clone(), first_ana.author.clone()).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let updated = events
        .into_iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups),
            _ => None,
        })
        .expect("statuses reloaded");
    let ana = updated
        .iter()
        .find(|group| group.author.as_str() == ana)
        .unwrap();
    assert_eq!(ana.unviewed_count, 1);
    assert!(ana.items[0].viewed);
}

#[tokio::test]
pub async fn download_status_media_offline_marks_media_failed_and_emits_statuses() {
    let (core, store, app) = status_core();
    let author = "15550001111@s.whatsapp.net";
    let status = StatusItem {
        id: MessageId::new("img-1"),
        author: UserId::new(author),
        author_name: "Ana".into(),
        wire_author: Some(author.into()),
        outgoing: false,
        timestamp: now(),
        content: StatusContent::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                ..MediaMeta::default()
            },
            caption: Some("Photo".into()),
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, Some(&[1, 2, 3])).unwrap();
    app.drain_events(&mut Vec::new());
    download_status_media(core, None, status.id.clone()).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let failed = events
        .into_iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => groups
                .into_iter()
                .flat_map(|group| group.items)
                .find(|item| item.id == status.id)
                .and_then(|item| item.content.media().map(|media| media.status.clone())),
            _ => None,
        })
        .expect("status media updated");
    assert_eq!(failed, MediaStatus::Failed("Couldn't download".to_owned()));
    let stored = store.list_active_statuses(0).unwrap();
    assert_eq!(
        stored[0].content.media().unwrap().status,
        MediaStatus::Failed("Couldn't download".to_owned())
    );
}

#[test]
pub fn status_reply_quotes_status_in_a_direct_chat() {
    let (core, store, _app) = status_core();
    let ana = "15550001111@s.whatsapp.net";
    let status = StatusItem {
        id: MessageId::new("status-1"),
        author: UserId::new(ana),
        author_name: "Ana Lovelace".into(),
        wire_author: Some("999@lid".into()),
        outgoing: false,
        timestamp: now(),
        content: StatusContent::Text {
            text: "Hello status".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    let delivery = crate::whatsapp::outgoing::status_reply(
        &core,
        &UserId::new(ana),
        &status,
        "Looks great".into(),
    )
    .expect("reply delivery");
    let context = delivery.message.context_info().unwrap();
    assert_eq!(context.remote_jid.as_deref(), Some("status@broadcast"));
    assert_eq!(context.stanza_id.as_deref(), Some("status-1"));
    assert_eq!(context.participant.as_deref(), Some("999@lid"));
    assert!(context.quoted_message.as_option().is_some());
    let chat = ChatId::new(ana);
    let stored = store
        .get_message(&chat, &delivery.id)
        .unwrap()
        .expect("stored reply");
    assert_eq!(stored.chat_id, chat);
    assert!(stored.outgoing);
    assert_eq!(stored.receipt, ReceiptState::Pending);
    let quoted = stored.reply_to.unwrap();
    assert_eq!(quoted.message_id, MessageId::new("status-1"));
    assert_eq!(quoted.sender_name, "Ana Lovelace");
    assert_eq!(quoted.preview, "Hello status");
    assert_eq!(quoted.remote_jid, Some(ChatId::new("status@broadcast")));
}

#[tokio::test]
pub async fn archived_own_statuses_keep_viewers_and_likes_and_respect_the_setting() {
    let (core, store, app) = status_core();
    let own = "15559999999@s.whatsapp.net";
    let ana = "15550001111@s.whatsapp.net";
    let now = now();
    let old_own = item("old-own", own, now - STATUS_TTL_SECS - 500, true, true);
    let old_other = item("old-ana", ana, now - STATUS_TTL_SECS - 500, false, false);
    let recent_own = item("recent-own", own, now - 500, true, true);
    store.upsert_status(&old_own, Some(&[1])).unwrap();
    store.upsert_status(&old_other, None).unwrap();
    store.upsert_status(&recent_own, Some(&[2])).unwrap();
    store
        .upsert_contact(&ContactInfo {
            id: UserId::new(ana),
            name: Some("Ana Lovelace".into()),
            push_name: None,
            phone: None,
            about: None,
            avatar_path: None,
            username: None,
        })
        .unwrap();
    let viewer = UserId::new(ana);
    store.record_status_viewer(&old_own.id, &viewer, now - 1000).unwrap();
    store.set_status_reaction(&old_own.id, &viewer, "❤️", now - 900).unwrap();
    load_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let archived = events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::ArchivedStatusesLoaded(archived) => Some(archived.clone()),
            _ => None,
        })
        .expect("archived statuses loaded");
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].status.id.as_str(), "old-own");
    assert_eq!(archived[0].viewers.len(), 1);
    assert_eq!(archived[0].viewers[0].name, "Ana Lovelace");
    assert_eq!(archived[0].viewers[0].reaction.as_deref(), Some("❤️"));
    assert_eq!(archived[0].likes(), 1);
    let active = store.list_active_statuses(now - STATUS_TTL_SECS).unwrap();
    assert_eq!(
        active.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        ["recent-own"]
    );
    assert!(store.get_status(&old_other.id).unwrap().is_none());

    delete_own_status(core.clone(), None, old_own.id.clone())
        .await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, .. } if message == "Status deleted"
    )));
    let archived = events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::ArchivedStatusesLoaded(archived) => Some(archived.clone()),
            _ => None,
        })
        .expect("archived statuses reloaded");
    assert!(archived.is_empty());
    assert!(store.get_status(&old_own.id).unwrap().is_none());

    let old_again = item("old-again", own, now - STATUS_TTL_SECS - 700, true, true);
    store.upsert_status(&old_again, Some(&[3])).unwrap();
    let mut settings = core.settings();
    settings.status_archive_enabled = false;
    core.set_settings(settings);
    core.observe_authoritative_server_timestamp(now);
    load_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let archived = events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::ArchivedStatusesLoaded(archived) => Some(archived.clone()),
            _ => None,
        })
        .expect("archived statuses reloaded after disabling");
    assert!(archived.is_empty());
    assert!(store.get_status(&old_again.id).unwrap().is_none());
    assert!(store.get_status(&recent_own.id).unwrap().is_some());
}

#[test]
pub fn clear_archived_statuses_removes_only_expired_own_statuses() {
    let (core, store, app) = status_core();
    let own = "15559999999@s.whatsapp.net";
    let now = now();
    store
        .upsert_status(&item("old-1", own, now - STATUS_TTL_SECS - 10, true, true), None)
        .unwrap();
    store
        .upsert_status(&item("old-2", own, now - STATUS_TTL_SECS - 20, true, true), None)
        .unwrap();
    store
        .upsert_status(&item("recent", own, now - 10, true, true), None)
        .unwrap();
    let viewer = UserId::new("15550001111@s.whatsapp.net");
    store.record_status_viewer(&MessageId::new("old-1"), &viewer, now).unwrap();
    clear_archived_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, .. } if message == "Archived statuses deleted"
    )));
    assert!(store.get_status(&MessageId::new("old-1")).unwrap().is_none());
    assert!(store.get_status(&MessageId::new("old-2")).unwrap().is_none());
    assert!(store.list_status_viewers(&MessageId::new("old-1")).unwrap().is_empty());
    assert!(store.get_status(&MessageId::new("recent")).unwrap().is_some());
}

#[tokio::test]
pub async fn set_status_muted_rolls_back_when_offline() {
    let (core, store, app) = status_core();
    let user = UserId::new("15550001111@s.whatsapp.net");
    assert!(!store.list_muted_status_users().unwrap().contains(&user));

    set_status_muted(core.clone(), None, user.clone(), true).await;
    assert!(!store.list_muted_status_users().unwrap().contains(&user));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true } if message.contains("offline")
    )));

    store.set_status_muted(&user, true).unwrap();
    set_status_muted(core, None, user.clone(), false).await;
    assert!(store.list_muted_status_users().unwrap().contains(&user));
}

#[tokio::test]
pub async fn stage_status_media_cleans_up_on_drop_and_uses_private_permissions() {
    let (core, _, _) = status_core();
    let id = MessageId::new("ST-CLEAN-1");
    let (cached, thumb, cleanup) =
        stage_status_media(&core, &id, "jpg", b"image-bytes".to_vec(), Some(b"thumb")).await;
    let cached = cached.expect("cached media");
    let thumb = thumb.expect("cached thumb");
    assert!(cached.exists());
    assert!(thumb.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&cached).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&thumb).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(cleanup);
    assert!(!cached.exists());
    assert!(!thumb.exists());

    let id2 = MessageId::new("ST-KEEP-1");
    let (cached2, thumb2, mut cleanup2) =
        stage_status_media(&core, &id2, "jpg", b"image-bytes".to_vec(), Some(b"thumb")).await;
    let cached2 = cached2.expect("cached media");
    let thumb2 = thumb2.expect("cached thumb");
    cleanup2.disarm();
    drop(cleanup2);
    assert!(cached2.exists());
    assert!(thumb2.exists());
    let _ = std::fs::remove_file(&cached2);
    let _ = std::fs::remove_file(&thumb2);
}

#[test]
pub fn m5_load_statuses_uses_effective_now_not_skewed_local_clock() {
    let (core, store, app) = status_core();
    let ana = "15550001111@s.whatsapp.net";
    let local_now = now();
    let calibrated_now = local_now - 7_200;
    core.observe_authoritative_server_timestamp(calibrated_now);
    let ts = local_now - STATUS_TTL_SECS - 3_600;
    store
        .upsert_status(&item("skew-keep", ana, ts, false, false), None)
        .unwrap();
    load_statuses(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let groups = events
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups),
            _ => None,
        })
        .expect("statuses loaded");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].items[0].id.as_str(), "skew-keep");
    assert!(store.get_status(&MessageId::new("skew-keep")).unwrap().is_some());
}
