use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{backup, migrations};
use crate::domain::{ChatId, DatabaseBackupInfo, DatabaseBackupKind, MessageId};
use crate::storage::{AccountOwner, Result, StorageError};

pub struct SqliteChatStore {
    read_interrupt: Option<rusqlite::InterruptHandle>,
    read_conn: Option<Mutex<Connection>>,
    conn: Mutex<Connection>,
    pub(super) backup_lock: Mutex<()>,
    pub(super) wipe_gen: AtomicU64,
    pub(super) test_now: std::sync::atomic::AtomicI64,
    pub(super) clock_offset_secs: std::sync::atomic::AtomicI64,
}

fn map_corrupt(err: StorageError) -> StorageError {
    match err {
        StorageError::Database(db_err) => backup::map_corrupt_error(db_err),
        other => other,
    }
}

impl SqliteChatStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::domain::platform_fs::create_private_dir(parent)?;
        }
        if !path.exists() && backup::has_interrupted_restore(path) {
            return Err(StorageError::Corrupt(
                "A previous database restore was interrupted; restore from a backup to continue."
                    .into(),
            ));
        }
        if let Err(error) = backup::remove_partials(path) {
            tracing::warn!(%error, "could not remove interrupted database backup");
        }
        if !path.exists() {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        backup::verify_sqlite_header(path)?;
        let conn = Connection::open(path).map_err(backup::map_corrupt_error)?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(backup::map_corrupt_error)?;
        let version = migrations::check_version(&conn).map_err(map_corrupt)?;
        if file_len > 0 {
            backup::quick_check_connection(&conn)?;
        }
        if migrations::is_pending(version) {
            backup::create(&conn, path, version)?;
            tracing::info!(version, "backed up the message database before updating it");
        } else if let Err(error) = backup::remove_expired(path, SystemTime::now()) {
            tracing::warn!(%error, "could not remove an old database backup");
        }
        let mut store = Self::init(conn).map_err(map_corrupt)?;
        let read_conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(backup::map_corrupt_error)?;
        read_conn
            .busy_timeout(Duration::from_millis(5000))
            .map_err(backup::map_corrupt_error)?;
        read_conn
            .execute_batch(
                "PRAGMA query_only = ON;
                 PRAGMA temp_store = MEMORY;
                 PRAGMA cache_size = -32768;
                 PRAGMA mmap_size = 268435456;",
            )
            .map_err(backup::map_corrupt_error)?;
        read_conn.set_prepared_statement_cache_capacity(128);
        store.read_interrupt = Some(read_conn.get_interrupt_handle());
        store.read_conn = Some(Mutex::new(read_conn));
        crate::domain::platform_fs::restrict_database_files(path);
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(backup::map_corrupt_error)?;
        migrations::check_version(&conn).map_err(map_corrupt)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32768;
             PRAGMA mmap_size = 268435456;",
        )
        .map_err(backup::map_corrupt_error)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(backup::map_corrupt_error)?;
        migrations::run(&tx).map_err(map_corrupt)?;
        tx.execute(
            "UPDATE messages
             SET media_status_json = '\"NotDownloaded\"'
             WHERE media_status_json LIKE '{\"Downloading\":%'",
            [],
        )
        .map_err(backup::map_corrupt_error)?;
        super::status::reset_downloading_statuses_in_tx(&tx).map_err(map_corrupt)?;
        tx.commit().map_err(backup::map_corrupt_error)?;
        conn.set_prepared_statement_cache_capacity(128);
        Ok(Self {
            conn: Mutex::new(conn),
            read_interrupt: None,
            read_conn: None,
            backup_lock: Mutex::new(()),
            wipe_gen: AtomicU64::new(0),
            test_now: std::sync::atomic::AtomicI64::new(0),
            clock_offset_secs: std::sync::atomic::AtomicI64::new(0),
        })
    }

    pub(super) fn backup_lock(&self) -> MutexGuard<'_, ()> {
        self.backup_lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn wipe_gen(&self) -> u64 {
        self.wipe_gen.load(Ordering::Acquire)
    }

    pub(super) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn read_conn(&self) -> MutexGuard<'_, Connection> {
        self.read_conn
            .as_ref()
            .unwrap_or(&self.conn)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn test_count(&self, table: &str) -> i64 {
        self.conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn test_add_pending_delete(&self, path: &Path, at: i64) {
        self.conn()
            .execute(
                "INSERT OR REPLACE INTO pending_file_deletes (path, queued_at) VALUES (?1, ?2)",
                rusqlite::params![path.to_str().unwrap(), at],
            )
            .unwrap();
    }

    #[cfg(test)]
    pub(crate) fn test_message_rows(&self, chat: &ChatId, id: &MessageId) -> i64 {
        self.conn()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&chat.0, &id.0],
                |row| row.get(0),
            )
            .unwrap_or(0)
    }

    pub(super) fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub(super) fn update_message_column(
        &self,
        column: &'static str,
        chat: &ChatId,
        id: &MessageId,
        value: impl rusqlite::ToSql,
    ) -> Result<bool> {
        let sql = format!("UPDATE messages SET {column} = ?3 WHERE chat_id = ?1 AND id = ?2");
        let changed = self
            .conn()
            .prepare_cached(&sql)?
            .execute(params![chat.0, id.0, value])?;
        Ok(changed > 0)
    }

    pub(super) fn update_chat_column(
        &self,
        column: &'static str,
        chat: &ChatId,
        value: impl rusqlite::ToSql,
    ) -> Result<bool> {
        let sql = format!("UPDATE chats SET {column} = ?2 WHERE id = ?1");
        let changed = self
            .conn()
            .prepare_cached(&sql)?
            .execute(params![chat.0, value])?;
        Ok(changed > 0)
    }
    pub fn set_message_edited_at(&self, chat: &ChatId, id: &MessageId, edited_at: i64) -> Result<bool> {
        self.update_message_column("edited_at", chat, id, edited_at)
    }

    pub fn set_clock_offset_secs(&self, offset: i64) {
        self.clock_offset_secs.store(offset, Ordering::SeqCst);
    }

    pub fn effective_now(&self) -> i64 {
        self.query_now()
    }

    pub fn get_account_owner(&self) -> Result<Option<AccountOwner>> {
        Ok(self
            .read_conn()
            .query_row("SELECT pn, lid FROM account_meta WHERE id = 1", [], |row| {
                Ok(AccountOwner {
                    pn: row.get(0)?,
                    lid: row.get(1)?,
                })
            })
            .optional()?
            .filter(|owner| owner.pn.is_some() || owner.lid.is_some()))
    }

    pub fn set_account_owner(&self, owner: &AccountOwner) -> Result<()> {
        self.conn().execute(
            "INSERT INTO account_meta (id, pn, lid) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET pn = excluded.pn, lid = excluded.lid",
            params![owner.pn, owner.lid],
        )?;
        Ok(())
    }

    pub fn clear_account_data(&self) -> Result<()> {
        clear_account_data_inner(self, true)
    }

    pub fn clear_account_data_keeping_session(&self) -> Result<()> {
        clear_account_data_inner(self, false)
    }

    pub fn check_integrity(&self) -> Result<()> {
        backup::quick_check_connection(&self.read_conn())
    }

    pub fn create_backup(&self, kind: DatabaseBackupKind, now: i64) -> Result<Option<DatabaseBackupInfo>> {
        let expected_gen = self.wipe_gen();
        let Some((conn, db)) = open_backup_conn(self)? else {
            return Ok(None);
        };
        backup::create_kind_checked(
            &conn,
            &db,
            kind,
            now,
            &self.backup_lock,
            &self.wipe_gen,
            expected_gen,
        )
    }

    pub fn create_routine_backup_if_due(&self, now: i64) -> Result<Option<DatabaseBackupInfo>> {
        let expected_gen = self.wipe_gen();
        let Some((conn, db)) = open_backup_conn(self)? else {
            return Ok(None);
        };
        backup::create_routine_if_due_checked(
            &conn,
            &db,
            now,
            &self.backup_lock,
            &self.wipe_gen,
            expected_gen,
        )
    }

    pub fn list_backups(&self) -> Result<Vec<DatabaseBackupInfo>> {
        let Some(db) = self.conn().path().map(std::path::PathBuf::from).filter(|p| !p.as_os_str().is_empty()) else {
            return Ok(Vec::new());
        };
        Ok(backup::list_backups(&db))
    }
}

