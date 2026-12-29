use super::super::test_support::*;
use crate::domain::*;
#[test]
fn migrate_v19_to_v20_backfills_last_mentions() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v20-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let keep = ChatId::new("keep");
    let deleted = ChatId::new("deleted");
    let mention = Mention {
        token: "888000".into(),
        user: Some(UserId::new("888000@lid")),
        wire: Some("888000@lid".into()),
    };
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut keep_chat = chat("keep", 20);
        keep_chat.last_mentions = vec![mention.clone()];
        store.upsert_chat(&keep_chat).unwrap();
        let mut older = text("old", 10, "old");
        older.chat_id = keep.clone();
        store.upsert_message(&older).unwrap();
        let mut latest = text("new", 20, "@888000 hi");
        latest.chat_id = keep.clone();
        latest.mentions = vec![mention.clone()];
        store.upsert_message(&latest).unwrap();

        let mut deleted_chat = chat("deleted", 30);
        deleted_chat.last_mentions = vec![mention.clone()];
        store.upsert_chat(&deleted_chat).unwrap();
        let mut gone = text("gone", 30, "@888000 hi");
        gone.chat_id = deleted.clone();
        gone.mentions = vec![mention.clone()];
        gone.deleted = true;
        store.upsert_message(&gone).unwrap();

        store
            .conn()
            .execute_batch(
                "ALTER TABLE chats DROP COLUMN last_mentions_json;
                 PRAGMA user_version = 19;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let column: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_mentions_json')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(column);
    }
    let keep_summary = reopened.get_chat(&keep).unwrap().unwrap();
    assert_eq!(keep_summary.last_mentions, vec![mention.clone()]);
    let deleted_summary = reopened.get_chat(&deleted).unwrap().unwrap();
    assert!(deleted_summary.last_mentions.is_empty());

    let roundtrip = Mention {
        token: "15550001111".into(),
        user: Some(UserId::new("15550001111@s.whatsapp.net")),
        wire: Some("15550001111@s.whatsapp.net".into()),
    };
    let mut saved = keep_summary;
    saved.last_mentions = vec![roundtrip.clone()];
    reopened.upsert_chat(&saved).unwrap();
    assert_eq!(
        reopened.get_chat(&keep).unwrap().unwrap().last_mentions,
        vec![roundtrip]
    );
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v21_to_v22_adds_active_timestamp_index_for_filtered_search() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v22-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_active_ts;
                 PRAGMA user_version = 21;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let conn = reopened.conn();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let index: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'index' AND name = 'messages_active_ts')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(index);
    let plan = |sql: &str| -> String {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("|")
    };
    let global = plan(
        "EXPLAIN QUERY PLAN
         SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                m.kind_json, m.link_preview_json
         FROM messages m
         LEFT JOIN chats c ON c.id = m.chat_id
         WHERE m.deleted = 0 AND m.kind_json LIKE '{\"Image\"%'
         ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC",
    );
    assert!(global.contains("messages_active_ts"), "{global}");
    assert!(!global.contains("TEMP B-TREE"), "{global}");
    let in_chat = plan(
        "EXPLAIN QUERY PLAN
         SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                m.kind_json, m.link_preview_json
         FROM messages m
         LEFT JOIN chats c ON c.id = m.chat_id
         WHERE m.chat_id = 'c' AND m.deleted = 0 AND m.kind_json LIKE '{\"Image\"%'
         ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC",
    );
    assert!(in_chat.contains("messages_page"), "{in_chat}");
    assert!(!in_chat.contains("TEMP B-TREE"), "{in_chat}");
    drop(conn);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v22_to_v23_backfills_call_logs_into_chat_messages() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v23-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let newer_chat = ChatId::new("newer");
    let older_chat = ChatId::new("older");
    let missing_chat = ChatId::new("missing");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut newer = chat("newer", 100);
        newer.unread_count = 2;
        store.upsert_chat(&newer).unwrap();
        let older = chat("older", 500);
        store.upsert_chat(&older).unwrap();

        let mut connected = call_record("call-newer", "newer", 300);
        connected.outcome = CallOutcome::Connected;
        connected.duration_secs = Some(160);
        store.upsert_call_log(&connected).unwrap();

        let mut old = call_record("call-older", "older", 200);
        old.outcome = CallOutcome::Missed;
        old.is_video = false;
        old.duration_secs = None;
        old.direction = CallDirection::Outgoing;
        store.upsert_call_log(&old).unwrap();

        let mut ongoing = call_record("call-ongoing", "newer", 400);
        ongoing.outcome = CallOutcome::Ongoing;
        store.upsert_call_log(&ongoing).unwrap();

        let missing = call_record("call-missing", "missing", 600);
        store.upsert_call_log(&missing).unwrap();

        store
            .conn()
            .execute_batch("PRAGMA user_version = 22;")
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let newer_message = reopened
        .get_message(&newer_chat, &MessageId::new("call:call-newer"))
        .unwrap()
        .unwrap();
    assert_eq!(
        newer_message.kind,
        MessageKind::Call {
            call_id: Some("call-newer".into()),
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Connected,
            duration_secs: Some(160),
        }
    );
    assert_eq!(newer_message.receipt, ReceiptState::Read);
    let newer_summary = reopened.get_chat(&newer_chat).unwrap().unwrap();
    assert_eq!(newer_summary.last_message_ts, 300);
    assert_eq!(newer_summary.last_message_preview, "Video call · 2m 40s");
    assert_eq!(newer_summary.last_media, Some(MediaPreview::VideoCall));
    assert!(!newer_summary.last_message_outgoing);
    assert_eq!(newer_summary.unread_count, 2);

    let older_message = reopened
        .get_message(&older_chat, &MessageId::new("call:call-older"))
        .unwrap()
        .unwrap();
    assert!(older_message.outgoing);
    assert_eq!(older_message.sender_name, "You");
    assert_eq!(older_message.receipt, ReceiptState::Sent);
    assert!(matches!(
        older_message.kind,
        MessageKind::Call {
            outcome: CallOutcome::Missed,
            ..
        }
    ));
    let older_summary = reopened.get_chat(&older_chat).unwrap().unwrap();
    assert_eq!(older_summary.last_message_ts, 500);
    assert_eq!(older_summary.last_message_preview, "hi");
    assert!(
        reopened
            .get_message(&newer_chat, &MessageId::new("call:call-ongoing"))
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .get_message(&missing_chat, &MessageId::new("call:call-missing"))
            .unwrap()
            .is_none()
    );
    assert!(reopened.get_chat(&missing_chat).unwrap().is_none());
    reopened
        .conn()
        .execute_batch("PRAGMA user_version = 22;")
        .unwrap();
    drop(reopened);
    let rerun = SqliteChatStore::open(&path).unwrap();
    let count: i64 = rerun
        .conn()
        .query_row("SELECT count(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
    drop(rerun);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v23_to_v24_adds_notify_for_and_defaults_existing_rows() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v24-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let conn = store.conn();
        conn.execute_batch(
            "DROP INDEX chats_extras;
             ALTER TABLE chats DROP COLUMN notify_for_json;
             ALTER TABLE chats DROP COLUMN pinned_messages_json;
             PRAGMA user_version = 23;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let saved = reopened.get_chat(&ChatId::new("c")).unwrap().unwrap();
    assert_eq!(saved.notify_for, ChatNotify::All);
    assert!(saved.pinned_messages.is_empty());
    reopened
        .set_chat_notify_for(&ChatId::new("c"), ChatNotify::Highlights)
        .unwrap();
    assert_eq!(
        reopened.get_chat(&ChatId::new("c")).unwrap().unwrap().notify_for,
        ChatNotify::Highlights
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v24_to_v25_backfills_single_legacy_pin_into_pin_list() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v25-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut saved = chat("c", 10);
        saved.pinned_message_id = Some(MessageId::new("old"));
        saved.pinned_until = Some(500);
        store.upsert_chat(&saved).unwrap();
        let conn = store.conn();
        conn.execute_batch(
            "DROP INDEX chats_extras;
             ALTER TABLE chats DROP COLUMN pinned_messages_json;
             UPDATE chats SET pinned_message_id = 'old', pinned_until = 500;
             PRAGMA user_version = 24;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let saved = reopened.get_chat(&ChatId::new("c")).unwrap().unwrap();
    assert_eq!(saved.pinned_message_id, Some(MessageId::new("old")));
    assert_eq!(saved.pinned_until, Some(500));
    assert_eq!(
        saved.pinned_messages,
        vec![ChatPin {
            message_id: MessageId::new("old"),
            pinned_at: 0,
            pinned_until: Some(500),
        }]
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v25_to_v26_adds_ephemeral_start_defaulting_to_zero() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v26-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut item = text("m1", now, "hi");
        item.ephemeral_expiration = 100;
        store.upsert_message(&item).unwrap();
        let conn = store.conn();
        conn.execute_batch(
            "DROP INDEX messages_expiry_due;
             ALTER TABLE messages DROP COLUMN ephemeral_start;
             PRAGMA user_version = 25;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let saved = reopened
        .get_message(&c(), &MessageId::new("m1"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.ephemeral_expiration, 100);
    assert_eq!(saved.ephemeral_start, 0);
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v26_to_v27_adds_expiry_partial_index() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v27-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.conn().execute_batch(
            "DROP INDEX messages_expiry_due;
             DROP INDEX messages_media_local_path;
             DROP INDEX messages_media_thumbnail_path;
             DROP INDEX messages_link_preview_thumbnail;
             PRAGMA user_version = 26;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let sql: String = reopened
        .conn()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'messages_expiry_due'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sql.contains("WHERE ephemeral_expiration > 0 AND kept = 0"));
    for index in [
        "messages_media_local_path",
        "messages_media_thumbnail_path",
        "messages_link_preview_thumbnail",
    ] {
        let found: bool = reopened
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        assert!(found, "{index}");
    }
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v27_to_v28_adds_pending_file_deletes_table() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v28-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.conn().execute_batch(
            "DROP TABLE pending_file_deletes;
             PRAGMA user_version = 27;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let found: bool = reopened
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'pending_file_deletes')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(found);
    assert!(reopened.pending_file_deletes().unwrap().is_empty());
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v28_to_v29_adds_chat_extras_partial_index() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v29-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.conn().execute_batch(
            "DROP INDEX chats_extras;
             PRAGMA user_version = 28;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let sql: String = reopened
        .conn()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'chats_extras'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sql.contains("notify_for_json != '\"All\"'"));
    assert!(sql.contains("pinned_messages_json IS NOT NULL"));
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v30_to_v31_creates_quick_replies_table_with_roundtrip() {
    let dir = std::env::temp_dir().join(format!("wr-mig-b-v31-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE quick_replies;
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
    let table: bool = reopened
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'quick_replies')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(table);
    let reply = QuickReply {
        id: "1700000000".into(),
        shortcut: "greet".into(),
        message: "Hi there! How can we help?".into(),
        keywords: vec!["hello".into(), "hi".into()],
        count: 4,
    };
    reopened.upsert_quick_reply(&reply).unwrap();
    assert_eq!(reopened.list_quick_replies().unwrap(), vec![reply.clone()]);
    let second = QuickReply {
        id: "1700000001".into(),
        shortcut: "hours".into(),
        message: "We're open 9 to 5".into(),
        keywords: Vec::new(),
        count: 0,
    };
    reopened.upsert_quick_reply(&second).unwrap();
    let listed = reopened.list_quick_replies().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].shortcut, "greet");
    assert_eq!(listed[1].id, "1700000001");
    reopened.delete_quick_reply("1700000000").unwrap();
    assert_eq!(reopened.list_quick_replies().unwrap(), vec![second]);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v36_to_v37_adds_global_media_indexes_and_queries_work() {
    let dir = std::env::temp_dir().join(format!("wr-mig-b-v37-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_global_media_ts;
                 DROP INDEX messages_global_media_size;
                 PRAGMA user_version = 36;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        for name in ["messages_global_media_ts", "messages_global_media_size"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                    [name],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "missing index {name}");
        }
    }
    let mut item = image("img", "cat");
    item.timestamp = 42;
    item.chat_id = c();
    reopened.upsert_chat(&chat("c", 42)).unwrap();
    reopened.upsert_message(&item).unwrap();
    let page = reopened
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, m("img"));
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v38_to_v39_adds_account_meta_with_roundtrip() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v39-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE account_meta;
                 PRAGMA user_version = 38;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'account_meta')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists);
    }
    assert_eq!(reopened.get_account_owner().unwrap(), None);
    let owner = crate::storage::AccountOwner {
        pn: Some("15550001111@s.whatsapp.net".into()),
        lid: Some("100000000000001@lid".into()),
    };
    reopened.set_account_owner(&owner).unwrap();
    drop(reopened);
    let reloaded = SqliteChatStore::open(&path).unwrap();
    assert_eq!(reloaded.get_account_owner().unwrap(), Some(owner));
    reloaded.clear_account_data().unwrap();
    assert_eq!(reloaded.get_account_owner().unwrap(), None);
    drop(reloaded);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v39_to_v40_backfills_favorite_chats_and_roundtrips_deferred_flags() {
    use crate::storage::StoredChatFlags;
    let dir = std::env::temp_dir().join(format!("wr-mig-v40-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut fav = chat("fav", 10);
        fav.favorite = true;
        store.upsert_chat(&fav).unwrap();
        store.upsert_chat(&chat("plain", 20)).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE favorite_chats;
                 DROP TABLE deferred_chat_flags;
                 PRAGMA user_version = 39;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        for table in ["favorite_chats", "deferred_chat_flags"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "missing table {table}");
        }
    }
    assert_eq!(
        reopened.list_favorite_chat_ids().unwrap(),
        vec![ChatId::new("fav")]
    );
    let pending = ChatId::new("pending");
    reopened
        .save_deferred_chat_flags(
            &pending,
            &StoredChatFlags {
                pinned: Some(true),
                muted_until: Some(Some(999)),
                ..Default::default()
            },
        )
        .unwrap();
    reopened
        .save_deferred_chat_flags(
            &pending,
            &StoredChatFlags {
                muted_until: Some(None),
                archived: Some(true),
                locked: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    let taken = reopened.take_deferred_chat_flags(&pending).unwrap().unwrap();
    assert_eq!(
        taken,
        StoredChatFlags {
            pinned: Some(true),
            muted_until: Some(None),
            archived: Some(true),
            favorite: None,
            locked: Some(true),
        }
    );
    assert_eq!(reopened.take_deferred_chat_flags(&pending).unwrap(), None);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v40_to_v41_preserves_data_and_adds_new_columns_and_tables() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v41-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, avatar_path TEXT, initials TEXT NOT NULL, last_message_preview TEXT NOT NULL, last_message_ts INTEGER NOT NULL, last_message_outgoing INTEGER NOT NULL, last_receipt TEXT, unread_count INTEGER NOT NULL, pinned INTEGER NOT NULL, muted_until INTEGER, archived INTEGER NOT NULL, last_sender TEXT, last_media TEXT, ephemeral_expiration INTEGER NOT NULL DEFAULT 0, pinned_message_id TEXT, pinned_until INTEGER, is_favorite INTEGER NOT NULL DEFAULT 0, is_locked INTEGER NOT NULL DEFAULT 0, last_mentions_json TEXT, notify_for_json TEXT NOT NULL DEFAULT '\"All\"', pinned_messages_json TEXT);
             CREATE TABLE messages (row_id INTEGER PRIMARY KEY, chat_id TEXT NOT NULL, id TEXT NOT NULL, timestamp INTEGER NOT NULL, sender_id TEXT NOT NULL, sender_name TEXT NOT NULL, outgoing INTEGER NOT NULL, kind_json TEXT NOT NULL, reply_json TEXT, receipt TEXT NOT NULL, edited INTEGER NOT NULL, deleted INTEGER NOT NULL, starred INTEGER NOT NULL, forwarded INTEGER NOT NULL DEFAULT 0, media_local_path TEXT, media_thumbnail_path TEXT, media_status_json TEXT, media_sha256 BLOB, raw_proto BLOB, wire_sender TEXT, mentions_json TEXT, view_once INTEGER NOT NULL DEFAULT 0, view_once_opened INTEGER NOT NULL DEFAULT 0, kept INTEGER NOT NULL DEFAULT 0, ephemeral_expiration INTEGER NOT NULL DEFAULT 0, link_preview_json TEXT, ephemeral_start INTEGER NOT NULL DEFAULT 0, seq INTEGER NOT NULL DEFAULT 0, UNIQUE (chat_id, id));
             CREATE TABLE message_reactions (chat_id TEXT NOT NULL, message_id TEXT NOT NULL, sender_id TEXT NOT NULL, emoji TEXT NOT NULL, sender_name TEXT, PRIMARY KEY (chat_id, message_id, sender_id));
             CREATE TABLE pending_mutations (seq INTEGER PRIMARY KEY AUTOINCREMENT, chat_id TEXT NOT NULL, target_id TEXT NOT NULL, author_id TEXT NOT NULL, from_me INTEGER NOT NULL, timestamp INTEGER NOT NULL, kind_json TEXT NOT NULL);
             CREATE TABLE account_meta (id INTEGER PRIMARY KEY CHECK (id = 1), pn TEXT, lid TEXT);
             CREATE TABLE chat_labels (chat_id TEXT NOT NULL, label_id TEXT NOT NULL, PRIMARY KEY (chat_id, label_id));
             CREATE TABLE message_labels (chat_id TEXT NOT NULL, message_id TEXT NOT NULL, label_id TEXT NOT NULL, PRIMARY KEY (chat_id, message_id, label_id));
             INSERT INTO chats (id, kind, title, initials, last_message_preview, last_message_ts, last_message_outgoing, unread_count, pinned, archived) VALUES ('c', '\"Direct\"', 'Ana', 'A', 'hi', 10, 0, 1, 0, 0);
             INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name, outgoing, kind_json, receipt, edited, deleted, starred) VALUES ('c', 'm1', 10, 'u', 'Ana', 0, '{\"Text\":\"hi\"}', '\"Delivered\"', 0, 0, 0);
             INSERT INTO message_reactions VALUES ('c', 'm1', 'u', '👍', 'Ana');
             INSERT INTO pending_mutations (chat_id, target_id, author_id, from_me, timestamp, kind_json) VALUES ('c', 'm1', 'u', 0, 10, '\"ReadSelf\"');
             INSERT INTO account_meta VALUES (1, '1555@s.whatsapp.net', '100@lid');
             PRAGMA user_version = 40;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        for (table, col) in [
            ("account_meta", "app_state_needs_resync"),
            ("messages", "edited_at"),
            ("message_reactions", "timestamp"),
            ("pending_mutations", "created_at"),
            ("chats", "marked_unread"),
        ] {
            let ok: bool = conn
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"),
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(ok, "missing {table}.{col}");
        }
        for table in [
            "contact_disappearing_defaults",
            "incoming_scheduled_envelopes",
            "pending_scheduled_reveals",
            "pending_read_receipts",
            "pending_unread_marks",
            "community_comments",
        ] {
            let ok: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(ok, "missing table {table}");
        }
        for idx in [
            "incoming_scheduled_envelopes_chat",
            "pending_read_receipts_chat",
            "community_comments_thread",
        ] {
            let ok: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                    [idx],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(ok, "missing index {idx}");
        }
    }
    assert_eq!(reopened.get_chat(&c()).unwrap().unwrap().title, "Ana");
    assert_eq!(reopened.get_message(&c(), &m("m1")).unwrap().unwrap().reactions.len(), 1);
    assert_eq!(reopened.get_message_edited_at(&c(), &m("m1")).unwrap(), Some(0));
    assert!(!reopened.get_app_state_needs_resync().unwrap());
    assert!(!reopened.is_marked_unread(&c()).unwrap());
    assert_eq!(reopened.get_account_owner().unwrap().unwrap().pn.as_deref(), Some("1555@s.whatsapp.net"));
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
