use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;

use super::super::backup;
use super::super::test_support::*;
use super::steps_v47::migrate_v46_to_v47;
use crate::domain::*;
use crate::storage::{AccountOwner, IncomingScheduledEnvelope};

#[test]
fn migrate_v46_to_v47_creates_tombstones_table_idempotently_and_matches_fresh_schema() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v47-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fresh_path = dir.join("fresh.db");
    let old_path = dir.join("old.db");
    let _ = SqliteChatStore::open(&fresh_path).unwrap();
    {
        let old = SqliteChatStore::open(&old_path).unwrap();
        old.upsert_chat(&chat("c", 10)).unwrap();
        old.set_account_owner(&AccountOwner {
            pn: Some("1555@s.whatsapp.net".into()),
            lid: Some("100@lid".into()),
        })
        .unwrap();
        old.conn()
            .execute_batch(
                "DROP TABLE deleted_message_tombstones;
                 PRAGMA user_version = 46;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&old_path).unwrap();
    {
        let mut conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let has_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'deleted_message_tombstones')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_table);
        let tx = conn.transaction().unwrap();
        migrate_v46_to_v47(&tx).unwrap();
        tx.commit().unwrap();
    }
    drop(reopened);

    let cols = |p: &Path| -> Vec<String> {
        let conn = Connection::open(p).unwrap();
        let mut stmt = conn
            .prepare("PRAGMA table_info(deleted_message_tombstones)")
            .unwrap();
        stmt.query_map([], |r| {
            Ok(format!(
                "{}|{}|{}|{:?}|{}",
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    assert_eq!(cols(&fresh_path), cols(&old_path));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn deleted_message_tombstones_lifecycle_merge_delete_chat_and_wipe() {
    let store = store();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("1555@s.whatsapp.net");
    let other = ChatId::new("other@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store.upsert_chat(&chat(&other.0, 10)).unwrap();

    let mut m_lid = text("m-lid", 10, "lid only");
    m_lid.chat_id = lid.clone();
    let mut m_shared_lid = text("m-shared", 11, "shared lid");
    m_shared_lid.chat_id = lid.clone();
    let mut m_shared_pn = text("m-shared", 11, "shared pn");
    m_shared_pn.chat_id = pn.clone();
    let mut m_other = text("m-other", 12, "other");
    m_other.chat_id = other.clone();
    store
        .upsert_messages(&[m_lid, m_shared_lid, m_shared_pn, m_other])
        .unwrap();

    store.set_test_now(100);
    assert!(store.delete_message(&lid, &m("m-lid")).unwrap());
    assert!(!store.delete_message(&lid, &m("m-lid")).unwrap());
    assert!(store.is_message_deleted_tombstone(&lid, &m("m-lid")).unwrap());
    assert!(!store.is_message_deleted_tombstone(&pn, &m("m-lid")).unwrap());

    store.set_test_now(250);
    assert!(store.delete_message(&lid, &m("m-shared")).unwrap());
    store.set_test_now(180);
    assert!(store.delete_message(&pn, &m("m-shared")).unwrap());

    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    assert_eq!(
        store.list_unmerged_lid_pairs().unwrap(),
        vec![(lid.0.clone(), pn.0.clone())]
    );
    let _ = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(store.list_deleted_tombstones(&lid).unwrap().is_empty());
    assert_eq!(
        store.list_deleted_tombstones(&pn).unwrap(),
        HashSet::from([m("m-lid"), m("m-shared")])
    );
    let merged_ts: i64 = store
        .conn()
        .query_row(
            "SELECT deleted_at FROM deleted_message_tombstones WHERE chat_id = ?1 AND message_id = 'm-shared'",
            [&pn.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(merged_ts, 250);

    assert!(store.delete_chat(&pn).unwrap());
    assert!(store.list_deleted_tombstones(&pn).unwrap().is_empty());
    assert!(!store.is_message_deleted_tombstone(&pn, &m("m-lid")).unwrap());

    store.set_test_now(300);
    assert!(store.delete_message(&other, &m("m-other")).unwrap());
    assert!(store.is_message_deleted_tombstone(&other, &m("m-other")).unwrap());
    store.clear_account_data().unwrap();
    assert!(store.list_deleted_tombstones(&other).unwrap().is_empty());
    assert_eq!(store.test_count("deleted_message_tombstones"), 0);
}

#[test]
fn list_unmerged_lid_pairs_detects_orphan_tombstone_only_lid_chat() {
    let store = store();
    let lid = ChatId::new("200@lid");
    let pn = ChatId::new("1666@s.whatsapp.net");
    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    assert!(store.list_unmerged_lid_pairs().unwrap().is_empty());
    store
        .conn()
        .execute(
            "INSERT INTO deleted_message_tombstones (chat_id, message_id, deleted_at) VALUES (?1, 'orphan', 50)",
            [&lid.0],
        )
        .unwrap();
    assert_eq!(
        store.list_unmerged_lid_pairs().unwrap(),
        vec![(lid.0.clone(), pn.0.clone())]
    );
    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_none());
    assert!(store.list_deleted_tombstones(&lid).unwrap().is_empty());
    assert!(store.is_message_deleted_tombstone(&pn, &m("orphan")).unwrap());
}

#[test]
fn update_body_at_rejects_deleted_messages_without_overwriting() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 10)).unwrap();
    store.upsert_message(&text("d1", 10, "original")).unwrap();
    assert!(store.mark_deleted(&cid, &m("d1")).unwrap());
    assert!(!store.update_body_at(&cid, &m("d1"), "overwritten", 200).unwrap());
    assert!(!store.update_body_at(&cid, &m("d1"), "overwritten", 0).unwrap());
    let saved = store.get_message(&cid, &m("d1")).unwrap().unwrap();
    assert!(saved.deleted);
    assert!(!saved.edited);
    assert_eq!(saved.kind, MessageKind::Text("original".into()));
    assert_eq!(store.get_message_edited_at(&cid, &m("d1")).unwrap(), Some(0));

    store.upsert_message(&text("d2", 11, "retained")).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET deleted = 1 WHERE chat_id = ?1 AND id = 'd2'",
            [&cid.0],
        )
        .unwrap();
    assert!(!store.update_body_at(&cid, &m("d2"), "tampered", 300).unwrap());
    let d2 = store.get_message(&cid, &m("d2")).unwrap().unwrap();
    assert_eq!(d2.kind, MessageKind::Text("retained".into()));
    assert!(!d2.edited);
}

#[test]
fn backup_scrub_cleans_orphaned_community_comments_and_refreshes_pre_v38_preview() {
    let dir = std::env::temp_dir().join(format!("wr-backup-v47-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let gid = ChatId::new("g@g.us");
    store.upsert_chat(&chat("g@g.us", 30)).unwrap();
    let mut keep = text("p-keep", 10, "kept parent");
    keep.chat_id = gid.clone();
    let mut vo = text("p-vo", 20, "secret vo parent");
    vo.chat_id = gid.clone();
    vo.view_once = true;
    let mut eph = text("p-eph", 30, "secret eph parent");
    eph.chat_id = gid.clone();
    eph.ephemeral_expiration = 3600;
    store.upsert_messages(&[keep, vo, eph]).unwrap();
    for parent in ["p-keep", "p-vo", "p-eph"] {
        store
            .upsert_community_comment(&CommentItem {
                id: m(&format!("c-{parent}")),
                chat_id: gid.clone(),
                parent_message_id: m(parent),
                sender_id: UserId::new("u"),
                sender_name: "Ana".into(),
                outgoing: false,
                timestamp: 35,
                text: "comment".into(),
                ephemeral_expiration: 0,
                ephemeral_start: 0,
            })
            .unwrap();
    }
    let info = store
        .create_backup(DatabaseBackupKind::Manual, 1_000)
        .unwrap()
        .unwrap();
    let copy = Connection::open(&info.path).unwrap();
    let comments: Vec<String> = copy
        .prepare("SELECT parent_message_id FROM community_comments ORDER BY parent_message_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(comments, vec!["p-keep".to_owned()]);
    drop(copy);
    drop(store);

    let pre_v38_db = dir.join("pre_v38.db");
    {
        let conn = Connection::open(&pre_v38_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (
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
                 archived              INTEGER NOT NULL
             );
             CREATE TABLE messages (
                 row_id               INTEGER PRIMARY KEY,
                 chat_id              TEXT NOT NULL,
                 id                   TEXT NOT NULL,
                 timestamp            INTEGER NOT NULL,
                 sender_id            TEXT NOT NULL,
                 sender_name          TEXT NOT NULL,
                 outgoing             INTEGER NOT NULL,
                 kind_json            TEXT NOT NULL,
                 receipt              TEXT NOT NULL,
                 edited               INTEGER NOT NULL,
                 deleted              INTEGER NOT NULL,
                 starred              INTEGER NOT NULL,
                 ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
                 UNIQUE (chat_id, id)
             );
             INSERT INTO chats VALUES ('c1', '\"Direct\"', 'Ana', NULL, 'A', 'ephemeral secret', 200, 0, NULL, 0, 0, NULL, 0);
             INSERT INTO messages VALUES (1, 'c1', 'm-keep', 120, 'u1', 'Ana', 0, '{\"Text\":\"oldest kept\"}', '\"Read\"', 0, 0, 0, 0);
             INSERT INTO messages VALUES (2, 'c1', 'm-eph', 200, 'u1', 'Ana', 0, '{\"Text\":\"ephemeral secret\"}', '\"Read\"', 0, 0, 0, 3600);
             PRAGMA user_version = 37;",
        )
        .unwrap();
        let pre_info =
            backup::create_kind(&conn, &pre_v38_db, DatabaseBackupKind::Manual, 2_000).unwrap();
        let pre_copy = Connection::open(&pre_info.path).unwrap();
        let (preview, ts): (String, i64) = pre_copy
            .query_row(
                "SELECT last_message_preview, last_message_ts FROM chats WHERE id = 'c1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(preview, "oldest kept");
        assert_eq!(ts, 120);
        let remaining: i64 = pre_copy
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn memstore_mirrors_tombstones_scheduled_guard_and_deleted_update_body_at() {
    let mem = crate::whatsapp::test_support::MemStore::from_default();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("1555@s.whatsapp.net");
    mem.upsert_chat(&chat(&lid.0, 10)).unwrap();
    mem.upsert_chat(&chat(&pn.0, 10)).unwrap();
    let mut item = text("m1", 10, "hi");
    item.chat_id = lid.clone();
    mem.upsert_message(&item).unwrap();
    assert!(mem.delete_message(&lid, &m("m1")).unwrap());
    assert!(mem.is_message_deleted_tombstone(&lid, &m("m1")).unwrap());
    let _ = mem.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(mem.list_deleted_tombstones(&lid).unwrap().is_empty());
    assert_eq!(
        mem.list_deleted_tombstones(&pn).unwrap(),
        HashSet::from([m("m1")])
    );
    assert!(mem.delete_chat(&pn).unwrap());
    assert!(mem.list_deleted_tombstones(&pn).unwrap().is_empty());

    let mut del_msg = text("d1", 10, "gone");
    del_msg.chat_id = pn.clone();
    del_msg.deleted = true;
    mem.upsert_message(&del_msg).unwrap();
    assert!(!mem.update_body_at(&pn, &m("d1"), "edited", 50).unwrap());

    let ana = IncomingScheduledEnvelope {
        reveal_key_id: "rk".into(),
        chat_id: pn.clone(),
        message_id: m("s1"),
        sender_id: UserId::new("ana"),
        sender_name: "Ana".into(),
        wire_sender: None,
        outgoing: false,
        timestamp: 10,
        scheduled_at: 20,
        raw_proto: vec![1],
        created_at: 11,
        ephemeral_expiration: 0,
    };
    mem.save_incoming_scheduled_envelope(&ana).unwrap();
    let bob = IncomingScheduledEnvelope {
        sender_id: UserId::new("bob"),
        raw_proto: vec![2],
        ..ana.clone()
    };
    mem.save_incoming_scheduled_envelope(&bob).unwrap();
    assert_eq!(mem.get_incoming_scheduled_envelope("rk").unwrap(), Some(ana));
    mem.clear_account_data().unwrap();
    assert!(mem.list_deleted_tombstones(&pn).unwrap().is_empty());
}