fn checkpoint_truncate_checked(conn: &Connection) -> Result<()> {
    let (busy, _log, _checkpointed): (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 {
        return Err(StorageError::Database(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("wal checkpoint busy".into()),
        )));
    }
    Ok(())
}

fn acquire_read_guard_interrupting(store: &SqliteChatStore) -> Option<MutexGuard<'_, Connection>> {
    let mutex = store.read_conn.as_ref()?;
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                return Some(poisoned.into_inner());
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                if let Some(handle) = &store.read_interrupt {
                    handle.interrupt();
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn clear_account_data_inner(store: &SqliteChatStore, wipe_session: bool) -> Result<()> {
    let _backup_guard = store.backup_lock();
    store.wipe_gen.fetch_add(1, Ordering::AcqRel);
    if let Some(handle) = &store.read_interrupt {
        handle.interrupt();
    }
    let _read_guard = acquire_read_guard_interrupting(store);
    let db = store
        .conn()
        .path()
        .map(std::path::PathBuf::from)
        .filter(|db| !db.as_os_str().is_empty());
    if let Some(db) = db.as_deref() {
        backup::remove_all(db)?;
    }
    store.with_tx(|tx| {
        tx.execute_batch(
            "DELETE FROM message_reactions;
             DELETE FROM message_receipts;
             DELETE FROM message_labels;
             DELETE FROM message_secrets;
             DELETE FROM messages;
             DELETE FROM message_seq;
             DELETE FROM messages_fts;
             DELETE FROM chat_labels;
             DELETE FROM drafts;
             DELETE FROM scheduled_messages;
             DELETE FROM chat_themes;
             DELETE FROM favorite_chats;
             DELETE FROM deferred_chat_flags;
             DELETE FROM contact_disappearing_defaults;
             DELETE FROM incoming_scheduled_envelopes;
             DELETE FROM pending_scheduled_reveals;
             DELETE FROM pending_read_receipts;
             DELETE FROM pending_unread_marks;
             DELETE FROM chat_history_cutoffs;
             DELETE FROM deleted_message_tombstones;
             DELETE FROM expired_message_tombstones;
             DELETE FROM community_comments;
             DELETE FROM offline_queue;
             DELETE FROM chats;
             DELETE FROM labels;
             DELETE FROM contacts;
             DELETE FROM groups;
             DELETE FROM lid_pn_map;
             DELETE FROM pending_mutations;
             DELETE FROM history_sync_staging;
             DELETE FROM status_items;
             DELETE FROM status_mutes;
             DELETE FROM status_viewers;
             DELETE FROM pending_file_deletes;
             DELETE FROM quick_replies;
             DELETE FROM call_logs;
             DELETE FROM account_meta;
             DROP TRIGGER IF EXISTS messages_fts_delete;
             DROP TABLE IF EXISTS messages_fts;
             CREATE VIRTUAL TABLE messages_fts USING fts5 (
                 chat_id UNINDEXED,
                 message_id UNINDEXED,
                 body,
                 tokenize = 'unicode61 remove_diacritics 2'
             );
             CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
                 DELETE FROM messages_fts WHERE rowid = old.row_id;
             END;
             INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 1);",
        )?;
        tx.execute(
            "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 1, ?1, 1)",
            [i64::from(wipe_session)],
        )?;
        super::messages::wipe_cutoffs::sanitize_settings_in_tx(tx)?;
        Ok(())
    })?;
    {
        let conn = store.conn();
        conn.execute_batch("VACUUM;")?;
        checkpoint_truncate_checked(&conn)?;
        conn.execute("UPDATE account_meta SET wipe_db = 0 WHERE id = 1", [])?;
        if let Err(err) = checkpoint_truncate_checked(&conn) {
            let _ = conn.execute("UPDATE account_meta SET wipe_db = 1 WHERE id = 1", []);
            return Err(err);
        }
    }
    if let Some(db) = db.as_deref() {
        backup::remove_all(db)?;
    }
    Ok(())
}

