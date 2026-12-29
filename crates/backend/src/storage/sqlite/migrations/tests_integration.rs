use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use rusqlite::Connection;

use super::super::test_support::*;
use crate::domain::*;
use crate::storage::{
    PendingMutation, PendingMutationKind, StagedHistoryKey, StagedHistoryMeta,
};

fn temp_db(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("wr-integration-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (dir.clone(), dir.join("app.db"))
}

fn downgrade_to_v23(store: &SqliteChatStore) {
    store
        .conn()
        .execute_batch(
            "DROP INDEX chats_extras;
             DROP INDEX messages_page;
             DROP INDEX messages_active_ts;
             DROP INDEX messages_starred;
             DROP INDEX messages_global_media_ts;
             DROP INDEX messages_global_media_size;
             DROP INDEX messages_expiry_due;
             DROP INDEX messages_media_local_path;
             DROP INDEX messages_media_thumbnail_path;
             DROP INDEX messages_link_preview_thumbnail;
             DROP INDEX messages_sender;
             DROP INDEX message_reactions_sender;
             DROP INDEX message_receipts_user;
             DROP TABLE status_viewers;
             DROP TABLE pending_file_deletes;
             DROP TABLE quick_replies;
             DROP TABLE drafts;
             DROP TABLE message_labels;
             DROP TABLE chat_themes;
             DROP TABLE scheduled_messages;
             DROP TABLE message_seq;
             DROP TABLE account_meta;
             DROP TABLE chat_history_cutoffs;
             DROP TABLE favorite_chats;
             DROP TABLE deferred_chat_flags;
             DROP TABLE contact_disappearing_defaults;
             DROP TABLE incoming_scheduled_envelopes;
             DROP TABLE pending_scheduled_reveals;
             DROP TABLE pending_read_receipts;
             DROP TABLE pending_unread_marks;
             DROP TABLE community_comments;
             DROP TABLE offline_queue;
             DROP TABLE deleted_message_tombstones;
DROP TABLE expired_message_tombstones;
             ALTER TABLE chats DROP COLUMN notify_for_json;
             ALTER TABLE chats DROP COLUMN pinned_messages_json;
             ALTER TABLE chats DROP COLUMN marked_unread;
             ALTER TABLE messages DROP COLUMN ephemeral_start;
             ALTER TABLE messages DROP COLUMN seq;
             ALTER TABLE messages DROP COLUMN edited_at;
             ALTER TABLE message_reactions DROP COLUMN timestamp;
             ALTER TABLE pending_mutations DROP COLUMN created_at;
             ALTER TABLE status_items DROP COLUMN audience_json;
             PRAGMA user_version = 23;",
        )
        .unwrap();
}

fn seed_v23_rows(store: &SqliteChatStore) {
    let chat_id = ChatId::new("c");
    let mut saved_chat = chat("c", 10);
    saved_chat.label_ids = vec!["l1".into()];
    store.upsert_chat(&saved_chat).unwrap();
    let mut pinned = chat("pin", 20);
    pinned.pinned_message_id = Some(MessageId::new("legacy-pin"));
    pinned.pinned_until = Some(500);
    store.upsert_chat(&pinned).unwrap();
    let label = ChatLabel {
        id: "l1".into(),
        name: "Work".into(),
        color: 3,
        order_index: 1,
    };
    store.upsert_label(&label).unwrap();
    store.set_chat_label(&chat_id, "l1", true).unwrap();

    let mut item = text("m1", 10, "hello v23");
    item.chat_id = chat_id.clone();
    item.ephemeral_expiration = 60;
    item.kept = true;
    store.upsert_message(&item).unwrap();
    store
        .set_reaction(&chat_id, &MessageId::new("m1"), &reaction("u", "ok"))
        .unwrap();
    store
        .set_message_secret(&chat_id, &MessageId::new("m1"), &[7u8; 32])
        .unwrap();
    store
        .record_message_receipt(
            &chat_id,
            &MessageId::new("m1"),
            &UserId::new("u"),
            ReceiptState::Read,
            false,
            12,
        )
        .unwrap();

    store
        .upsert_contact(&ContactInfo {
            id: UserId::new("u"),
            name: Some("Ana".into()),
            push_name: None,
            phone: Some("15550001111".into()),
            about: None,
            avatar_path: None,
            username: None,
        })
        .unwrap();
    store
        .upsert_group(&GroupInfo {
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
    store
        .save_settings(&AppSettings {
            theme: ThemePreference::Dark,
            ..AppSettings::default()
        })
        .unwrap();
    store
        .upsert_lid_pn("100000000000001@lid", "15550001111@s.whatsapp.net")
        .unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: chat_id.clone(),
            target_id: MessageId::new("m1"),
            author_id: UserId::new("u"),
            from_me: false,
            timestamp: 11,
            kind: PendingMutationKind::ReadSelf,
        })
        .unwrap();
    store
        .stage_history_chunk(
            &StagedHistoryKey {
                chat: "c".into(),
                sender: "u".into(),
                id: "chunk1".into(),
            },
            &StagedHistoryMeta::default(),
            b"compressed",
            12,
        )
        .unwrap();
    let mut status = status_item(
        "s1",
        "15550001111@s.whatsapp.net",
        100,
        StatusContent::Text {
            text: "status".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
    );
    status.outgoing = true;
    store.upsert_status(&status, Some(b"raw-status")).unwrap();
    store
        .set_status_muted(&UserId::new("15550002222@s.whatsapp.net"), true)
        .unwrap();
    store
        .upsert_call_log(&call_record("call1", "15550001111@s.whatsapp.net", 100))
        .unwrap();
}

fn table_counts(conn: &Connection) -> BTreeMap<String, i64> {
    let names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM \"{name}\""), [], |row| {
                    row.get(0)
                })
                .unwrap();
            (name, count)
        })
        .collect()
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
    .unwrap()
}

