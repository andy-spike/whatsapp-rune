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
fn erasing_account_data_removes_backups() {
    let dir = TempDir::new("wipe");
    let db = dir.db();
    store_at_previous_version(&db);
    let store = SqliteChatStore::open(&db).unwrap();
    assert_eq!(existing(&db).unwrap().len(), 1);
    store.clear_account_data().unwrap();
    assert!(existing(&db).unwrap().is_empty());
}

#[test]
fn backups_are_removed_after_the_retention_period() {
    let dir = TempDir::new("expired");
    let db = dir.db();
    let backup = backup_path(&db, 1);
    fs::write(&backup, b"copy").unwrap();
    let now = SystemTime::now();
    remove_expired(&db, now + RETENTION / 2).unwrap();
    assert!(backup.exists());
    remove_expired(&db, now + RETENTION * 2).unwrap();
    assert!(!backup.exists());
}
