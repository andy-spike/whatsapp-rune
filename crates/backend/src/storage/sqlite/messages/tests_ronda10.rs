use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, TransactionBehavior};

use crate::domain::*;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::test_support::*;
use crate::storage::{ChatStore, StorageError};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn opus_m1_clear_account_data_fails_busy_with_open_reader_and_clears_after_close() {
    let dir = temp_dir("wr-r10-m1-busy");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    store.upsert_message(&text("m1", 10, "sensitive")).unwrap();

    let mut reader = Connection::open(&db).unwrap();
    let tx = reader
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let seen: i64 = tx
        .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(seen, 1);

    let err = store.clear_account_data().unwrap_err();
    match err {
        StorageError::Database(rusqlite::Error::SqliteFailure(ffi, _)) => {
            assert_eq!(ffi.code, ErrorCode::DatabaseBusy);
        }
        other => panic!("expected SQLITE_BUSY, got {other:?}"),
    }
    assert!(store.get_wipe_flags().unwrap().wipe_db);

    drop(tx);
    drop(reader);

    store.clear_account_data().unwrap();
    let flags = store.get_wipe_flags().unwrap();
    assert!(!flags.wipe_db);
    let wal_path = dir.join("app.db-wal");
    let wal_len = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(wal_len, 0);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opus_m1_clear_account_data_interrupts_active_read_conn_query() {
    let dir = temp_dir("wr-r10-m1-interrupt");
    let db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&db).unwrap());
    let started = Arc::new(AtomicBool::new(false));
    let reader_store = store.clone();
    let reader_started = started.clone();

    let handle = std::thread::spawn(move || {
        let conn = reader_store.read_conn();
        reader_started.store(true, Ordering::Release);
        conn.query_row(
            "WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM r WHERE x < 500000000)
             SELECT COUNT(*) FROM r",
            [],
            |row| row.get::<_, i64>(0),
        )
    });

    while !started.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    std::thread::sleep(Duration::from_millis(30));

    store.clear_account_data().unwrap();
    let reader_result = handle.join().unwrap();
    match reader_result {
        Err(rusqlite::Error::SqliteFailure(ffi, _)) => {
            assert_eq!(ffi.code, ErrorCode::OperationInterrupted);
        }
        other => panic!("expected OperationInterrupted, got {other:?}"),
    }
    assert!(!store.get_wipe_flags().unwrap().wipe_db);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn neon_m1_merge_chat_atomic_queues_unreferenced_lid_files() {
    let store = store();
    let lid = ChatId::new("12345@lid");
    let pn = ChatId::new("15550001234@s.whatsapp.net");
    store.upsert_chat(&chat("12345@lid", 20)).unwrap();
    store.upsert_chat(&chat("15550001234@s.whatsapp.net", 10)).unwrap();

    let mut only_lid = image("only-lid", "keep moved");
    only_lid.chat_id = lid.clone();
    only_lid.kind.media_mut().unwrap().local_path = Some("/cache/wa/only-lid.jpg".into());
    only_lid.kind.media_mut().unwrap().thumbnail_path = Some("/cache/wa/only-lid.thumb.jpg".into());

    let mut pn_dup = image("dup-media", "pn copy");
    pn_dup.chat_id = pn.clone();
    pn_dup.kind.media_mut().unwrap().local_path = Some("/cache/wa/pn-keep.jpg".into());
    pn_dup.kind.media_mut().unwrap().thumbnail_path = Some("/cache/wa/pn-keep.thumb.jpg".into());

    let mut lid_dup = image("dup-media", "lid copy");
    lid_dup.chat_id = lid.clone();
    lid_dup.kind.media_mut().unwrap().local_path = Some("/cache/wa/lid-dup.jpg".into());
    lid_dup.kind.media_mut().unwrap().thumbnail_path = Some("/cache/wa/lid-dup.thumb.jpg".into());
    lid_dup.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: None,
        description: None,
        canonical_url: None,
        thumbnail_path: Some("/cache/wa/lid-link.jpg".into()),
    });

    let mut pn_vo = image("dup-vo", "vo opened");
    pn_vo.chat_id = pn.clone();
    pn_vo.view_once = true;
    pn_vo.view_once_opened = true;

    let mut lid_vo = image("dup-vo", "vo raw");
    lid_vo.chat_id = lid.clone();
    lid_vo.view_once = true;
    lid_vo.kind.media_mut().unwrap().local_path = Some("/cache/wa/lid-vo.jpg".into());

    let mut pn_del = image("dup-del", "deleted");
    pn_del.chat_id = pn.clone();
    pn_del.deleted = true;

    let mut lid_del = image("dup-del", "lid deleted");
    lid_del.chat_id = lid.clone();
    lid_del.kind.media_mut().unwrap().local_path = Some("/cache/wa/lid-del.jpg".into());

    store
        .upsert_messages(&[pn_dup, pn_vo, pn_del, only_lid, lid_dup, lid_vo, lid_del])
        .unwrap();

    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    let queued: Vec<PathBuf> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert!(queued.contains(&PathBuf::from("/cache/wa/lid-dup.jpg")));
    assert!(queued.contains(&PathBuf::from("/cache/wa/lid-dup.thumb.jpg")));
    assert!(queued.contains(&PathBuf::from("/cache/wa/lid-vo.jpg")));
    assert!(queued.contains(&PathBuf::from("/cache/wa/lid-del.jpg")));
    assert!(!queued.contains(&PathBuf::from("/cache/wa/pn-keep.jpg")));
    assert!(!queued.contains(&PathBuf::from("/cache/wa/pn-keep.thumb.jpg")));
    assert!(!queued.contains(&PathBuf::from("/cache/wa/only-lid.jpg")));
    assert!(!queued.contains(&PathBuf::from("/cache/wa/only-lid.thumb.jpg")));
}