fn normalize_sql(sql: &str) -> String {
    let normalized = sql
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("IF NOT EXISTS ", "")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" ,", ",");
    if let Some(rest) = normalized.strip_prefix("CREATE TABLE \"")
        && let Some((name, tail)) = rest.split_once('"')
    {
        return format!("CREATE TABLE {name}{tail}");
    }
    normalized
}

#[derive(Debug, PartialEq, Eq)]
struct SchemaSnapshot {
    objects: BTreeMap<(String, String, String), String>,
    columns: BTreeMap<String, BTreeSet<String>>,
}

fn schema_snapshot(conn: &Connection) -> SchemaSnapshot {
    let mut objects = BTreeMap::new();
    let mut tables = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master
                 WHERE name NOT LIKE 'sqlite_%'
                 ORDER BY type, name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (kind, name, table, sql) = row.unwrap();
            if kind == "table" {
                tables.push(name.clone());
            }
            objects.insert((kind, name, table), normalize_sql(&sql));
        }
    }
    let mut columns = BTreeMap::new();
    for table in tables {
        let mut info = conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))
            .unwrap();
        let entries = info
            .query_map([], |row| {
                let name: String = row.get(1)?;
                let kind: String = row.get(2)?;
                let notnull: i64 = row.get(3)?;
                let default: Option<String> = row.get(4)?;
                let pk: i64 = row.get(5)?;
                Ok(format!("{name}|{kind}|{notnull}|{default:?}|{pk}"))
            })
            .unwrap()
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .unwrap();
        columns.insert(table, entries);
    }
    SchemaSnapshot { objects, columns }
}

