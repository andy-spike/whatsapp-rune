use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::domain::ChatId;
use crate::storage::ChatStore;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::test_support::{SCHEMA_VERSION, chat};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("wr-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn db(&self) -> PathBuf {
        self.0.join("app.db")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store_at_previous_version(db: &Path) {
    let store = SqliteChatStore::open(db).unwrap();
    store.upsert_chat(&chat("kept", 1)).unwrap();
    drop(store);
    Connection::open(db)
        .unwrap()
        .pragma_update(None, "user_version", SCHEMA_VERSION - 1)
        .unwrap();
}

#[test]
fn fresh_and_current_databases_are_not_backed_up() {
    let dir = TempDir::new("current");
    drop(SqliteChatStore::open(dir.db()).unwrap());
    drop(SqliteChatStore::open(dir.db()).unwrap());
    assert!(existing(&dir.db()).unwrap().is_empty());
}

#[test]
fn migrating_keeps_one_private_readable_copy_of_the_old_database() {
    let dir = TempDir::new("migrate");
    let db = dir.db();
    store_at_previous_version(&db);
    fs::write(backup_path(&db, 1), b"older").unwrap();

    let store = SqliteChatStore::open(&db).unwrap();
    assert!(store.get_chat(&ChatId::new("kept")).unwrap().is_some());

    let backup = backup_path(&db, SCHEMA_VERSION - 1);
    assert_eq!(existing(&db).unwrap(), vec![backup.clone()]);
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let copy = Connection::open(&backup).unwrap();
    let version: u32 = copy
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let chats: u32 = copy
        .query_row("SELECT COUNT(*) FROM chats WHERE id = 'kept'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!((version, chats), (SCHEMA_VERSION - 1, 1));
}

#[test]
fn a_failed_backup_stops_the_migration_and_leaves_the_database_untouched() {
    let dir = TempDir::new("failed");
    let db = dir.db();
    store_at_previous_version(&db);
    fs::create_dir(backup_path(&db, SCHEMA_VERSION - 1)).unwrap();

    assert!(matches!(
        SqliteChatStore::open(&db),
        Err(StorageError::Backup(_))
    ));
    let version: u32 = Connection::open(&db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION - 1);
    assert!(existing_with_marker(&db, PARTIAL_SUFFIX).unwrap().is_empty());
}

#[test]
fn erasing_account_data_removes_backups_corrupt_and_partial_files() {
    let dir = TempDir::new("wipe");
    let db = dir.db();
    store_at_previous_version(&db);
    let corrupt = with_suffix(&db, ".corrupt-123");
    let backup_partial = with_suffix(&db, PARTIAL_SUFFIX);
    let unique_partial = unique_partial_path(&db);
    let restore_partial = with_suffix(&db, RESTORE_PARTIAL_SUFFIX);
    fs::write(&corrupt, b"old corrupt").unwrap();
    fs::write(&backup_partial, b"partial backup").unwrap();
    fs::write(&unique_partial, b"unique partial backup").unwrap();
    fs::write(&restore_partial, b"partial restore").unwrap();
    let store = SqliteChatStore::open(&db).unwrap();
    assert_eq!(list_backups(&db).len(), 1);
    assert!(!backup_partial.exists());
    assert!(!unique_partial.exists());
    fs::write(&backup_partial, b"partial backup").unwrap();
    fs::write(&unique_partial, b"unique partial backup").unwrap();
    store.clear_account_data().unwrap();
    assert!(existing(&db).unwrap().is_empty());
    assert!(!corrupt.exists());
    assert!(!backup_partial.exists());
    assert!(!unique_partial.exists());
    assert!(!restore_partial.exists());
}

#[test]
fn backups_and_corrupt_files_are_removed_after_the_retention_period() {
    let dir = TempDir::new("expired");
    let db = dir.db();
    let backup = backup_path(&db, 1);
    let corrupt = with_suffix(&db, ".corrupt-999");
    fs::write(&backup, b"copy").unwrap();
    fs::write(&corrupt, b"broken").unwrap();
    let now = SystemTime::now();
    remove_expired(&db, now + RETENTION / 2).unwrap();
    assert!(backup.exists());
    assert!(corrupt.exists());
    remove_expired(&db, now + RETENTION * 2).unwrap();
    assert!(!backup.exists());
    assert!(!corrupt.exists());
}

#[test]
fn quick_check_and_open_detect_corrupt_database() {
    let dir = TempDir::new("corrupt-open");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.check_integrity().unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    drop(store);

    fs::write(&db, b"this is definitely not a sqlite database file at all").unwrap();
    assert!(matches!(
        verify_backup_file(&db),
        Err(StorageError::Corrupt(_))
    ));
    assert!(matches!(
        SqliteChatStore::open(&db),
        Err(StorageError::Corrupt(_))
    ));

    let empty = dir.0.join("empty.db");
    fs::write(&empty, b"").unwrap();
    assert!(matches!(
        verify_backup_file(&empty),
        Err(StorageError::Corrupt(_))
    ));

    let paged_db = dir.0.join("paged.db");
    let store = SqliteChatStore::open(&paged_db).unwrap();
    for i in 0..40 {
        store
            .upsert_chat(&chat(&format!("chat-{i:03}"), i64::from(i)))
            .unwrap();
    }
    store
        .conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(store);
    let mut bytes = fs::read(&paged_db).unwrap();
    assert!(bytes.len() > 8192);
    let end = bytes.len().min(8192);
    for b in &mut bytes[4096..end] {
        *b ^= 0xFF;
    }
    fs::write(&paged_db, bytes).unwrap();
    let conn = Connection::open(&paged_db).unwrap();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert!(matches!(
        quick_check_connection(&conn),
        Err(StorageError::Corrupt(_))
    ));
    drop(conn);
    assert!(matches!(
        SqliteChatStore::open(&paged_db),
        Err(StorageError::Corrupt(_))
    ));
}

#[test]
fn create_kind_retention_and_routine_backup_if_due() {
    let dir = TempDir::new("retention");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();

    for ts in [1_000_i64, 2_000, 3_000, 4_000] {
        let info = store
            .create_backup(DatabaseBackupKind::Automatic, ts)
            .unwrap()
            .unwrap();
        assert_eq!(info.kind, DatabaseBackupKind::Automatic);
        assert_eq!(info.created_at, ts);
        assert_eq!(
            fs::metadata(&info.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let autos: Vec<_> = store
        .list_backups()
        .unwrap()
        .into_iter()
        .filter(|b| b.kind == DatabaseBackupKind::Automatic)
        .collect();
    assert_eq!(autos.len(), 3);
    assert_eq!(
        autos.iter().map(|b| b.created_at).collect::<Vec<_>>(),
        vec![4_000, 3_000, 2_000]
    );

    assert!(store.create_routine_backup_if_due(4_000 + 3_600).unwrap().is_none());
    let created = store
        .create_routine_backup_if_due(4_000 + 86_400)
        .unwrap()
        .unwrap();
    assert_eq!(created.created_at, 4_000 + 86_400);

    for ts in [10_i64, 20, 30, 40] {
        store
            .create_backup(DatabaseBackupKind::Manual, ts)
            .unwrap()
            .unwrap();
    }
    let manuals: Vec<_> = list_backups(&db)
        .into_iter()
        .filter(|b| b.kind == DatabaseBackupKind::Manual)
        .collect();
    assert_eq!(manuals.len(), 3);
    assert_eq!(
        manuals.iter().map(|b| b.created_at).collect::<Vec<_>>(),
        vec![40, 30, 20]
    );

    assert!(
        store
            .create_routine_backup_if_due(created.created_at + 100)
            .unwrap()
            .is_none()
    );

    let now = SystemTime::now();
    remove_expired(&db, now + RETENTION * 3).unwrap();
    let remaining = list_backups(&db);
    assert_eq!(remaining.len(), 3);
    assert!(remaining.iter().all(|b| b.kind == DatabaseBackupKind::Manual));
    remove_expired(&db, now + MANUAL_RETENTION + Duration::from_secs(1)).unwrap();
    assert!(list_backups(&db).is_empty());

    let manual_dir = TempDir::new("routine-manual-skip");
    let manual_store = SqliteChatStore::open(manual_dir.db()).unwrap();
    manual_store
        .create_backup(DatabaseBackupKind::Manual, 5_000)
        .unwrap()
        .unwrap();
    assert!(
        manual_store
            .create_routine_backup_if_due(5_000 + 3_600)
            .unwrap()
            .is_none()
    );
    assert!(
        manual_store
            .create_routine_backup_if_due(5_000 + 86_400)
            .unwrap()
            .is_some()
    );
}

#[test]
fn restore_backup_recovers_corrupt_db_and_rejects_corrupt_backup() {
    let dir = TempDir::new("restore");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("survived", 42)).unwrap();
    let good_backup = store
        .create_backup(DatabaseBackupKind::Manual, 5_000)
        .unwrap()
        .unwrap();
    drop(store);

    let bad_backup = with_suffix(&db, &format!("{BACKUP_MARKER}manual-6000"));
    fs::write(&bad_backup, b"corrupt backup payload").unwrap();
    assert_eq!(
        latest_valid_backup(&db).map(|info| info.path),
        Some(good_backup.path.clone())
    );

    fs::write(&db, b"corrupt live db bytes").unwrap();
    let wal = with_suffix(&db, "-wal");
    fs::write(&wal, b"stale wal bytes").unwrap();

    assert!(matches!(
        restore_backup(&db, &bad_backup, 7_000),
        Err(StorageError::Corrupt(_))
    ));
    assert_eq!(fs::read(&db).unwrap(), b"corrupt live db bytes");
    assert!(wal.exists());

    restore_backup(&db, &good_backup.path, 7_000).unwrap();
    assert!(!wal.exists());
    assert_eq!(
        fs::read(with_suffix(&db, ".corrupt-7000")).unwrap(),
        b"corrupt live db bytes"
    );
    assert_eq!(
        fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let recovered = SqliteChatStore::open(&db).unwrap();
    assert!(recovered.get_chat(&ChatId::new("survived")).unwrap().is_some());
    assert!(recovered.get_app_state_needs_resync().unwrap());
    assert!(recovered.list_offline_actions().unwrap().is_empty());
    assert!(recovered.list_pending_read_receipts().unwrap().is_empty());
    assert!(recovered.list_pending_unread_marks().unwrap().is_empty());
}

#[test]
fn restore_marks_resync_clears_queues_and_open_detects_interrupted_restore() {
    let dir = TempDir::new("interrupted-restore");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    store
        .add_pending_read_receipt(&ChatId::new("c1"), None, &["m1".into()], 10)
        .unwrap();
    store.add_pending_unread_mark(&ChatId::new("c1"), 10).unwrap();
    store
        .enqueue_offline_action(
            &ChatId::new("c1"),
            &crate::storage::OfflineActionKind::DeleteChat,
            10,
        )
        .unwrap();
    let backup = store
        .create_backup(DatabaseBackupKind::Manual, 200)
        .unwrap()
        .unwrap();
    drop(store);

    fs::remove_file(&db).unwrap();
    let partial = with_suffix(&db, RESTORE_PARTIAL_SUFFIX);
    fs::write(&partial, b"half-written").unwrap();
    assert!(has_interrupted_restore(&db));
    assert!(matches!(
        SqliteChatStore::open(&db),
        Err(StorageError::Corrupt(_))
    ));

    fs::remove_file(&partial).unwrap();
    let corrupt = with_suffix(&db, ".corrupt-200");
    fs::write(&corrupt, b"moved-aside").unwrap();
    assert!(has_interrupted_restore(&db));
    assert!(matches!(
        SqliteChatStore::open(&db),
        Err(StorageError::Corrupt(_))
    ));

    restore_backup(&db, &backup.path, 300).unwrap();
    assert!(!has_interrupted_restore(&db));
    let reopened = SqliteChatStore::open(&db).unwrap();
    assert!(reopened.get_chat(&ChatId::new("c1")).unwrap().is_some());
    assert!(reopened.get_app_state_needs_resync().unwrap());
    assert!(reopened.list_offline_actions().unwrap().is_empty());
    assert!(reopened.list_pending_read_receipts().unwrap().is_empty());
    assert!(reopened.list_pending_unread_marks().unwrap().is_empty());
}

#[test]
fn restore_handles_older_backup_without_resync_or_queue_tables() {
    let dir = TempDir::new("restore-legacy");
    let db = dir.db();
    let legacy_backup = dir.0.join("legacy.db");
    {
        let conn = Connection::open(&legacy_backup).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY NOT NULL);
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    restore_backup(&db, &legacy_backup, 50).unwrap();
    assert!(db.exists());
    let conn = Connection::open(&db).unwrap();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 1);
}

#[test]
fn fresh_database_is_created_with_private_permissions() {
    let dir = TempDir::new("private-create");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    assert_eq!(
        fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(store);
}

#[test]
fn backup_uses_read_connection_while_write_transaction_is_open() {
    let dir = TempDir::new("backup-nonblock");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    let mut conn = store.conn();
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("UPDATE chats SET title = 'in-flight' WHERE id = 'c1'", [])
        .unwrap();
    let info = std::thread::scope(|scope| {
        scope
            .spawn(|| store.create_backup(DatabaseBackupKind::Manual, 500).unwrap().unwrap())
            .join()
            .unwrap()
    });
    tx.commit().unwrap();
    drop(conn);
    let copy = Connection::open(&info.path).unwrap();
    let title: String = copy
        .query_row("SELECT title FROM chats WHERE id = 'c1'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(title, "Title c1");
}

#[test]
fn in_memory_store_handles_backup_and_integrity_calls() {
    let store = SqliteChatStore::open_in_memory().unwrap();
    store.check_integrity().unwrap();
    assert_eq!(
        store
            .create_backup(DatabaseBackupKind::Manual, 10)
            .unwrap(),
        None
    );
    assert_eq!(store.create_routine_backup_if_due(10).unwrap(), None);
    assert!(store.list_backups().unwrap().is_empty());
}

#[test]
fn wipe_gen_mismatch_cancels_in_flight_backup_and_leaves_no_files() {
    let dir = TempDir::new("wipe-race");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    let stale_gen = store.wipe_gen();
    store.clear_account_data().unwrap();
    assert!(store.wipe_gen() > stale_gen);

    let conn = Connection::open(&db).unwrap();
    let res = create_kind_checked(
        &conn,
        &db,
        DatabaseBackupKind::Manual,
        1_000,
        &store.backup_lock,
        &store.wipe_gen,
        stale_gen,
    )
    .unwrap();
    assert!(res.is_none());
    assert!(existing(&db).unwrap().is_empty());
    assert!(existing_with_marker(&db, PARTIAL_SUFFIX).unwrap().is_empty());

    store.upsert_chat(&chat("c2", 20)).unwrap();
    std::thread::scope(|scope| {
        let backup_thread = scope.spawn(|| {
            for ts in 1_000..1_008 {
                let _ = store.create_backup(DatabaseBackupKind::Automatic, ts);
            }
        });
        let wipe_thread = scope.spawn(|| {
            for _ in 0..4 {
                store.clear_account_data().unwrap();
            }
        });
        backup_thread.join().unwrap();
        wipe_thread.join().unwrap();
    });
    store.clear_account_data().unwrap();
    assert!(existing(&db).unwrap().is_empty());
    assert!(existing_with_marker(&db, PARTIAL_SUFFIX).unwrap().is_empty());
}

#[test]
fn auto_and_manual_backups_scrub_view_once_and_ephemeral_and_expire_by_age() {
    use crate::storage::sqlite::test_support::{m, reaction, text};
    let dir = TempDir::new("scrub-expiry");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    let mut sum1 = chat("c1", 40);
    sum1.last_message_preview = "secret-ephemeral-text".into();
    let mut sum2 = chat("c2", 50);
    sum2.last_message_preview = "only-ephemeral-text".into();
    store.upsert_chat(&sum1).unwrap();
    store.upsert_chat(&sum2).unwrap();

    let mut normal = text("n1", 10, "keep-normal-text");
    normal.chat_id = c1.clone();
    let mut kept_eph = text("k1", 20, "keep-kept-ephemeral-text");
    kept_eph.chat_id = c1.clone();
    kept_eph.ephemeral_expiration = 3600;
    kept_eph.kept = true;
    let mut vo = text("v1", 30, "secret-view-once-text");
    vo.chat_id = c1.clone();
    vo.view_once = true;
    let mut eph = text("e1", 40, "secret-ephemeral-text");
    eph.chat_id = c1.clone();
    eph.ephemeral_expiration = 3600;
    let mut only_eph = text("o1", 50, "only-ephemeral-text");
    only_eph.chat_id = c2.clone();
    only_eph.ephemeral_expiration = 3600;
    store.upsert_messages(&[normal, kept_eph, vo, eph, only_eph]).unwrap();

    store.set_message_secret(&c1, &m("v1"), &[7u8; 32]).unwrap();
    store.set_message_secret(&c1, &m("e1"), &[8u8; 32]).unwrap();
    store.set_message_secret(&c1, &m("n1"), &[9u8; 32]).unwrap();
    store.set_reaction(&c1, &m("v1"), &reaction("u1", "👍")).unwrap();
    store.set_message_label(&c1, &m("e1"), "lbl", true).unwrap();
    store
        .record_message_receipt(
            &c1,
            &m("v1"),
            &crate::domain::UserId::new("u1"),
            crate::domain::ReceiptState::Read,
            false,
            31,
        )
        .unwrap();

    let auto = store
        .create_backup(DatabaseBackupKind::Automatic, 1_000)
        .unwrap()
        .unwrap();
    let manual = store
        .create_backup(DatabaseBackupKind::Manual, 2_000)
        .unwrap()
        .unwrap();

    for info in [&auto, &manual] {
        let copy = Connection::open(&info.path).unwrap();
        let mut stmt = copy.prepare("SELECT id FROM messages ORDER BY id").unwrap();
        let remaining: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(remaining, vec!["k1".to_owned(), "n1".to_owned()]);
        let fts_hits: i64 = copy
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE body LIKE '%secret-%' OR body LIKE '%only-ephemeral%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_hits, 0);
        for table in [
            "message_secrets",
            "message_reactions",
            "message_receipts",
            "message_labels",
        ] {
            let orphans: i64 = copy
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE message_id IN ('v1', 'e1', 'o1')"),
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(orphans, 0, "table {table}");
        }
        let kept_secret: i64 = copy
            .query_row(
                "SELECT COUNT(*) FROM message_secrets WHERE message_id = 'n1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept_secret, 1);
        let p1: String = copy
            .query_row("SELECT last_message_preview FROM chats WHERE id = 'c1'", [], |r| r.get(0))
            .unwrap();
        let p2: String = copy
            .query_row("SELECT last_message_preview FROM chats WHERE id = 'c2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(p1, "keep-kept-ephemeral-text");
        assert!(p2.is_empty());
        drop(stmt);
        drop(copy);

        let raw = fs::read(&info.path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw);
        assert!(!raw_lossy.contains("secret-view-once-text"));
        assert!(!raw_lossy.contains("secret-ephemeral-text"));
        assert!(!raw_lossy.contains("only-ephemeral-text"));
        assert!(raw_lossy.contains("keep-normal-text"));
    }

    let now = SystemTime::now();
    remove_expired(&db, now + Duration::from_secs(6 * 86_400)).unwrap();
    assert!(auto.path.exists());
    assert!(manual.path.exists());
    remove_expired(&db, now + Duration::from_secs(8 * 86_400)).unwrap();
    assert!(!auto.path.exists());
    assert!(manual.path.exists());
    remove_expired(&db, now + Duration::from_secs(31 * 86_400)).unwrap();
    assert!(!manual.path.exists());
}

#[test]
fn corrupt_database_with_zeroed_user_version_returns_corrupt() {
    let dir = TempDir::new("corrupt-zero-ver");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    for i in 0..40 {
        store
            .upsert_chat(&chat(&format!("chat-{i:03}"), i64::from(i)))
            .unwrap();
    }
    store
        .conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(store);

    let mut bytes = fs::read(&db).unwrap();
    assert!(bytes.len() > 8192);
    bytes[60..64].fill(0);
    for b in &mut bytes[4096..8192] {
        *b ^= 0xFF;
    }
    fs::write(&db, bytes).unwrap();
    let conn = Connection::open(&db).unwrap();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 0);
    drop(conn);
    assert!(matches!(
        SqliteChatStore::open(&db),
        Err(StorageError::Corrupt(_))
    ));
}

#[test]
fn unique_partial_paths_are_distinct_and_removed_by_remove_all() {
    let dir = TempDir::new("unique-partials");
    let db = dir.db();
    let first = unique_partial_path(&db);
    let second = unique_partial_path(&db);
    assert_ne!(first, second);
    let prefix = format!("app.db{PARTIAL_SUFFIX}-");
    assert!(first.file_name().unwrap().to_str().unwrap().starts_with(&prefix));
    assert!(second.file_name().unwrap().to_str().unwrap().starts_with(&prefix));
    fs::write(&first, b"p1").unwrap();
    fs::write(&second, b"p2").unwrap();
    let legacy = with_suffix(&db, PARTIAL_SUFFIX);
    fs::write(&legacy, b"legacy").unwrap();
    remove_all(&db).unwrap();
    assert!(existing_with_marker(&db, PARTIAL_SUFFIX).unwrap().is_empty());
}

#[test]
fn future_dated_backup_does_not_block_routine_backup() {
    let dir = TempDir::new("future-backup");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    let now = 10_000_i64;
    let future = store
        .create_backup(DatabaseBackupKind::Manual, now + 86_400)
        .unwrap()
        .unwrap();
    assert_eq!(future.created_at, now + 86_400);
    let routine = store
        .create_routine_backup_if_due(now)
        .unwrap()
        .unwrap();
    assert_eq!(routine.kind, DatabaseBackupKind::Automatic);
    assert_eq!(routine.created_at, now);
    assert!(store.create_routine_backup_if_due(now + 3_600).unwrap().is_none());
}

#[test]
fn open_removes_partials_migration_scrubs_and_auto_clears_transient_with_plain_last_media() {
    use crate::domain::{MediaPreview, StatusContent, UserId};
    use crate::storage::{IncomingScheduledEnvelope, PendingMutation, PendingMutationKind, StagedHistoryKey, StagedHistoryMeta};
    use crate::storage::sqlite::test_support::{image, status_item, text};
    let dir = TempDir::new("mig-scrub-partials");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    store.upsert_chat(&chat("c1", 30)).unwrap();
    let (mut img, mut vo, mut eph, mut kept) = (image("img1", "photo"), text("vo1", 30, "mig-secret-vo"), text("ep1", 25, "mig-secret-eph"), text("kp1", 10, "mig-keep-eph"));
    img.chat_id = c1.clone(); img.timestamp = 15; vo.chat_id = c1.clone(); vo.view_once = true;
    eph.chat_id = c1.clone(); eph.ephemeral_expiration = 3600; kept.chat_id = c1.clone(); kept.ephemeral_expiration = 3600; kept.kept = true;
    store.upsert_messages(&[kept, img, eph, vo]).unwrap();
    store.upsert_status(&status_item("st1", "u@s.whatsapp.net", 10, StatusContent::Text { text: "st".into(), background_argb: 1, font: 0 }), None).unwrap();
    store.stage_history_chunk(&StagedHistoryKey { chat: "c1".into(), sender: "u".into(), id: "ch1".into() }, &StagedHistoryMeta::default(), b"x", 10).unwrap();
    store.save_incoming_scheduled_envelope(&IncomingScheduledEnvelope { reveal_key_id: "rk".into(), chat_id: c1.clone(), message_id: crate::domain::MessageId::new("sm1"), sender_id: UserId::new("u"), sender_name: "Ana".into(), wire_sender: None, outgoing: false, timestamp: 10, scheduled_at: 20, raw_proto: vec![1], created_at: 10, ephemeral_expiration: 0 }).unwrap();
    store.save_pending_mutation(&PendingMutation { chat_id: c1.clone(), target_id: crate::domain::MessageId::new("img1"), author_id: UserId::new("u"), from_me: false, timestamp: 10, kind: PendingMutationKind::ReadSelf }).unwrap();
    drop(store);
    let legacy_partial = with_suffix(&db, PARTIAL_SUFFIX);
    let numbered_partial = with_suffix(&db, &format!("{PARTIAL_SUFFIX}-999-0"));
    let wal_partial = with_suffix(&numbered_partial, "-wal");
    for p in [&legacy_partial, &numbered_partial, &wal_partial] { fs::write(p, b"p").unwrap(); }
    Connection::open(&db).unwrap().pragma_update(None, "user_version", SCHEMA_VERSION - 1).unwrap();

    let reopened = SqliteChatStore::open(&db).unwrap();
    for p in [&legacy_partial, &numbered_partial, &wal_partial] { assert!(!p.exists()); }
    let mig_copy = Connection::open(backup_path(&db, SCHEMA_VERSION - 1)).unwrap();
    let msgs: Vec<String> = mig_copy.prepare("SELECT id FROM messages ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(msgs, vec!["img1".to_owned(), "kp1".to_owned()]);
    let transient = ["status_items", "status_mutes", "status_viewers", "history_sync_staging", "incoming_scheduled_envelopes", "pending_scheduled_reveals", "pending_mutations"];
    for t in transient {
        assert_eq!(mig_copy.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap(), 0, "mig kept {t}");
    }
    let last_media: Option<String> = mig_copy.query_row("SELECT last_media FROM chats WHERE id = 'c1'", [], |r| r.get(0)).unwrap();
    assert_eq!(last_media.as_deref(), Some("photo"));
    assert_eq!(last_media.as_deref().and_then(MediaPreview::parse), Some(MediaPreview::Photo));

    for (kind, ts) in [(DatabaseBackupKind::Automatic, 500), (DatabaseBackupKind::Manual, 600)] {
        let copy = Connection::open(reopened.create_backup(kind, ts).unwrap().unwrap().path).unwrap();
        for t in transient {
            assert_eq!(copy.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap(), 0, "{kind:?} kept {t}");
        }
        let media: Option<String> = copy.query_row("SELECT last_media FROM chats WHERE id = 'c1'", [], |r| r.get(0)).unwrap();
        assert_eq!(media.as_deref(), Some("photo"));
        assert_eq!(media.as_deref().and_then(MediaPreview::parse), Some(MediaPreview::Photo));
    }
    let _ = reopened.get_chat(&c1).unwrap();
}

#[test]
fn scrub_backup_preserves_chat_preview_on_pre_v38_schema_without_seq() {
    use crate::storage::sqlite::test_support::text;
    let dir = TempDir::new("pre-v38-preview");
    let db = dir.db();
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    store.upsert_chat(&chat("c1", 20)).unwrap();
    let mut keep = text("k1", 10, "kept message");
    keep.chat_id = c1.clone();
    let mut vo = text("v1", 20, "secret vo");
    vo.chat_id = c1.clone();
    vo.view_once = true;
    store.upsert_messages(&[keep, vo]).unwrap();
    drop(store);

    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "DROP INDEX messages_page;
         DROP INDEX messages_active_ts;
         DROP INDEX messages_starred;
         DROP INDEX messages_global_media_ts;
         DROP INDEX messages_global_media_size;
         ALTER TABLE messages DROP COLUMN seq;
         PRAGMA user_version = 37;",
    )
    .unwrap();
    let info = create_kind(&conn, &db, DatabaseBackupKind::Manual, 500).unwrap();
    let copy = Connection::open(&info.path).unwrap();
    let preview: String = copy
        .query_row("SELECT last_message_preview FROM chats WHERE id = 'c1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(preview, "kept message");
}
