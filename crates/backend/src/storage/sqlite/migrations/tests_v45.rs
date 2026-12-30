use std::path::Path;

use rusqlite::Connection;

use super::super::test_support::*;
use super::steps_v45::migrate_v44_to_v45;
use crate::domain::*;
use crate::storage::{
    AccountOwner, PendingMutation, PendingMutationKind, StagedHistoryKey, StagedHistoryMeta,
};

#[test]
fn migrate_v44_to_v45_adds_wipe_session_and_chat_history_cutoffs_idempotently() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v45-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .set_account_owner(&AccountOwner {
                pn: Some("1555@s.whatsapp.net".into()),
                lid: Some("100@lid".into()),
            })
            .unwrap();
        store.set_app_state_needs_resync(true).unwrap();
        store
            .set_wipe_flags(crate::storage::WipeFlags {
                wipe_media: true,
                ..Default::default()
            })
            .unwrap();
        store
            .conn()
            .execute_batch(
                "ALTER TABLE account_meta DROP COLUMN wipe_db;
                 ALTER TABLE account_meta DROP COLUMN wipe_session;
                 DROP TABLE chat_history_cutoffs;
                 PRAGMA user_version = 44;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let mut conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let has_col: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('account_meta') WHERE name = 'wipe_session')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_col);
        let has_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chat_history_cutoffs')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_table);
        let tx = conn.transaction().unwrap();
        migrate_v44_to_v45(&tx).unwrap();
        tx.commit().unwrap();
    }
    let flags = reopened.get_wipe_flags().unwrap();
    assert_eq!((flags.wipe_media, flags.wipe_session), (true, false));
    assert!(reopened.get_app_state_needs_resync().unwrap());
    assert_eq!(
        reopened.get_account_owner().unwrap().unwrap().pn.as_deref(),
        Some("1555@s.whatsapp.net")
    );
    reopened
        .set_wipe_flags(crate::storage::WipeFlags::default())
        .unwrap();
    assert!(!reopened.get_wipe_flags().unwrap().any());
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn chat_history_cutoffs_are_monotonic_merge_and_survive_delete_chat() {
    let store = store();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("1555@s.whatsapp.net");
    store.upsert_chat(&chat("100@lid", 10)).unwrap();
    store.upsert_chat(&chat("1555@s.whatsapp.net", 10)).unwrap();

    assert_eq!(store.get_chat_history_cutoff(&lid).unwrap(), None);
    store.set_chat_cleared_before(&lid, 200).unwrap();
    store.set_chat_cleared_before(&lid, 150).unwrap();
    store.set_chat_deleted_at(&lid, 120).unwrap();
    store.set_chat_deleted_at(&lid, 100).unwrap();
    assert_eq!(store.get_chat_history_cutoff(&lid).unwrap(), Some((200, 120)));

    store.set_chat_cleared_before(&pn, 180).unwrap();
    store.set_chat_deleted_at(&pn, 250).unwrap();
    store
        .save_pending_scheduled_reveal(&crate::storage::PendingScheduledReveal {
            reveal_key_id: "del-rev".into(),
            chat_id: Some(pn.clone()),
            reveal_key: vec![1; 32],
            scheduled_at: Some(300),
            created_at: 10,
        })
        .unwrap();

    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    let _ = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert_eq!(store.get_chat_history_cutoff(&lid).unwrap(), None);
    assert_eq!(store.get_chat_history_cutoff(&pn).unwrap(), Some((200, 250)));

    assert!(store.delete_chat(&pn).unwrap().0);
    assert_eq!(
        store
            .get_pending_scheduled_reveal_for_chat(&pn, "del-rev")
            .unwrap(),
        None
    );
    assert_eq!(store.get_chat_history_cutoff(&pn).unwrap(), Some((200, 250)));
}