#[test]
fn v23_database_with_rows_migrates_to_v36_and_keeps_all_rows() {
    let (dir, path) = temp_db("migrate-rows");
    let v23_counts = {
        let store = SqliteChatStore::open(&path).unwrap();
        seed_v23_rows(&store);
        downgrade_to_v23(&store);
        let version: u32 = store
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 23);
        let counts = table_counts(&store.conn());
        assert!(counts.get("chats").is_some_and(|count| *count >= 2));
        drop(store);
        counts
    };

    let store = SqliteChatStore::open(&path).unwrap();
    let conn = store.conn();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let migrated_counts = table_counts(&conn);
    for (table, count) in &v23_counts {
        assert_eq!(
            migrated_counts.get(table),
            Some(count),
            "table {table} lost rows"
        );
    }
    for added in [
        "status_viewers",
        "pending_file_deletes",
        "quick_replies",
        "drafts",
        "message_labels",
        "chat_themes",
        "scheduled_messages",
        "offline_queue",
    ] {
        assert!(table_exists(&conn, added), "missing table {added}");
        assert_eq!(migrated_counts.get(added), Some(&0));
    }
    drop(conn);

    let saved = store.get_chat(&ChatId::new("c")).unwrap().unwrap();
    assert_eq!(saved.notify_for, ChatNotify::All);
    assert!(saved.pinned_messages.is_empty());
    assert_eq!(saved.label_ids, vec!["l1"]);
    let pinned = store.get_chat(&ChatId::new("pin")).unwrap().unwrap();
    assert_eq!(
        pinned.pinned_messages,
        vec![ChatPin {
            message_id: MessageId::new("legacy-pin"),
            pinned_at: 0,
            pinned_until: Some(500),
        }]
    );
    let message = store
        .get_message(&ChatId::new("c"), &MessageId::new("m1"))
        .unwrap()
        .unwrap();
    assert_eq!(message.ephemeral_expiration, 60);
    assert_eq!(message.ephemeral_start, 0);
    assert_eq!(store.search_messages("hello", None, 10).unwrap().len(), 1);
    assert_eq!(store.list_contacts().unwrap().len(), 1);
    assert_eq!(
        store.get_group(&ChatId::new("g")).unwrap().unwrap().subject,
        "Team"
    );
    assert_eq!(store.load_settings().unwrap().theme, ThemePreference::Dark);
    assert_eq!(store.list_active_statuses(0).unwrap().len(), 1);
    assert!(store.list_active_statuses(0).unwrap()[0].audience.is_none());
    assert_eq!(store.list_call_logs(10).unwrap().len(), 1);
    assert_eq!(store.list_labels().unwrap().len(), 1);
    for table in ["message_reactions", "message_receipts", "message_secrets"] {
        assert_eq!(store.test_count(table), 1, "table {table}");
    }
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn new_database_schema_matches_migrated_v23_schema() {
    let (new_dir, new_path) = temp_db("schema-new");
    {
        SqliteChatStore::open(&new_path).unwrap();
    }
    let (old_dir, old_path) = temp_db("schema-migrated");
    {
        let store = SqliteChatStore::open(&old_path).unwrap();
        seed_v23_rows(&store);
        downgrade_to_v23(&store);
    }
    {
        SqliteChatStore::open(&old_path).unwrap();
    }
    let new_schema = schema_snapshot(&Connection::open(&new_path).unwrap());
    let migrated_schema = schema_snapshot(&Connection::open(&old_path).unwrap());
    assert_eq!(new_schema, migrated_schema);
    std::fs::remove_dir_all(&new_dir).unwrap();
    std::fs::remove_dir_all(&old_dir).unwrap();
}

