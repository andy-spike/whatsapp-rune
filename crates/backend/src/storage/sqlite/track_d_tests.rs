use super::test_support::*;
use crate::domain::*;

#[test]
fn status_viewers_record_views_and_reactions_for_own_statuses_only() {
    let store = store();
    let own = status_item(
        "own",
        "15550001111@s.whatsapp.net",
        1_700_000_000,
        StatusContent::Text {
            text: "hi".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
    );
    let mut own = own;
    own.outgoing = true;
    own.audience = Some(StatusAudience {
        mode: StatusAudienceMode::OnlyWith,
        users: vec![UserId::new("15550002222@s.whatsapp.net")],
    });
    store.upsert_status(&own, None).unwrap();
    let other = status_item(
        "other",
        "15550003333@s.whatsapp.net",
        1_700_000_000,
        StatusContent::Text {
            text: "theirs".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
    );
    store.upsert_status(&other, None).unwrap();

    let viewer = UserId::new("15550002222@s.whatsapp.net");
    assert!(store.record_status_viewer(&own.id, &viewer, 1_700_000_100).unwrap());
    assert!(store.set_status_reaction(&own.id, &viewer, "❤️", 1_700_000_110).unwrap());
    assert!(!store.record_status_viewer(&other.id, &viewer, 1_700_000_100).unwrap());
    assert!(!store.set_status_reaction(&other.id, &viewer, "❤️", 1_700_000_110).unwrap());

    let viewers = store.list_status_viewers(&own.id).unwrap();
    assert_eq!(viewers.len(), 1);
    assert_eq!(viewers[0].user_id, viewer);
    assert_eq!(viewers[0].viewed_at, Some(1_700_000_100));
    assert_eq!(viewers[0].reaction.as_deref(), Some("❤️"));
    assert_eq!(viewers[0].reacted_at, Some(1_700_000_110));

    let active = store.list_active_statuses(0).unwrap();
    let loaded = active.iter().find(|item| item.id == own.id).unwrap();
    let audience = loaded.audience.as_ref().unwrap();
    assert_eq!(audience.mode, StatusAudienceMode::OnlyWith);
    assert_eq!(audience.users, vec![viewer.clone()]);

    assert!(store.delete_status(&own.id).unwrap());
    assert!(store.list_status_viewers(&own.id).unwrap().is_empty());
}

#[test]
fn old_status_and_group_rows_deserialize_with_defaults() {
    let status: StatusItem = serde_json::from_str(
        r#"{"id":"s1","author":"u@s.whatsapp.net","author_name":"A","outgoing":true,"timestamp":1,"content":{"Text":{"text":"hi","background_argb":1,"font":0}},"viewed":true}"#,
    )
    .unwrap();
    assert!(status.audience.is_none());
    assert!(status.wire_author.is_none());

    let group: GroupInfo = serde_json::from_str(
        r#"{"id":"g@g.us","subject":"G","description":null,"owner":null,"created_at":null,"participants":[{"id":"u@s.whatsapp.net","name":null,"is_admin":false,"is_super_admin":false}],"admins_only":false}"#,
    )
    .unwrap();
    assert!(!group.member_link_mode_all);
    assert!(!group.allow_admin_reports);
    assert!(!group.limit_sharing);
    assert!(!group.join_request_pending);
    assert!(group.participants[0].label.is_none());

    let contact: ContactInfo = serde_json::from_str(
        r#"{"id":"u@s.whatsapp.net","name":null,"push_name":null,"phone":null,"about":null,"avatar_path":null}"#,
    )
    .unwrap();
    assert!(contact.username.is_none());

    let mut privacy = PrivacySettings::default();
    privacy.set_exceptions(PrivacySettingKind::LastSeen, vec![UserId::new("u@s.whatsapp.net")]);
    privacy.set_exception_hash(PrivacySettingKind::LastSeen, Some("2:hash".into()));
    let json = serde_json::to_string(&privacy).unwrap();
    let restored: PrivacySettings = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.exceptions(PrivacySettingKind::LastSeen).len(), 1);
    assert_eq!(restored.exception_hash(PrivacySettingKind::LastSeen), Some("2:hash"));
    let old_privacy: PrivacySettings = serde_json::from_str(r#"{"loaded":true}"#).unwrap();
    assert!(old_privacy.exceptions(PrivacySettingKind::LastSeen).is_empty());
    assert_eq!(
        old_privacy.exception_load(PrivacySettingKind::LastSeen),
        PrivacyListLoadState::NotLoaded
    );
}

#[test]
fn migrate_v23_to_v24_adds_status_audience_and_viewers_table() {
    let dir = std::env::temp_dir().join(format!("wr-mig-d-v24-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let old = status_item(
            "old",
            "15550001111@s.whatsapp.net",
            1_700_000_000,
            StatusContent::Text {
                text: "old".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
        );
        store.upsert_status(&old, None).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE status_viewers;
                 ALTER TABLE status_items DROP COLUMN audience_json;
                 PRAGMA user_version = 23;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let active = reopened.list_active_statuses(0).unwrap();
    assert_eq!(active.len(), 1);
    assert!(active[0].audience.is_none());
    let table_exists: bool = reopened
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'status_viewers')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(table_exists);
    let viewer = UserId::new("15550002222@s.whatsapp.net");
    let mut own = active[0].clone();
    own.id = MessageId::new("own-status-1");
    own.outgoing = true;
    reopened.upsert_status(&own, None).unwrap();
    assert!(reopened.record_status_viewer(&own.id, &viewer, 5).unwrap());
    assert_eq!(reopened.list_status_viewers(&own.id).unwrap().len(), 1);
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}
