use super::super::test_support::*;
use crate::domain::*;
#[test]
fn migrate_v10_to_v11_adds_starred_index() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v11-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        let mut item = text("starred", 10, "keep me");
        item.chat_id = ChatId::new("c");
        item.starred = true;
        store.upsert_message(&item).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_starred;
                 PRAGMA user_version = 10;",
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
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'index' AND name = 'messages_starred')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists);
        let plan: Vec<String> = conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT id FROM messages
                 WHERE starred = 1 AND deleted = 0
                 ORDER BY timestamp DESC, id DESC LIMIT 10",
            )
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("messages_starred")),
            "{plan:?}"
        );
    }
    let cid = ChatId::new("c");
    let found = reopened.list_starred_messages(Some(&cid), 10).unwrap();
    assert_eq!(ids(&found), ["starred"]);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v13_to_v14_adds_message_receipts_and_preserves_messages() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v14-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("old", 9, "hello")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE message_receipts;
                 PRAGMA user_version = 13;",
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
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'message_receipts')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists);
    }
    let message = reopened
        .get_message(&c(), &m("old"))
        .unwrap()
        .expect("existing message preserved");
    assert_eq!(message.kind, MessageKind::Text("hello".into()));
    let user = UserId::new("ana@s.whatsapp.net");
    assert!(
        reopened
            .record_message_receipt(&c(), &m("old"), &user, ReceiptState::Delivered, false, 123,)
            .unwrap()
    );
    let receipts = reopened.list_message_receipts(&c(), &m("old")).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].user_id, user);
    assert_eq!(receipts[0].delivered_at, Some(123));
    assert_eq!(receipts[0].read_at, None);
    assert_eq!(receipts[0].played_at, None);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v12_to_v13_adds_chat_and_message_meta() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v13-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("old", 9, "hello")).unwrap();
        store
            .conn()
            .execute_batch(
                "ALTER TABLE chats DROP COLUMN ephemeral_expiration;
                 ALTER TABLE chats DROP COLUMN pinned_message_id;
                 ALTER TABLE chats DROP COLUMN pinned_until;
                 ALTER TABLE messages DROP COLUMN view_once;
                 ALTER TABLE messages DROP COLUMN view_once_opened;
                 ALTER TABLE messages DROP COLUMN kept;
                 ALTER TABLE messages DROP COLUMN ephemeral_expiration;
                 ALTER TABLE messages DROP COLUMN link_preview_json;
                 PRAGMA user_version = 12;",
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
    }
    let cid = ChatId::new("c");
    let summary = reopened.get_chat(&cid).unwrap().unwrap();
    assert_eq!(summary.ephemeral_expiration, 0);
    assert_eq!(summary.pinned_message_id, None);
    assert_eq!(summary.pinned_until, None);
    let old = reopened
        .get_message(&cid, &MessageId::new("old"))
        .unwrap()
        .unwrap();
    assert!(!old.view_once);
    assert!(!old.view_once_opened);
    assert!(!old.kept);
    assert_eq!(old.ephemeral_expiration, 0);
    assert_eq!(old.link_preview, None);

    assert!(reopened.set_chat_ephemeral(&cid, 86_400).unwrap());
    assert!(
        reopened
            .set_chat_pinned_message(&cid, Some(&MessageId::new("old")), Some(500))
            .unwrap()
    );
    assert!(
        reopened
            .set_message_kept(&cid, &MessageId::new("old"), true)
            .unwrap()
    );
    assert!(
        reopened
            .mark_view_once_opened(&cid, &MessageId::new("old"))
            .unwrap()
    );
    let updated = reopened.get_chat(&cid).unwrap().unwrap();
    assert_eq!(updated.ephemeral_expiration, 86_400);
    assert_eq!(updated.pinned_message_id, Some(MessageId::new("old")));
    assert_eq!(updated.pinned_until, Some(500));
    let updated_message = reopened
        .get_message(&cid, &MessageId::new("old"))
        .unwrap()
        .unwrap();
    assert!(updated_message.kept);
    assert!(updated_message.view_once_opened);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v11_to_v12_creates_message_secrets_and_preserves_messages() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v12-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("m1", 10, "keep me")).unwrap();
        let conn = store.conn();
        conn.execute_batch(
            "DROP TABLE message_secrets;
             PRAGMA user_version = 11;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(
        reopened.get_message(&c(), &m("m1")).unwrap().unwrap().kind,
        MessageKind::Text("keep me".into())
    );
    let secret = vec![7u8; 32];
    assert!(
        reopened
            .set_message_secret(&c(), &m("m1"), &secret)
            .unwrap()
    );
    assert_eq!(
        reopened.get_message_secret(&c(), &m("m1")).unwrap(),
        Some(secret)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v14_to_v15_adds_favorites_labels_and_lock() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v15-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("old", 9, "hello")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE chat_labels;
                 DROP TABLE labels;
                 CREATE TABLE chats_v14 (
                     id                    TEXT PRIMARY KEY NOT NULL,
                     kind                  TEXT NOT NULL,
                     title                 TEXT NOT NULL,
                     avatar_path           TEXT,
                     initials              TEXT NOT NULL,
                     last_message_preview  TEXT NOT NULL,
                     last_message_ts       INTEGER NOT NULL,
                     last_message_outgoing INTEGER NOT NULL,
                     last_receipt          TEXT,
                     unread_count          INTEGER NOT NULL,
                     pinned                INTEGER NOT NULL,
                     muted_until           INTEGER,
                     archived              INTEGER NOT NULL,
                     last_sender           TEXT,
                     last_media            TEXT,
                     ephemeral_expiration  INTEGER NOT NULL DEFAULT 0,
                     pinned_message_id     TEXT,
                     pinned_until          INTEGER
                 );
                 INSERT INTO chats_v14
                     (id, kind, title, avatar_path, initials, last_message_preview,
                      last_message_ts, last_message_outgoing, last_receipt, unread_count,
                      pinned, muted_until, archived, last_sender, last_media,
                      ephemeral_expiration, pinned_message_id, pinned_until)
                 SELECT id, kind, title, avatar_path, initials, last_message_preview,
                        last_message_ts, last_message_outgoing, last_receipt, unread_count,
                        pinned, muted_until, archived, last_sender, last_media,
                        ephemeral_expiration, pinned_message_id, pinned_until
                 FROM chats;
                 DROP TABLE chats;
                 ALTER TABLE chats_v14 RENAME TO chats;
                 CREATE INDEX chats_order ON chats (archived, pinned DESC, last_message_ts DESC, id);
                 PRAGMA user_version = 14;",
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
        for column in ["is_favorite", "is_locked"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
                    [column],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{column}");
        }
        for table in ["labels", "chat_labels"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'table' AND name = ?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{table}");
        }
        let index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'index' AND name = 'chat_labels_by_label')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index);
    }
    let saved = reopened.get_chat(&c()).unwrap().unwrap();
    assert!(!saved.favorite);
    assert!(!saved.locked);
    assert!(saved.label_ids.is_empty());
    assert_eq!(
        reopened.get_message(&c(), &m("old")).unwrap().unwrap().kind,
        MessageKind::Text("hello".into())
    );
    assert!(reopened.set_chat_favorite(&c(), true).unwrap());
    assert!(reopened.set_chat_locked(&c(), true).unwrap());
    reopened
        .upsert_label(&ChatLabel {
            id: "work".into(),
            name: "Work".into(),
            color: 3,
            order_index: 1,
        })
        .unwrap();
    reopened.set_chat_label(&c(), "work", true).unwrap();
    let saved = reopened.get_chat(&c()).unwrap().unwrap();
    assert!(saved.favorite && saved.locked);
    assert_eq!(saved.label_ids, vec!["work".to_owned()]);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v16_to_v17_adds_call_logs() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v17-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("old", 9, "hello")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX call_logs_started_at;
                 DROP TABLE call_logs;
                 PRAGMA user_version = 16;",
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
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'call_logs')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists);
        let index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'index' AND name = 'call_logs_started_at')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index);
    }
    assert!(reopened.get_chat(&ChatId::new("c")).unwrap().is_some());
    assert_eq!(
        reopened
            .get_message(&ChatId::new("c"), &MessageId::new("old"))
            .unwrap()
            .unwrap()
            .kind,
        MessageKind::Text("hello".into())
    );
    let record = call_record("call-1", "ana@s.whatsapp.net", 1_700_000_000);
    reopened.upsert_call_log(&record).unwrap();
    assert_eq!(reopened.list_call_logs(10).unwrap(), vec![record]);
    reopened.clear_account_data().unwrap();
    assert_eq!(count(&reopened, "call_logs"), 0);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v15_to_v16_adds_status_tables() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v16-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("old", 9, "hello")).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP TABLE status_items;
                 DROP TABLE status_mutes;
                 PRAGMA user_version = 15;",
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
        for table in ["status_items", "status_mutes"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'table' AND name = ?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{table}");
        }
        let index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'index' AND name = 'status_items_author_ts')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index);
    }
    assert!(reopened.get_chat(&ChatId::new("c")).unwrap().is_some());
    assert_eq!(
        reopened
            .get_message(&ChatId::new("c"), &MessageId::new("old"))
            .unwrap()
            .unwrap()
            .kind,
        MessageKind::Text("hello".into())
    );
    let item = status_item(
        "s1",
        "15550001111@s.whatsapp.net",
        1_700_000_000,
        StatusContent::Text {
            text: "hello".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
    );
    reopened.upsert_status(&item, Some(&[1, 2, 3])).unwrap();
    assert_eq!(reopened.list_active_statuses(0).unwrap().len(), 1);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v17_to_v18_repairs_stale_unread_after_outgoing_and_keeps_real_unread() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v18-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let stale = ChatId::new("stale");
    let newer = ChatId::new("newer");
    let incoming_last = ChatId::new("incoming_last");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut stale_chat = chat("stale", 200);
        stale_chat.unread_count = 2;
        store.upsert_chat(&stale_chat).unwrap();
        for (id, ts, outgoing, receipt) in [
            ("s1", 100, false, ReceiptState::Pending),
            ("s2", 150, false, ReceiptState::Delivered),
            ("s3", 200, true, ReceiptState::Sent),
        ] {
            let mut item = text(id, ts, id);
            item.chat_id = stale.clone();
            item.outgoing = outgoing;
            item.receipt = receipt;
            store.upsert_message(&item).unwrap();
        }

        let mut newer_chat = chat("newer", 200);
        newer_chat.unread_count = 1;
        store.upsert_chat(&newer_chat).unwrap();
        for (id, ts, outgoing, receipt) in [
            ("n1", 150, false, ReceiptState::Pending),
            ("n2", 200, true, ReceiptState::Sent),
            ("n3", 250, false, ReceiptState::Pending),
        ] {
            let mut item = text(id, ts, id);
            item.chat_id = newer.clone();
            item.outgoing = outgoing;
            item.receipt = receipt;
            store.upsert_message(&item).unwrap();
        }

        let mut last_chat = chat("incoming_last", 300);
        last_chat.last_message_outgoing = false;
        last_chat.last_receipt = None;
        last_chat.unread_count = 1;
        store.upsert_chat(&last_chat).unwrap();
        for (id, ts) in [("i1", 100), ("i2", 300)] {
            let mut item = text(id, ts, id);
            item.chat_id = incoming_last.clone();
            item.outgoing = false;
            item.receipt = ReceiptState::Pending;
            store.upsert_message(&item).unwrap();
        }

        store
            .conn()
            .execute_batch("PRAGMA user_version = 17;")
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let version: u32 = reopened
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }
    let stale_summary = reopened.get_chat(&stale).unwrap().unwrap();
    assert_eq!(stale_summary.unread_count, 0);
    for id in ["s1", "s2"] {
        let item = reopened
            .get_message(&stale, &MessageId::new(id))
            .unwrap()
            .unwrap();
        assert_eq!(item.receipt, ReceiptState::Read, "{id}");
    }
    let newer_summary = reopened.get_chat(&newer).unwrap().unwrap();
    assert_eq!(newer_summary.unread_count, 1);
    assert_eq!(
        reopened
            .get_message(&newer, &MessageId::new("n1"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Pending
    );
    assert_eq!(
        reopened
            .get_message(&newer, &MessageId::new("n3"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Pending
    );
    let last_summary = reopened.get_chat(&incoming_last).unwrap().unwrap();
    assert_eq!(last_summary.unread_count, 1);
    assert_eq!(
        reopened
            .get_message(&incoming_last, &MessageId::new("i1"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Pending
    );
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v18_to_v19_adds_media_sha256_index_and_resets_stale_failures() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v19-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store
            .upsert_messages(&[
                image("failed", "failed"),
                image("failed-local", "failed-local"),
                image("ready", "ready"),
                image("fresh", "fresh"),
            ])
            .unwrap();
        assert!(
            store
                .update_media(
                    &c(),
                    &m("failed"),
                    &MediaStatus::Failed("old failure".into()),
                    None,
                    None,
                )
                .unwrap()
        );
        assert!(
            store
                .update_media(
                    &c(),
                    &m("failed-local"),
                    &MediaStatus::Failed("still has file".into()),
                    Some(std::path::Path::new("/m/failed.jpg")),
                    None,
                )
                .unwrap()
        );
        assert!(
            store
                .update_media(
                    &c(),
                    &m("ready"),
                    &MediaStatus::Ready,
                    Some(std::path::Path::new("/m/ready.jpg")),
                    None,
                )
                .unwrap()
        );
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_media_sha256;
                 ALTER TABLE messages DROP COLUMN media_sha256;
                 PRAGMA user_version = 18;",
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
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'media_sha256')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(column);
        let index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'index' AND name = 'messages_media_sha256')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index);
    }
    let status = |id: &str| {
        reopened
            .get_message(&c(), &m(id))
            .unwrap()
            .unwrap()
            .kind
            .media()
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(status("failed"), MediaStatus::NotDownloaded);
    assert_eq!(
        status("failed-local"),
        MediaStatus::Failed("still has file".into())
    );
    assert_eq!(status("ready"), MediaStatus::Ready);
    assert_eq!(status("fresh"), MediaStatus::NotDownloaded);

    reopened
        .conn()
        .execute_batch("PRAGMA user_version = 18;")
        .unwrap();
    drop(reopened);
    let rerun = SqliteChatStore::open(&path).unwrap();
    let version: u32 = rerun
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let digest = vec![9u8; 32];
    assert!(rerun.set_media_sha256(&c(), &m("ready"), &digest).unwrap());
    let siblings = rerun
        .find_media_by_sha256(&digest, &c(), &m("fresh"), 10)
        .unwrap();
    assert_eq!(siblings.len(), 1);
    assert_eq!(siblings[0].message_id, m("ready"));
    drop(rerun);
    std::fs::remove_dir_all(&dir).unwrap();
}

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
