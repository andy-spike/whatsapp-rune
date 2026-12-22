use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};

use super::migrations;
use crate::domain::{ChatId, MessageId};
use crate::storage::Result;

pub struct SqliteChatStore {
    conn: Mutex<Connection>,
    read_conn: Option<Mutex<Connection>>,
    pub(super) test_now: std::sync::atomic::AtomicI64,
}

impl SqliteChatStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut store = Self::init(Connection::open(path)?)?;
        let read_conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        read_conn.busy_timeout(Duration::from_millis(5000))?;
        read_conn.execute_batch(
            "PRAGMA query_only = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32768;
             PRAGMA mmap_size = 268435456;",
        )?;
        read_conn.set_prepared_statement_cache_capacity(128);
        store.read_conn = Some(Mutex::new(read_conn));
        crate::domain::platform_fs::restrict_database_files(path);
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(5000))?;
        migrations::check_version(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32768;
             PRAGMA mmap_size = 268435456;",
        )?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        migrations::run(&tx)?;
        tx.execute(
            "UPDATE messages
             SET media_status_json = '\"NotDownloaded\"'
             WHERE media_status_json LIKE '{\"Downloading\":%'",
            [],
        )?;
        tx.commit()?;
        conn.set_prepared_statement_cache_capacity(128);
        Ok(Self {
            conn: Mutex::new(conn),
            read_conn: None,
            test_now: std::sync::atomic::AtomicI64::new(0),
        })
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
}

pub(super) fn clear_account_data(store: &SqliteChatStore) -> Result<()> {
    store.with_tx(|tx| {
        tx.execute_batch(
            "DELETE FROM message_reactions;
             DELETE FROM message_receipts;
             DELETE FROM message_secrets;
             DELETE FROM messages;
             DELETE FROM messages_fts;
             DELETE FROM chat_labels;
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
             DELETE FROM call_logs;",
        )?;
        Ok(())
    })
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
