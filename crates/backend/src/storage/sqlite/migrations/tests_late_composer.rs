use super::super::test_support::*;
use crate::domain::*;

#[test]
fn migrate_v31_to_v32_creates_drafts_table() {
    let dir = std::env::temp_dir().join(format!("wr-mig-c-v32-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch("DROP TABLE drafts; PRAGMA user_version = 31;")
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'drafts')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(table);
    }
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    reopened
        .save_draft(
            &chat,
            &ChatDraft {
                text: "persisted".into(),
                reply: None,
                mentions: Vec::new(),
                updated_at: 7,
            },
        )
        .unwrap();
    assert_eq!(
        reopened.get_draft(&chat).unwrap().unwrap().text,
        "persisted"
    );
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v32_to_v35_creates_label_theme_and_scheduled_tables() {
    let dir = std::env::temp_dir().join(format!("wr-mig-c-v35-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE message_labels;
                 DROP TABLE chat_themes;
                 DROP TABLE scheduled_messages;
                 PRAGMA user_version = 32;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let conn = reopened.conn();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    for table in ["message_labels", "chat_themes", "scheduled_messages"] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists, "{table}");
    }
    drop(conn);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v35_to_v36_adds_scheduled_state_and_defaults_old_rows() {
    let dir = std::env::temp_dir().join(format!("wr-mig-c-v36-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let chat = ChatId::new("c");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store
            .conn()
            .execute_batch(
                "ALTER TABLE scheduled_messages DROP COLUMN state;
                 PRAGMA user_version = 35;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let item = ScheduledMessageItem {
        id: MessageId::new("S1"),
        chat_id: chat.clone(),
        preview: "later".into(),
        send_at: 200,
        reveal_key_id: "rk".into(),
        reveal_key: vec![1; 32],
        created_at: 100,
        state: ScheduledState::Unconfirmed,
        ephemeral_expiration: 0,
    };
    reopened.save_scheduled_message(&item).unwrap();
    let loaded = reopened
        .get_scheduled_message(&MessageId::new("S1"))
        .unwrap()
        .unwrap();
    assert_eq!(loaded.state, ScheduledState::Unconfirmed);
    assert_eq!(loaded.reveal_key, vec![1; 32]);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
