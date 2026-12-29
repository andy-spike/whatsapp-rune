use super::super::test_support::*;
use crate::storage::OfflineActionKind;

#[test]
fn migrate_v41_to_v42_creates_offline_queue_and_is_idempotent() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v42-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 10)).unwrap();
        store.upsert_message(&text("m1", 10, "kept")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE offline_queue;
                 PRAGMA user_version = 41;",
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
        let has_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'offline_queue')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_table);
        let has_index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'offline_queue_chat')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_index);
    }
    assert_eq!(reopened.get_message(&c(), &m("m1")).unwrap().unwrap().preview(), "kept");
    let id = reopened
        .enqueue_offline_action(
            &c(),
            &OfflineActionKind::SendMessage {
                message_id: m("m1"),
                handed_to_socket: false,
            },
            42,
        )
        .unwrap();
    assert!(id > 0);
    drop(reopened);

    let again = SqliteChatStore::open(&path).unwrap();
    assert_eq!(again.list_offline_actions().unwrap().len(), 1);
    drop(again);
    std::fs::remove_dir_all(&dir).unwrap();
}