#[test]
fn reopening_migrated_database_changes_nothing() {
    let (dir, path) = temp_db("reopen");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        seed_v23_rows(&store);
        downgrade_to_v23(&store);
    }
    let (first_schema, first_counts, first_version) = {
        let store = SqliteChatStore::open(&path).unwrap();
        let conn = store.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        (schema_snapshot(&conn), table_counts(&conn), version)
    };
    let (second_schema, second_counts, second_version) = {
        let store = SqliteChatStore::open(&path).unwrap();
        let conn = store.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        (schema_snapshot(&conn), table_counts(&conn), version)
    };
    assert_eq!(first_schema, second_schema);
    assert_eq!(first_counts, second_counts);
    assert_eq!(first_version, second_version);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_v37_to_v38_backfills_seq_reversing_history_runs_and_matches_new_schema() {
    let (new_dir, new_path) = temp_db("schema-new-v38");
    {
        SqliteChatStore::open(&new_path).unwrap();
    }
    let (old_dir, old_path) = temp_db("migrate-v37-seq");
    {
        let store = SqliteChatStore::open(&old_path).unwrap();
        for id in ["h-new", "h-2", "h-mid", "h-4", "h-old"] {
            let mut item = text(id, 100, id);
            item.chat_id = ChatId::new("hist");
            item.outgoing = false;
            store.upsert_message(&item).unwrap();
        }
        let mut later = text("h-later", 200, "later");
        later.chat_id = ChatId::new("hist");
        later.outgoing = false;
        store.upsert_message(&later).unwrap();
        for id in ["l1", "l2", "l3"] {
            let mut item = text(id, 100, id);
            item.chat_id = ChatId::new("live");
            item.outgoing = false;
            store.upsert_message(&item).unwrap();
        }
        let mut solo = text("solo", 50, "solo");
        solo.chat_id = ChatId::new("solo");
        solo.outgoing = false;
        store.upsert_message(&solo).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_page;
                 DROP INDEX messages_active_ts;
                 DROP INDEX messages_starred;
                 DROP INDEX messages_global_media_ts;
                 DROP INDEX messages_global_media_size;
                 DROP INDEX messages_sender;
                 DROP INDEX message_reactions_sender;
                 DROP INDEX message_receipts_user;
                 DROP TABLE message_seq;
                 DROP TABLE account_meta;
                 DROP TABLE chat_history_cutoffs;
                 DROP TABLE favorite_chats;
                 DROP TABLE deferred_chat_flags;
                 DROP TABLE contact_disappearing_defaults;
                 DROP TABLE incoming_scheduled_envelopes;
                 DROP TABLE pending_scheduled_reveals;
                 DROP TABLE pending_read_receipts;
                 DROP TABLE pending_unread_marks;
                 DROP TABLE community_comments;
                 DROP TABLE offline_queue;
                 DROP TABLE deleted_message_tombstones;
DROP TABLE expired_message_tombstones;
                 ALTER TABLE chats DROP COLUMN marked_unread;
                 ALTER TABLE messages DROP COLUMN seq;
                 ALTER TABLE messages DROP COLUMN edited_at;
                 ALTER TABLE message_reactions DROP COLUMN timestamp;
                 ALTER TABLE pending_mutations DROP COLUMN created_at;
                 PRAGMA user_version = 37;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&old_path).unwrap();
    let row_ids: Vec<i64> = reopened
        .conn()
        .prepare("SELECT row_id FROM messages ORDER BY row_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(row_ids, (1..=10).collect::<Vec<_>>());
    let hist = reopened
        .list_messages(&ChatId::new("hist"), None, 10)
        .unwrap();
    assert_eq!(
        ids(&hist),
        ["h-old", "h-4", "h-mid", "h-2", "h-new", "h-later"]
    );
    assert_eq!(
        hist.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    let live = reopened
        .list_messages(&ChatId::new("live"), None, 10)
        .unwrap();
    assert_eq!(ids(&live), ["l1", "l2", "l3"]);
    assert_eq!(live.iter().map(|m| m.seq).collect::<Vec<_>>(), [7, 8, 9]);
    let solo = reopened
        .list_messages(&ChatId::new("solo"), None, 1)
        .unwrap();
    assert_eq!(solo[0].seq, 10);
    let mut fresh = text("h-fresh", 100, "fresh");
    fresh.chat_id = ChatId::new("hist");
    fresh.outgoing = false;
    reopened.upsert_message(&fresh).unwrap();
    assert_eq!(
        reopened
            .get_message(&ChatId::new("hist"), &MessageId::new("h-fresh"))
            .unwrap()
            .unwrap()
            .seq,
        11
    );
    assert_eq!(
        reopened
            .search_messages("h-old", None, 10)
            .unwrap()
            .len(),
        1
    );
    drop(reopened);
    let new_schema = schema_snapshot(&Connection::open(&new_path).unwrap());
    let migrated_schema = schema_snapshot(&Connection::open(&old_path).unwrap());
    assert_eq!(new_schema, migrated_schema);
    std::fs::remove_dir_all(&new_dir).unwrap();
    std::fs::remove_dir_all(&old_dir).unwrap();
}