fn open_backup_conn(store: &SqliteChatStore) -> Result<Option<(Connection, std::path::PathBuf)>> {
    let Some(db) = store
        .read_conn()
        .path()
        .map(std::path::PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    else {
        return Ok(None);
    };
    let conn = Connection::open_with_flags(
        &db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    Ok(Some((conn, db)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn open_creates_parents_persists_and_rejects_newer_schema() {
        let dir = std::env::temp_dir().join(format!("wr-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested/app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("a", 1)).unwrap();
            let conn = store.conn();
            let mode: String = conn
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            let synchronous: i64 = conn
                .query_row("PRAGMA synchronous", [], |r| r.get(0))
                .unwrap();
            assert_eq!(synchronous, 2);
            let secure_delete: i64 = conn
                .query_row("PRAGMA secure_delete", [], |r| r.get(0))
                .unwrap();
            assert_eq!(secure_delete, 1);
        }
        let reopened = SqliteChatStore::open(&path).unwrap();
        assert!(reopened.get_chat(&ChatId::new("a")).unwrap().is_some());
        reopened
            .conn()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(reopened);
        assert!(matches!(
            SqliteChatStore::open(&path),
            Err(StorageError::UnsupportedSchema {
                found,
                supported
            }) if found == SCHEMA_VERSION + 1 && supported == SCHEMA_VERSION
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn downloading_media_status_round_trips_while_live_and_resets_on_reopen() {
        let dir = std::env::temp_dir().join(format!("wr-downloading-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_message(&image("1", "cat")).unwrap();
            assert!(
                store
                    .update_media(&c(), &m("1"), &MediaStatus::Downloading(0.35), None, None)
                    .unwrap()
            );
            let saved = store.get_message(&c(), &m("1")).unwrap().unwrap();
            assert_eq!(
                saved.kind.media().unwrap().status,
                MediaStatus::Downloading(0.35)
            );
        }
        let reopened = SqliteChatStore::open(&path).unwrap();
        let saved = reopened.get_message(&c(), &m("1")).unwrap().unwrap();
        assert_eq!(
            saved.kind.media().unwrap().status,
            MediaStatus::NotDownloaded
        );
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn read_connection_reads_while_write_transaction_is_open() {
        let dir = std::env::temp_dir().join(format!("wr-wal-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("a", 1)).unwrap();
        let mut conn = store.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute("UPDATE chats SET title = 'changed' WHERE id = 'a'", [])
            .unwrap();
        let title = std::thread::scope(|scope| {
            scope
                .spawn(|| store.get_chat(&ChatId::new("a")).unwrap().unwrap().title)
                .join()
                .unwrap()
        });
        assert_eq!(title, "Title a");
        tx.commit().unwrap();
        drop(conn);
        assert_eq!(
            store.get_chat(&ChatId::new("a")).unwrap().unwrap().title,
            "changed"
        );
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