#[test]
fn neon_m1_edited_duplicate_strips_media_columns_and_skips_view_once() {
    let store = store();
    let lid = ChatId::new("99999@lid");
    let pn = ChatId::new("15550009999@s.whatsapp.net");
    store.upsert_chat(&chat("99999@lid", 20)).unwrap();
    store.upsert_chat(&chat("15550009999@s.whatsapp.net", 10)).unwrap();

    let mut pn_vo = image("edit-vo", "vo-original");
    pn_vo.chat_id = pn.clone();
    pn_vo.view_once = true;
    let mut lid_vo = image("edit-vo", "vo-overwrite");
    lid_vo.chat_id = lid.clone();
    lid_vo.edited = true;

    let mut pn_img = image("edit-img", "old-caption");
    pn_img.chat_id = pn.clone();
    pn_img.kind.media_mut().unwrap().local_path = Some("/cache/wa/pn-img.jpg".into());
    pn_img.kind.media_mut().unwrap().status = MediaStatus::Ready;
    let mut lid_img = image("edit-img", "new-caption");
    lid_img.chat_id = lid.clone();
    lid_img.edited = true;
    lid_img.kind.media_mut().unwrap().local_path = Some("/cache/wa/lid-edit.jpg".into());
    lid_img.kind.media_mut().unwrap().thumbnail_path = Some("/cache/wa/lid-edit.thumb.jpg".into());
    lid_img.kind.media_mut().unwrap().status = MediaStatus::Failed("bad".into());

    store
        .upsert_messages(&[pn_vo, pn_img, lid_vo, lid_img])
        .unwrap();
    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());

    let saved_vo = store.get_message(&pn, &m("edit-vo")).unwrap().unwrap();
    match saved_vo.kind {
        MessageKind::Image { caption, .. } => assert_eq!(caption.as_deref(), Some("vo-original")),
        other => panic!("unexpected kind: {other:?}"),
    }

    let raw_kind_json: String = store
        .read_conn()
        .query_row(
            "SELECT kind_json FROM messages WHERE chat_id = ?1 AND id = ?2",
            [&pn.0, "edit-img"],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!raw_kind_json.contains("lid-edit.jpg"));
    assert!(!raw_kind_json.contains("lid-edit.thumb.jpg"));
    assert!(!raw_kind_json.contains("Failed"));
    assert!(raw_kind_json.contains("new-caption"));
    let saved_img = store.get_message(&pn, &m("edit-img")).unwrap().unwrap();
    assert_eq!(
        saved_img.kind.media().unwrap().local_path.as_deref(),
        Some(std::path::Path::new("/cache/wa/pn-img.jpg"))
    );
}

