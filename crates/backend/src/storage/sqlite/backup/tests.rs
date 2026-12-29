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
    assert!(!with_suffix(&db, PARTIAL_SUFFIX).exists());
}

#[test]
fn erasing_account_data_removes_backups_corrupt_and_partial_files() {
    let dir = TempDir::new("wipe");
    let db = dir.db();
    store_at_previous_version(&db);
    let corrupt = with_suffix(&db, ".corrupt-123");
    let backup_partial = with_suffix(&db, PARTIAL_SUFFIX);
    let restore_partial = with_suffix(&db, RESTORE_PARTIAL_SUFFIX);
    fs::write(&corrupt, b"old corrupt").unwrap();
    fs::write(&backup_partial, b"partial backup").unwrap();
    fs::write(&restore_partial, b"partial restore").unwrap();
    let store = SqliteChatStore::open(&db).unwrap();
    assert_eq!(existing(&db).unwrap().len(), 1);
    store.clear_account_data().unwrap();
    assert!(existing(&db).unwrap().is_empty());
    assert!(!corrupt.exists());
    assert!(!backup_partial.exists());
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

    let now = SystemTime::now();
    remove_expired(&db, now + RETENTION * 3).unwrap();
    assert_eq!(list_backups(&db).len(), 6);

    assert!(
        store
            .create_routine_backup_if_due(created.created_at + 100)
            .unwrap()
            .is_none()
    );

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
