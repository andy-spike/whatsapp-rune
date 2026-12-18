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