#[test]
fn neon_m2_backup_scrub_redacts_same_chat_and_cross_chat_quotes() {
    let dir = temp_dir("wr-r10-m2-backup");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    store.upsert_chat(&chat("c1", 30)).unwrap();
    store.upsert_chat(&chat("c2", 30)).unwrap();

    let mut eph = text("e1", 10, "secret-eph-body");
    eph.chat_id = c1.clone();
    eph.ephemeral_expiration = 3600;
    let mut vo = text("v1", 15, "secret-vo-body");
    vo.chat_id = c1.clone();
    vo.view_once = true;

    let mut same_reply = text("r1", 20, "reply same");
    same_reply.chat_id = c1.clone();
    same_reply.reply_to = Some(QuotedMessage {
        message_id: m("e1"),
        sender_name: "Ana".into(),
        preview: "secret-eph-body".into(),
        thumbnail_path: Some("/thumb/e1.jpg".into()),
        remote_jid: None,
        from_me: false,
    });

    let mut cross_eph = text("r2", 25, "reply cross eph");
    cross_eph.chat_id = c2.clone();
    cross_eph.reply_to = Some(QuotedMessage {
        message_id: m("e1"),
        sender_name: "Ana".into(),
        preview: "secret-eph-body".into(),
        thumbnail_path: Some("/thumb/e1b.jpg".into()),
        remote_jid: Some(c1.clone()),
        from_me: false,
    });

    let mut cross_vo = text("r3", 28, "reply cross vo");
    cross_vo.chat_id = c2.clone();
    cross_vo.reply_to = Some(QuotedMessage {
        message_id: m("v1"),
        sender_name: "Ana".into(),
        preview: "secret-vo-body".into(),
        thumbnail_path: Some("/thumb/v1.jpg".into()),
        remote_jid: Some(c1.clone()),
        from_me: false,
    });

    store
        .upsert_messages(&[eph, vo, same_reply, cross_eph, cross_vo])
        .unwrap();

    let backup = store
        .create_backup(DatabaseBackupKind::Manual, 1_000)
        .unwrap()
        .unwrap();
    let copy = Connection::open(&backup.path).unwrap();
    let load_reply = |chat_id: &str, msg_id: &str| -> QuotedMessage {
        let json: String = copy
            .query_row(
                "SELECT reply_json FROM messages WHERE chat_id = ?1 AND id = ?2",
                [chat_id, msg_id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&json).unwrap()
    };
    let q1 = load_reply("c1", "r1");
    assert_eq!(q1.preview, "Disappearing message");
    assert_eq!(q1.thumbnail_path, None);
    let q2 = load_reply("c2", "r2");
    assert_eq!(q2.preview, "Disappearing message");
    assert_eq!(q2.thumbnail_path, None);
    let q3 = load_reply("c2", "r3");
    assert_eq!(q3.preview, VIEW_ONCE_RECEIVED_TEXT);
    assert_eq!(q3.thumbnail_path, None);

    drop(copy);
    let raw = String::from_utf8_lossy(&std::fs::read(&backup.path).unwrap()).into_owned();
    assert!(!raw.contains("secret-eph-body"));
    assert!(!raw.contains("secret-vo-body"));
    assert!(!raw.contains("/thumb/e1.jpg"));
    assert!(!raw.contains("/thumb/e1b.jpg"));
    assert!(!raw.contains("/thumb/v1.jpg"));

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn neon_m2_scrub_opened_view_once_strips_text_and_redacts_replies() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 20)).unwrap();

    let mut vo = text("vo-text", 10, "secret-vo-text");
    vo.chat_id = cid.clone();
    vo.view_once = true;
    vo.view_once_opened = true;

    let mut reply = text("r-vo", 20, "reply");
    reply.chat_id = cid.clone();
    reply.reply_to = Some(QuotedMessage {
        message_id: m("vo-text"),
        sender_name: "Ana".into(),
        preview: "secret-vo-text".into(),
        thumbnail_path: Some("/thumb/vt.jpg".into()),
        remote_jid: None,
        from_me: false,
    });

    store.upsert_messages(&[vo, reply]).unwrap();
    assert_eq!(store.scrub_opened_view_once_messages().unwrap(), 1);

    let scrubbed = store.get_message(&cid, &m("vo-text")).unwrap().unwrap();
    assert_eq!(scrubbed.kind, MessageKind::Text(String::new()));
    let quoted = store
        .get_message(&cid, &m("r-vo"))
        .unwrap()
        .unwrap()
        .reply_to
        .unwrap();
    assert_eq!(quoted.preview, "View once message");
    assert_eq!(quoted.thumbnail_path, None);
}

#[test]
fn opus_l6_update_message_kind_ignores_deleted_rows() {
    let store = store();
    store.upsert_chat(&chat("c", 10)).unwrap();
    store.upsert_message(&text("m1", 10, "secret")).unwrap();
    assert!(!store.scrub_deleted_message(&c(), &m("m1")).unwrap());
    assert!(store.mark_deleted(&c(), &m("m1")).unwrap());
    assert!(store.scrub_deleted_message(&c(), &m("m1")).unwrap());
    assert!(
        !store
            .update_message_kind(&c(), &m("m1"), &MessageKind::Text("resurrected".into()))
            .unwrap()
    );
    let saved = store.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert!(saved.deleted);
    assert_eq!(saved.kind, MessageKind::Text(String::new()));
}