#[test]
fn clear_account_data_empties_tables_sanitizes_settings_and_tracks_wipe_session() {
    let db = SqliteChatStore::open_in_memory().unwrap();
    let chat_id = ChatId::new("c");
    let message_id = MessageId::new("m1");
    let mut summary = chat("c", 10);
    summary.label_ids = vec!["l1".into()];
    db.upsert_chat(&summary).unwrap();
    db.upsert_label(&ChatLabel {
        id: "l1".into(),
        name: "Work".into(),
        color: 1,
        order_index: 0,
    })
    .unwrap();
    db.set_chat_label(&chat_id, "l1", true).unwrap();
    let mut item = text("m1", 10, "hello wipe");
    item.chat_id = chat_id.clone();
    db.upsert_message(&item).unwrap();
    db.set_message_label(&chat_id, &message_id, "l1", true)
        .unwrap();
    db.save_draft(
        &chat_id,
        &ChatDraft {
            text: "saved draft".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 14,
        },
    )
    .unwrap();
    db.set_chat_theme(
        &chat_id,
        &ChatTheme {
            color_scheme_id: Some("Emerald".into()),
            background_light_argb: None,
            background_dark_argb: None,
            doodle_enabled: false,
            stock_image_id: None,
            timestamp_ms: 15,
        },
    )
    .unwrap();
    db.save_scheduled_message(&ScheduledMessageItem {
        id: MessageId::new("scheduled-1"),
        chat_id: chat_id.clone(),
        preview: "later".into(),
        send_at: 200,
        reveal_key_id: "rk-1".into(),
        reveal_key: vec![1; 32],
        created_at: 15,
        state: ScheduledState::Scheduled,
        ephemeral_expiration: 0,
    })
    .unwrap();
    db.set_reaction(&chat_id, &message_id, &reaction("u", "ok"))
        .unwrap();
    db.set_message_secret(&chat_id, &message_id, &[1u8; 32])
        .unwrap();
    db.record_message_receipt(
        &chat_id,
        &message_id,
        &UserId::new("u"),
        ReceiptState::Read,
        false,
        11,
    )
    .unwrap();
    db.upsert_contact(&ContactInfo {
        id: UserId::new("u"),
        name: Some("Ana".into()),
        push_name: None,
        phone: Some("15550001111".into()),
        about: None,
        avatar_path: None,
        username: None,
    })
    .unwrap();
    db.upsert_group(&GroupInfo {
        id: ChatId::new("g"),
        subject: "Team".into(),
        description: None,
        owner: None,
        created_at: None,
        participants: Vec::new(),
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
    db.save_settings(&AppSettings {
        theme: ThemePreference::Dark,
        notifications_enabled: false,
        app_lock_hash: Some("secret-app-hash".into()),
        app_lock_timeout: AppLockTimeout::FifteenMinutes,
        app_lock_failed_attempts: 4,
        app_lock_lockout_until: 999,
        chat_lock_passcode_hash: Some("secret-chat-hash".into()),
        chat_lock_passcode_salt: Some("secret-salt".into()),
        chat_lock_failed_attempts: 3,
        chat_lock_lockout_until: 888,
        channel_notifications: vec!["ch1".into()],
        call_favorite_contacts: vec!["u1".into()],
        keep_chats_archived: false,
        disable_link_previews: true,
        ..AppSettings::default()
    })
    .unwrap();
    db.set_account_owner(&AccountOwner {
        pn: Some("15550009999@s.whatsapp.net".into()),
        lid: Some("100000000000099@lid".into()),
    })
    .unwrap();
    db.upsert_lid_pn("100000000000001@lid", "15550001111@s.whatsapp.net")
        .unwrap();
    db.save_pending_mutation(&PendingMutation {
        chat_id: chat_id.clone(),
        target_id: message_id.clone(),
        author_id: UserId::new("u"),
        from_me: false,
        timestamp: 11,
        kind: PendingMutationKind::ReadSelf,
    })
    .unwrap();
    db.stage_history_chunk(
        &StagedHistoryKey {
            chat: "c".into(),
            sender: "u".into(),
            id: "chunk".into(),
        },
        &StagedHistoryMeta::default(),
        b"data",
        12,
    )
    .unwrap();
    db.upsert_status(
        &status_item(
            "s1",
            "15550001111@s.whatsapp.net",
            100,
            StatusContent::Text {
                text: "status".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
        ),
        None,
    )
    .unwrap();
    db.set_status_muted(&UserId::new("u"), true).unwrap();
    db.conn()
        .execute(
            "INSERT INTO status_viewers (status_id, viewer_id, viewed_at) VALUES ('s1', 'u', 1)",
            [],
        )
        .unwrap();
    db.upsert_call_log(&call_record("call1", "15550001111@s.whatsapp.net", 100))
        .unwrap();
    db.test_add_pending_delete(Path::new("/tmp/pending-file"), 13);
    db.upsert_quick_reply(&QuickReply {
        id: "q1".into(),
        shortcut: "hi".into(),
        message: "Hello".into(),
        keywords: Vec::new(),
        count: 0,
    })
    .unwrap();
    db.set_chat_favorite(&chat_id, true).unwrap();
    db.save_deferred_chat_flags(
        &ChatId::new("deferred"),
        &crate::storage::StoredChatFlags {
            pinned: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    db.set_contact_disappearing_default(&UserId::new("u"), 86_400, 16)
        .unwrap();
    db.save_incoming_scheduled_envelope(&crate::storage::IncomingScheduledEnvelope {
        reveal_key_id: "env-1".into(),
        chat_id: chat_id.clone(),
        message_id: MessageId::new("env-m1"),
        sender_id: UserId::new("u"),
        sender_name: "Ana".into(),
        wire_sender: None,
        outgoing: false,
        timestamp: 16,
        scheduled_at: 200,
        raw_proto: vec![1, 2],
        created_at: 16,
        ephemeral_expiration: 0,
    })
    .unwrap();
    db.save_pending_scheduled_reveal(&crate::storage::PendingScheduledReveal {
        reveal_key_id: "rev-1".into(),
        chat_id: Some(chat_id.clone()),
        reveal_key: vec![3; 32],
        scheduled_at: Some(200),
        created_at: 16,
    })
    .unwrap();
    db.add_pending_read_receipt(&chat_id, Some("u@lid"), &["m1".into()], None, 16)
        .unwrap();
    db.add_pending_unread_mark(&chat_id, 16).unwrap();
    db.set_chat_cleared_before(&chat_id, 100).unwrap();
    db.set_chat_deleted_at(&chat_id, 120).unwrap();
    db.upsert_community_comment(&CommentItem {
        id: MessageId::new("cm1"),
        chat_id: chat_id.clone(),
        parent_message_id: message_id.clone(),
        sender_id: UserId::new("u"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 16,
        text: "hi".into(),
        ephemeral_expiration: 0,
        ephemeral_start: 0,
    })
    .unwrap();
    db.enqueue_offline_action(
        &chat_id,
        &crate::storage::OfflineActionKind::SendMessage {
            message_id: message_id.clone(),
            handed_to_socket: false,
        },
        17,
    )
    .unwrap();

    for table in [
        "chats",
        "labels",
        "chat_labels",
        "favorite_chats",
        "deferred_chat_flags",
        "contact_disappearing_defaults",
        "incoming_scheduled_envelopes",
        "pending_scheduled_reveals",
        "pending_read_receipts",
        "pending_unread_marks",
        "chat_history_cutoffs",
        "community_comments",
        "offline_queue",
        "messages",
        "message_labels",
        "drafts",
        "chat_themes",
        "scheduled_messages",
        "message_secrets",
        "message_reactions",
        "message_receipts",
        "contacts",
        "groups",
        "lid_pn_map",
        "pending_mutations",
        "history_sync_staging",
        "status_items",
        "status_mutes",
        "status_viewers",
        "call_logs",
        "pending_file_deletes",
        "quick_replies",
        "account_meta",
    ] {
        assert!(db.test_count(table) > 0, "table {table} was not seeded");
    }

    db.clear_account_data().unwrap();
    {
        let conn = db.conn();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let surviving = [
            "settings",
            "sqlite_sequence",
            "messages_fts_config",
            "messages_fts_data",
            "messages_fts_content",
            "messages_fts_docsize",
            "messages_fts_idx",
        ];
        for table in tables {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                    row.get(0)
                })
                .unwrap();
            if surviving.contains(&table.as_str()) {
                continue;
            }
            if table == "account_meta" {
                assert_eq!(count, 1);
                continue;
            }
            assert_eq!(count, 0, "table {table} still has {count} rows after wipe");
        }
    }
    let sanitized = db.load_settings().unwrap();
    assert_eq!(sanitized.theme, ThemePreference::Dark);
    assert!(!sanitized.notifications_enabled);
    assert_eq!(sanitized.app_lock_hash, None);
    assert_eq!(sanitized.app_lock_timeout, AppLockTimeout::default());
    assert_eq!(sanitized.app_lock_failed_attempts, 0);
    assert_eq!(sanitized.app_lock_lockout_until, 0);
    assert_eq!(sanitized.chat_lock_passcode_hash, None);
    assert_eq!(sanitized.chat_lock_passcode_salt, None);
    assert_eq!(sanitized.chat_lock_failed_attempts, 0);
    assert_eq!(sanitized.chat_lock_lockout_until, 0);
    assert!(sanitized.channel_notifications.is_empty());
    assert!(sanitized.call_favorite_contacts.is_empty());
    assert!(sanitized.keep_chats_archived);
    assert!(!sanitized.disable_link_previews);

    assert_eq!(db.get_account_owner().unwrap(), None);
    let flags = db.get_wipe_flags().unwrap();
    assert!(flags.wipe_media && flags.wipe_session);
    db.set_wipe_flags(crate::storage::WipeFlags::default())
        .unwrap();
    assert!(!db.get_wipe_flags().unwrap().any());

    db.conn()
        .execute(
            "INSERT OR REPLACE INTO settings (id, json) VALUES (1, '{corrupt')",
            [],
        )
        .unwrap();
    db.clear_account_data_keeping_session().unwrap();
    let flags = db.get_wipe_flags().unwrap();
    assert!(flags.wipe_media && !flags.wipe_session);
    assert_eq!(db.load_settings().unwrap(), AppSettings::default());
    db.set_wipe_flags(crate::storage::WipeFlags::default())
        .unwrap();
    assert!(!db.get_wipe_flags().unwrap().any());
}

#[test]
fn v45_schema_matches_migrated_v44_snapshot() {
    let dir = std::env::temp_dir().join(format!("wr-v45-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fresh_path = dir.join("fresh.db");
    let old_path = dir.join("old.db");
    let _ = SqliteChatStore::open(&fresh_path).unwrap();
    {
        let old = SqliteChatStore::open(&old_path).unwrap();
        old.conn()
            .execute_batch(
                "ALTER TABLE account_meta DROP COLUMN wipe_db;
                 ALTER TABLE account_meta DROP COLUMN wipe_session;
                 DROP TABLE chat_history_cutoffs;
                 PRAGMA user_version = 44;",
            )
            .unwrap();
    }
    let _ = SqliteChatStore::open(&old_path).unwrap();
    let cols = |p: &Path| -> Vec<String> {
        let conn = Connection::open(p).unwrap();
        let mut out = Vec::new();
        for t in ["account_meta", "chat_history_cutoffs"] {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({t})")).unwrap();
            let rows = stmt
                .query_map([], |r| {
                    Ok(format!(
                        "{t}|{}|{}|{}|{:?}|{}",
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?
                    ))
                })
                .unwrap();
            for row in rows {
                out.push(row.unwrap());
            }
        }
        out
    };
    assert_eq!(cols(&fresh_path), cols(&old_path));
    std::fs::remove_dir_all(&dir).unwrap();
}
