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
            std::fs::create_dir_all(parent)?;
        }
        if !path.exists() && backup::has_interrupted_restore(path) {
            return Err(StorageError::Corrupt(
                "A previous database restore was interrupted; restore from a backup to continue."
                    .into(),
            ));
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
}

pub(super) fn get_account_owner(store: &SqliteChatStore) -> Result<Option<AccountOwner>> {
    Ok(store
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

pub(super) fn set_account_owner(store: &SqliteChatStore, owner: &AccountOwner) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, pn, lid) VALUES (1, ?1, ?2)
         ON CONFLICT (id) DO UPDATE SET pn = excluded.pn, lid = excluded.lid",
        params![owner.pn, owner.lid],
    )?;
    Ok(())
}

pub(super) fn clear_account_data(store: &SqliteChatStore) -> Result<()> {
    let _backup_guard = store.backup_lock();
    store.wipe_gen.fetch_add(1, Ordering::AcqRel);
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
             INSERT INTO account_meta (id, wipe_pending) VALUES (1, 1);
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
        Ok(())
    })?;
    store
        .conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
    if let Some(db) = db.as_deref() {
        backup::remove_all(db)?;
    }
    Ok(())
}

pub(super) fn check_integrity(store: &SqliteChatStore) -> Result<()> {
    backup::quick_check_connection(&store.read_conn())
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

pub(super) fn create_backup(
    store: &SqliteChatStore,
    kind: DatabaseBackupKind,
    now: i64,
) -> Result<Option<DatabaseBackupInfo>> {
    let expected_gen = store.wipe_gen();
    let Some((conn, db)) = open_backup_conn(store)? else {
        return Ok(None);
    };
    backup::create_kind_checked(
        &conn,
        &db,
        kind,
        now,
        &store.backup_lock,
        &store.wipe_gen,
        expected_gen,
    )
}

pub(super) fn create_routine_backup_if_due(
    store: &SqliteChatStore,
    now: i64,
) -> Result<Option<DatabaseBackupInfo>> {
    let expected_gen = store.wipe_gen();
    let Some((conn, db)) = open_backup_conn(store)? else {
        return Ok(None);
    };
    backup::create_routine_if_due_checked(
        &conn,
        &db,
        now,
        &store.backup_lock,
        &store.wipe_gen,
        expected_gen,
    )
}

pub(super) fn list_backups(store: &SqliteChatStore) -> Result<Vec<DatabaseBackupInfo>> {
    let Some(db) = store.conn().path().map(std::path::PathBuf::from).filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(Vec::new());
    };
    Ok(backup::list_backups(&db))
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
    fn clear_account_data_empties_all_account_tables_except_settings() {
        use crate::storage::{
            PendingMutation, PendingMutationKind, StagedHistoryKey, StagedHistoryMeta,
        };
        let db = SqliteChatStore::open_in_memory().unwrap();
        let chat_id = ChatId::new("c");
        let message_id = MessageId::new("m1");
        let mut summary = chat("c", 10);
        summary.label_ids = vec!["l1".into()];
        db.upsert_chat(&summary).unwrap();
        db.upsert_label(&ChatLabel {
            id: "l1".into(),
            name: "Work".into(),
            color: 1,
            order_index: 0,
        })
        .unwrap();
        db.set_chat_label(&chat_id, "l1", true).unwrap();
        let mut item = text("m1", 10, "hello wipe");
        item.chat_id = chat_id.clone();
        db.upsert_message(&item).unwrap();
        db.set_message_label(&chat_id, &message_id, "l1", true)
            .unwrap();
        db.save_draft(
            &chat_id,
            &ChatDraft {
                text: "saved draft".into(),
                reply: None,
                mentions: Vec::new(),
                updated_at: 14,
            },
        )
        .unwrap();
        db.set_chat_theme(
            &chat_id,
            &ChatTheme {
                color_scheme_id: Some("Emerald".into()),
                background_light_argb: None,
                background_dark_argb: None,
                doodle_enabled: false,
                stock_image_id: None,
                timestamp_ms: 15,
            },
        )
        .unwrap();
        db.save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("scheduled-1"),
            chat_id: chat_id.clone(),
            preview: "later".into(),
            send_at: 200,
            reveal_key_id: "rk-1".into(),
            reveal_key: vec![1; 32],
            created_at: 15,
            state: ScheduledState::Scheduled,
        })
        .unwrap();
        db.set_reaction(&chat_id, &message_id, &reaction("u", "ok"))
            .unwrap();
        db.set_message_secret(&chat_id, &message_id, &[1u8; 32])
            .unwrap();
        db.record_message_receipt(
            &chat_id,
            &message_id,
            &UserId::new("u"),
            ReceiptState::Read,
            false,
            11,
        )
        .unwrap();
        db.upsert_contact(&ContactInfo {
            id: UserId::new("u"),
            name: Some("Ana".into()),
            push_name: None,
            phone: Some("15550001111".into()),
            about: None,
            avatar_path: None,
            username: None,
        })
        .unwrap();
        db.upsert_group(&GroupInfo {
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
        db.save_settings(&AppSettings::default()).unwrap();
        db.set_account_owner(&AccountOwner {
            pn: Some("15550009999@s.whatsapp.net".into()),
            lid: Some("100000000000099@lid".into()),
        })
        .unwrap();
        db.upsert_lid_pn("100000000000001@lid", "15550001111@s.whatsapp.net")
            .unwrap();
        db.save_pending_mutation(&PendingMutation {
            chat_id: chat_id.clone(),
            target_id: message_id.clone(),
            author_id: UserId::new("u"),
            from_me: false,
            timestamp: 11,
            kind: PendingMutationKind::ReadSelf,
        })
        .unwrap();
        db.stage_history_chunk(
            &StagedHistoryKey {
                chat: "c".into(),
                sender: "u".into(),
                id: "chunk".into(),
            },
            &StagedHistoryMeta::default(),
            b"data",
            12,
        )
        .unwrap();
        db.upsert_status(
            &status_item(
                "s1",
                "15550001111@s.whatsapp.net",
                100,
                StatusContent::Text {
                    text: "status".into(),
                    background_argb: 0xFF1E6E4F,
                    font: 0,
                },
            ),
            None,
        )
        .unwrap();
        db.set_status_muted(&UserId::new("u"), true).unwrap();
        db.conn()
            .execute(
                "INSERT INTO status_viewers (status_id, viewer_id, viewed_at)
                 VALUES ('s1', 'u', 1)",
                [],
            )
            .unwrap();
        db.upsert_call_log(&call_record("call1", "15550001111@s.whatsapp.net", 100))
            .unwrap();
        db.test_add_pending_delete(Path::new("/tmp/pending-file"), 13);
        db.upsert_quick_reply(&QuickReply {
            id: "q1".into(),
            shortcut: "hi".into(),
            message: "Hello".into(),
            keywords: Vec::new(),
            count: 0,
        })
        .unwrap();
        db.set_chat_favorite(&chat_id, true).unwrap();
        db.save_deferred_chat_flags(
            &ChatId::new("deferred"),
            &crate::storage::StoredChatFlags {
                pinned: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        db.set_contact_disappearing_default(&UserId::new("u"), 86_400, 16)
            .unwrap();
        db.save_incoming_scheduled_envelope(&crate::storage::IncomingScheduledEnvelope {
            reveal_key_id: "env-1".into(),
            chat_id: chat_id.clone(),
            message_id: MessageId::new("env-m1"),
            sender_id: UserId::new("u"),
            sender_name: "Ana".into(),
            wire_sender: None,
            outgoing: false,
            timestamp: 16,
            scheduled_at: 200,
            raw_proto: vec![1, 2],
            created_at: 16,
        })
        .unwrap();
        db.save_pending_scheduled_reveal(&crate::storage::PendingScheduledReveal {
            reveal_key_id: "rev-1".into(),
            chat_id: Some(chat_id.clone()),
            reveal_key: vec![3; 32],
            scheduled_at: Some(200),
            created_at: 16,
        })
        .unwrap();
        db.add_pending_read_receipt(&chat_id, Some("u@lid"), &["m1".into()], 16)
            .unwrap();
        db.add_pending_unread_mark(&chat_id, 16).unwrap();
        db.upsert_community_comment(&CommentItem {
            id: MessageId::new("cm1"),
            chat_id: chat_id.clone(),
            parent_message_id: message_id.clone(),
            sender_id: UserId::new("u"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 16,
            text: "hi".into(),
        })
        .unwrap();
        db.enqueue_offline_action(
            &chat_id,
            &crate::storage::OfflineActionKind::SendMessage {
                message_id: message_id.clone(),
            },
            17,
        )
        .unwrap();
        for table in [
            "chats",
            "labels",
            "chat_labels",
            "favorite_chats",
            "deferred_chat_flags",
            "contact_disappearing_defaults",
            "incoming_scheduled_envelopes",
            "pending_scheduled_reveals",
            "pending_read_receipts",
            "pending_unread_marks",
            "community_comments",
            "offline_queue",
            "messages",
            "message_labels",
            "drafts",
            "chat_themes",
            "scheduled_messages",
            "message_secrets",
            "message_reactions",
            "message_receipts",
            "contacts",
            "groups",
            "lid_pn_map",
            "pending_mutations",
            "history_sync_staging",
            "status_items",
            "status_mutes",
            "status_viewers",
            "call_logs",
            "pending_file_deletes",
            "quick_replies",
            "account_meta",
        ] {
            assert!(db.test_count(table) > 0, "table {table} was not seeded");
        }
        db.clear_account_data().unwrap();
        let conn = db.conn();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let surviving = [
            "settings",
            "sqlite_sequence",
            "messages_fts_config",
            "messages_fts_data",
            "messages_fts_content",
            "messages_fts_docsize",
            "messages_fts_idx",
        ];
        for table in tables {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                    row.get(0)
                })
                .unwrap();
            if surviving.contains(&table.as_str()) {
                continue;
            }
            if table == "account_meta" {
                assert_eq!(count, 1);
                continue;
            }
            assert_eq!(count, 0, "table {table} still has {count} rows after wipe");
        }
        let settings: i64 = conn
            .query_row("SELECT COUNT(*) FROM settings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(settings, 1);
        drop(conn);
        assert_eq!(db.get_account_owner().unwrap(), None);
        assert!(db.get_wipe_pending().unwrap());
        db.set_wipe_pending(false).unwrap();
        assert!(!db.get_wipe_pending().unwrap());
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
