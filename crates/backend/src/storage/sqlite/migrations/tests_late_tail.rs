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
         ORDER BY m.timestamp DESC, m.id DESC",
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
         ORDER BY m.timestamp DESC, m.id DESC",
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
fn migrate_v23_to_v24_creates_quick_replies_table_with_roundtrip() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v24-{}", std::process::id()));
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
