use std::path::PathBuf;

use super::super::test_support::*;
use crate::domain::*;
use crate::storage::{PendingMutation, PendingMutationKind};
#[test]
fn migrate_v1_to_v2_repairs_ghosts_downloads_and_pdo_timestamps() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let ghost = chat("ghost@s.whatsapp.net", 9_999);
        store.upsert_chat(&ghost).unwrap();

        let mut pinned_empty = chat("pinned@s.whatsapp.net", 8_888);
        pinned_empty.pinned = true;
        store.upsert_chat(&pinned_empty).unwrap();

        let real = chat("real@s.whatsapp.net", 9_000);
        store.upsert_chat(&real).unwrap();

        let mut original = text("m1", 1_750_000_000, "pdo original");
        original.chat_id = ChatId::new("real@s.whatsapp.net");
        original.kind = MessageKind::Image {
            media: MediaMeta {
                status: MediaStatus::Downloading(0.4),
                ..Default::default()
            },
            caption: Some("pdo original".into()),
        };
        store.upsert_message(&original).unwrap();

        let mut reply = text("m2", 1_000, "real reply");
        reply.chat_id = ChatId::new("real@s.whatsapp.net");
        reply.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("m1"),
            sender_name: "Ana".into(),
            preview: "pdo original".into(),
            thumbnail_path: None,
            remote_jid: None,
            from_me: false,
        });
        store.upsert_message(&reply).unwrap();

        store
            .conn()
            .pragma_update(None, "user_version", 1i64)
            .unwrap();
    }

    let reopened = SqliteChatStore::open(&path).unwrap();
    assert!(
        reopened
            .get_chat(&ChatId::new("ghost@s.whatsapp.net"))
            .unwrap()
            .is_none()
    );
    let pinned = reopened
        .get_chat(&ChatId::new("pinned@s.whatsapp.net"))
        .unwrap()
        .unwrap();
    assert_eq!(pinned.last_message_ts, 0);

    let m1 = reopened
        .get_message(&ChatId::new("real@s.whatsapp.net"), &MessageId::new("m1"))
        .unwrap()
        .unwrap();
    assert_eq!(m1.kind.media().unwrap().status, MediaStatus::NotDownloaded);
    assert_eq!(m1.timestamp, 999);

    let real = reopened
        .get_chat(&ChatId::new("real@s.whatsapp.net"))
        .unwrap()
        .unwrap();
    assert_eq!(real.last_message_ts, 1_000);
    assert_eq!(real.last_message_preview, "real reply");
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v3_to_v4_adds_lid_map_and_wire_sender() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 1)).unwrap();
        store.upsert_message(&text("m1", 1, "kept")).unwrap();
    }
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE messages DROP COLUMN wire_sender;
             DROP TABLE lid_pn_map;
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let kept = reopened.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert_eq!(kept.kind, MessageKind::Text("kept".into()));

    assert!(reopened.load_lid_pn_map().unwrap().is_empty());
    reopened
        .upsert_lid_pn("123@lid", "1555@s.whatsapp.net")
        .unwrap();
    reopened
        .upsert_lid_pn("123@lid", "1666@s.whatsapp.net")
        .unwrap();
    assert_eq!(
        reopened.load_lid_pn_map().unwrap(),
        vec![("123@lid".to_owned(), "1666@s.whatsapp.net".to_owned())]
    );
    assert_eq!(reopened.get_wire_sender(&c(), &m("m1")).unwrap(), None);
    assert!(reopened.set_wire_sender(&c(), &m("m1"), "123@lid").unwrap());
    assert_eq!(
        reopened.get_wire_sender(&c(), &m("m1")).unwrap(),
        Some("123@lid".to_owned())
    );
    assert!(
        !reopened
            .set_wire_sender(&c(), &m("none"), "123@lid")
            .unwrap()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v4_to_v5_creates_pending_mutations_table() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 1)).unwrap();
    }
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE pending_mutations;
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let table_exists: bool = reopened
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'pending_mutations')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(table_exists);
    let index_exists: bool = reopened
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'index' AND name = 'pending_mutations_target')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(index_exists);
    let mutation = PendingMutation {
        chat_id: c(),
        target_id: m("m1"),
        author_id: UserId::new("u"),
        from_me: false,
        timestamp: 10,
        kind: PendingMutationKind::Edit {
            body: "edited".into(),
        },
    };
    reopened.save_pending_mutation(&mutation).unwrap();
    assert_eq!(
        reopened.take_pending_mutations(&c(), &m("m1")).unwrap(),
        vec![mutation]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v5_to_v6_creates_history_sync_staging_table() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 1)).unwrap();
        store
            .conn()
            .execute_batch("DROP TABLE history_sync_staging; PRAGMA user_version = 5;")
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    for (kind, name) in [
        ("table", "history_sync_staging"),
        ("index", "history_sync_staging_pending"),
        ("index", "history_sync_staging_hash"),
    ] {
        let exists: bool = reopened
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = ?1 AND name = ?2)",
                [kind, name],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists, "{kind} {name}");
    }
    assert!(
        reopened
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v6_to_v7_adds_partial_indexes() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = image("m1", "pic");
        item.kind.media_mut().unwrap().local_path = Some("/tmp/pic.jpg".into());
        store.upsert_message(&item).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX messages_irreplaceable_media;
                 DROP INDEX messages_replies;
                 ALTER TABLE chats DROP COLUMN last_sender;
                 PRAGMA user_version = 6;",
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
        for index in ["messages_irreplaceable_media", "messages_replies"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = ?1)",
                    [index],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{index}");
        }
        let plan: Vec<String> = conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT media_local_path FROM messages
                 WHERE media_local_path IS NOT NULL AND raw_proto IS NULL",
            )
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("messages_irreplaceable_media")),
            "{plan:?}"
        );
        assert!(
            !plan.iter().any(|step| step.contains("SCAN messages")),
            "{plan:?}"
        );
    }
    assert_eq!(
        reopened.irreplaceable_media_paths().unwrap(),
        vec![PathBuf::from("/tmp/pic.jpg")]
    );
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v7_to_v8_backfills_last_sender_from_newest_message() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        for (chat_id, outgoing) in [("c", false), ("d", true)] {
            store.upsert_chat(&chat(chat_id, 5)).unwrap();
            let mut older = text(&format!("{chat_id}-old"), 1, "old");
            older.chat_id = ChatId::new(chat_id);
            older.outgoing = false;
            older.sender_name = "Old Sender".into();
            let mut newest = text(&format!("{chat_id}-new"), 5, "new");
            newest.chat_id = ChatId::new(chat_id);
            newest.outgoing = outgoing;
            newest.sender_name = "Ana María".into();
            store.upsert_message(&older).unwrap();
            store.upsert_message(&newest).unwrap();
        }
        store
            .conn()
            .execute_batch(
                "ALTER TABLE chats DROP COLUMN last_sender;
                 PRAGMA user_version = 7;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let sender = |id: &str| {
        reopened
            .get_chat(&ChatId::new(id))
            .unwrap()
            .unwrap()
            .last_sender
    };
    assert_eq!(sender("c").as_deref(), Some("Ana María"));
    assert_eq!(sender("d"), None);

    let mut renamed = reopened.get_chat(&ChatId::new("d")).unwrap().unwrap();
    renamed.last_sender = Some("Bea".into());
    reopened.upsert_chat(&renamed).unwrap();
    assert_eq!(sender("d").as_deref(), Some("Bea"));
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v8_to_v9_backfills_last_media_from_newest_message() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v9-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    let voice = MessageKind::Audio {
        media: MediaMeta::default(),
        duration_secs: Some(3),
        ptt: true,
        waveform: Vec::new(),
    };
    {
        let store = SqliteChatStore::open(&path).unwrap();
        let mut deleted = image("x-new", "gone");
        deleted.deleted = true;
        for (chat_id, newest) in [
            ("p", image("p-new", "pic")),
            ("v", message("v-new", 9, voice)),
            ("t", text("t-new", 9, "hello")),
            ("x", deleted),
        ] {
            store.upsert_chat(&chat(chat_id, 9)).unwrap();
            let mut newest = newest;
            newest.chat_id = ChatId::new(chat_id);
            newest.timestamp = 9;
            store.upsert_message(&newest).unwrap();
        }
        store
            .conn()
            .execute_batch(
                "ALTER TABLE chats DROP COLUMN last_media;
                 PRAGMA user_version = 8;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let media = |id: &str| {
        reopened
            .get_chat(&ChatId::new(id))
            .unwrap()
            .unwrap()
            .last_media
    };
    assert_eq!(media("p"), Some(MediaPreview::Photo));
    assert_eq!(media("v"), Some(MediaPreview::Voice));
    assert_eq!(media("t"), None);
    assert_eq!(media("x"), None);

    for kind in [
        MediaPreview::Photo,
        MediaPreview::Video,
        MediaPreview::Voice,
        MediaPreview::Audio,
        MediaPreview::Document,
        MediaPreview::Sticker,
    ] {
        let mut summary = reopened.get_chat(&ChatId::new("t")).unwrap().unwrap();
        summary.last_media = Some(kind);
        reopened.upsert_chat(&summary).unwrap();
        assert_eq!(media("t"), Some(kind));
    }
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn migrate_v9_to_v10_keeps_messages_and_stores_mentions() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v10-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 9)).unwrap();
        let mut old = text("old", 9, "hi @15550001111");
        old.chat_id = ChatId::new("c");
        store.upsert_message(&old).unwrap();
        store
            .conn()
            .execute_batch(
                "ALTER TABLE messages DROP COLUMN mentions_json;
                 PRAGMA user_version = 9;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let chat_id = ChatId::new("c");
    let old = reopened
        .get_message(&chat_id, &MessageId::new("old"))
        .unwrap()
        .unwrap();
    assert_eq!(old.mentions, Vec::new());

    let ana = Mention {
        token: "15550001111".into(),
        user: Some(UserId::new("15550001111@s.whatsapp.net")),
        wire: Some("15550001111@s.whatsapp.net".into()),
    };
    let mut tagged = old.clone();
    tagged.mentions = vec![ana.clone(), Mention::everyone("all")];
    reopened.upsert_message(&tagged).unwrap();
    let read = |store: &SqliteChatStore| {
        store
            .get_message(&chat_id, &MessageId::new("old"))
            .unwrap()
            .unwrap()
            .mentions
    };
    assert_eq!(read(&reopened), tagged.mentions);

    reopened.upsert_message(&old).unwrap();
    assert_eq!(read(&reopened), tagged.mentions);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrate_genuine_minimal_v1_database_all_the_way_to_current_version() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v1-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (
                 id TEXT PRIMARY KEY NOT NULL,
                 kind TEXT NOT NULL,
                 title TEXT NOT NULL,
                 avatar_path TEXT,
                 initials TEXT NOT NULL,
                 last_message_preview TEXT NOT NULL,
                 last_message_ts INTEGER NOT NULL,
                 last_message_outgoing INTEGER NOT NULL,
                 last_receipt TEXT,
                 unread_count INTEGER NOT NULL,
                 pinned INTEGER NOT NULL,
                 muted_until INTEGER,
                 archived INTEGER NOT NULL
             );
             CREATE TABLE messages (
                 row_id INTEGER PRIMARY KEY,
                 chat_id TEXT NOT NULL,
                 id TEXT NOT NULL,
                 timestamp INTEGER NOT NULL,
                 sender_id TEXT NOT NULL,
                 sender_name TEXT NOT NULL,
                 outgoing INTEGER NOT NULL,
                 kind_json TEXT NOT NULL,
                 reply_json TEXT,
                 receipt TEXT NOT NULL,
                 edited INTEGER NOT NULL,
                 deleted INTEGER NOT NULL,
                 starred INTEGER NOT NULL,
                 media_local_path TEXT,
                 media_thumbnail_path TEXT,
                 media_status_json TEXT,
                 raw_proto BLOB,
                 UNIQUE (chat_id, id)
             );
             CREATE TABLE message_reactions (
                 chat_id TEXT NOT NULL,
                 message_id TEXT NOT NULL,
                 sender_id TEXT NOT NULL,
                 emoji TEXT NOT NULL,
                 sender_name TEXT,
                 PRIMARY KEY (chat_id, message_id, sender_id)
             );
             CREATE VIRTUAL TABLE messages_fts USING fts5 (
                 chat_id UNINDEXED,
                 message_id UNINDEXED,
                 body,
                 tokenize = 'unicode61 remove_diacritics 2'
             );
             CREATE TABLE contacts (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
             CREATE TABLE groups (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
             CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
             INSERT INTO chats VALUES ('ghost', '\"Direct\"', 'Ghost', NULL, 'G', 'old', 50, 0, NULL, 0, 0, NULL, 0);
             INSERT INTO chats VALUES ('real', '\"Direct\"', 'Ana', NULL, 'A', 'stale', 1, 0, NULL, 1, 0, NULL, 0);
             INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name, outgoing, kind_json, reply_json, receipt, edited, deleted, starred, media_status_json)
             VALUES ('real', 'm1', 500, 'u', 'Ana', 0, '{\"Image\":{\"media\":{\"mime_type\":\"image/jpeg\",\"size_bytes\":10,\"width\":null,\"height\":null,\"local_path\":null,\"thumbnail_path\":null,\"status\":\"NotDownloaded\"},\"caption\":\"pic\"}}', NULL, '\"Delivered\"', 0, 0, 0, '{\"Downloading\":0.5}');
             INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name, outgoing, kind_json, reply_json, receipt, edited, deleted, starred)
             VALUES ('real', 'm2', 200, 'u', 'Ana', 1, '{\"Text\":\"reply\"}', '{\"message_id\":\"m1\",\"sender_name\":\"Ana\",\"preview\":\"pic\",\"thumbnail_path\":null}', '\"Sent\"', 0, 0, 0);
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert!(reopened.get_chat(&ChatId::new("ghost")).unwrap().is_none());
    let real = reopened.get_chat(&ChatId::new("real")).unwrap().unwrap();
    assert_eq!(real.last_message_ts, 200);
    assert_eq!(real.last_message_preview, "reply");
    assert_eq!(real.last_receipt, Some(ReceiptState::Sent));
    let m1 = reopened
        .get_message(&ChatId::new("real"), &MessageId::new("m1"))
        .unwrap()
        .unwrap();
    assert_eq!(m1.timestamp, 199);
    assert_eq!(m1.kind.media().unwrap().status, MediaStatus::NotDownloaded);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
