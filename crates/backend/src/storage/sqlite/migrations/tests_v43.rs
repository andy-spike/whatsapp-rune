use super::super::test_support::*;
use crate::storage::{OfflineActionKind, OfflineMessageRange, OfflineMessageRangeKey};

#[test]
fn migrate_v42_to_v43_adds_indexes_range_columns_and_fts_secure_delete() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v43-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 10)).unwrap();
        store.upsert_message(&text("m1", 10, "searchable token")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX message_receipts_user;
                 DROP INDEX message_reactions_sender;
                 DROP INDEX messages_sender;
                 DROP TABLE offline_queue;
                 DROP TABLE pending_read_receipts;
                 CREATE TABLE offline_queue (
                     id         INTEGER PRIMARY KEY AUTOINCREMENT,
                     chat_id    TEXT NOT NULL,
                     kind_json  TEXT NOT NULL,
                     attempts   INTEGER NOT NULL DEFAULT 0,
                     created_at INTEGER NOT NULL,
                     last_error TEXT
                 );
                 CREATE INDEX offline_queue_chat ON offline_queue (chat_id, id);
                 CREATE TABLE pending_read_receipts (
                     id          INTEGER PRIMARY KEY AUTOINCREMENT,
                     chat_id     TEXT NOT NULL,
                     sender_jid  TEXT,
                     message_ids TEXT NOT NULL,
                     created_at  INTEGER NOT NULL
                 );
                 CREATE INDEX pending_read_receipts_chat ON pending_read_receipts (chat_id);
                 INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 0);
                 PRAGMA user_version = 42;",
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
        for index in [
            "message_receipts_user",
            "message_reactions_sender",
            "messages_sender",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                    [index],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "missing index {index}");
        }
        for table in ["offline_queue", "pending_read_receipts"] {
            let exists: bool = conn
                .query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = 'message_range_json')"
                    ),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "missing {table}.message_range_json");
        }
        let secure: i64 = conn
            .query_row(
                "SELECT v FROM messages_fts_config WHERE k = 'secure-delete'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(secure, 1);
    }
    assert_eq!(
        reopened.search_messages("searchable", None, 10).unwrap().len(),
        1
    );
    let range = OfflineMessageRange {
        last_message_timestamp: 10,
        last_system_message_timestamp: Some(9),
        messages: vec![OfflineMessageRangeKey {
            message_id: m("m1"),
            from_me: true,
            wire_sender: None,
            timestamp: 10,
        }],
    };
    let queued = reopened
        .enqueue_offline_action_with_range(
            &c(),
            &OfflineActionKind::DeleteChat,
            Some(&range),
            55,
        )
        .unwrap();
    assert!(queued > 0);
    drop(reopened);

    let again = SqliteChatStore::open(&path).unwrap();
    let actions = again.list_offline_actions().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].message_range, Some(range));
    drop(again);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn fts_secure_delete_and_clear_account_data_erase_tokens_from_disk() {
    let dir = std::env::temp_dir().join(format!("wr-fts-wipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let del_token = b"UNIQUE_DELETE_TOKEN_88442299";
    let wipe_token = b"UNIQUE_WIPE_TOKEN_77331155";
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 10)).unwrap();
        store
            .upsert_message(&text("m1", 10, std::str::from_utf8(del_token).unwrap()))
            .unwrap();
        store
            .upsert_message(&text("m2", 11, std::str::from_utf8(wipe_token).unwrap()))
            .unwrap();
        store
            .conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(before.windows(del_token.len()).any(|w| w == del_token));
        assert!(before.windows(wipe_token.len()).any(|w| w == wipe_token));

        assert!(store.delete_message(&c(), &m("m1")).unwrap().0);
        store
            .conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .unwrap();
        let after_delete = std::fs::read(&path).unwrap();
        assert!(
            !after_delete.windows(del_token.len()).any(|w| w == del_token),
            "deleted message token remained in app.db"
        );
        assert!(after_delete.windows(wipe_token.len()).any(|w| w == wipe_token));

        store.clear_account_data().unwrap();
        let after_wipe = std::fs::read(&path).unwrap();
        assert!(
            !after_wipe.windows(wipe_token.len()).any(|w| w == wipe_token),
            "wiped message token remained in app.db"
        );
        let secure: i64 = store
            .conn()
            .query_row(
                "SELECT v FROM messages_fts_config WHERE k = 'secure-delete'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(secure, 1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
