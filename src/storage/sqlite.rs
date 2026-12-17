use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{
    ChatStore, HistoryExistingUpdate, PendingMutation, PendingMutationKind, Result,
    StagedHistoryChunk, StagedHistoryKey, StagedHistoryMeta, StagedHistoryNotification,
    StorageError, fts5_query,
};
use crate::domain::{
    AppSettings, CallDirection, CallOutcome, CallRecord, ChatFilter, ChatId, ChatLabel, ChatSummary,
    ContactInfo, GroupInfo, LinkPreview, MediaPreview, MediaStatus, MessageCursor, MessageId,
    MessageItem, MessageKind, MessageReceiptEntry, Reaction, ReceiptState, SearchHit,
    SearchMediaFilter, StatusContent, StatusItem, UserId, message_urls,
};

const SCHEMA_VERSION: u32 = 17;

const SCHEMA_V1: &str = "
CREATE TABLE chats (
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
    archived              INTEGER NOT NULL,
    last_sender           TEXT,
    last_media            TEXT,
    ephemeral_expiration  INTEGER NOT NULL DEFAULT 0,
    pinned_message_id     TEXT,
    pinned_until          INTEGER,
    is_favorite           INTEGER NOT NULL DEFAULT 0,
    is_locked             INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX chats_order ON chats (archived, pinned DESC, last_message_ts DESC, id);

CREATE TABLE labels (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    color       INTEGER NOT NULL DEFAULT 0,
    order_index INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE chat_labels (
    chat_id  TEXT NOT NULL,
    label_id TEXT NOT NULL,
    PRIMARY KEY (chat_id, label_id)
);
CREATE INDEX chat_labels_by_label ON chat_labels (label_id);

CREATE TABLE messages (
    row_id               INTEGER PRIMARY KEY,
    chat_id              TEXT NOT NULL,
    id                   TEXT NOT NULL,
    timestamp            INTEGER NOT NULL,
    sender_id            TEXT NOT NULL,
    sender_name          TEXT NOT NULL,
    outgoing             INTEGER NOT NULL,
    kind_json            TEXT NOT NULL,
    reply_json           TEXT,
    receipt              TEXT NOT NULL,
    edited               INTEGER NOT NULL,
    deleted              INTEGER NOT NULL,
    starred              INTEGER NOT NULL,
    forwarded            INTEGER NOT NULL DEFAULT 0,
    media_local_path     TEXT,
    media_thumbnail_path TEXT,
    media_status_json    TEXT,
    raw_proto            BLOB,
    wire_sender          TEXT,
    mentions_json        TEXT,
    view_once            INTEGER NOT NULL DEFAULT 0,
    view_once_opened     INTEGER NOT NULL DEFAULT 0,
    kept                 INTEGER NOT NULL DEFAULT 0,
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
    link_preview_json    TEXT,
    UNIQUE (chat_id, id)
);
CREATE INDEX messages_page ON messages (chat_id, timestamp, id);
CREATE INDEX messages_irreplaceable_media
    ON messages (media_local_path)
    WHERE media_local_path IS NOT NULL AND raw_proto IS NULL;
CREATE INDEX messages_replies
    ON messages (chat_id)
    WHERE reply_json IS NOT NULL;
CREATE INDEX messages_starred
    ON messages (starred, timestamp DESC)
    WHERE starred = 1;

CREATE TABLE message_secrets (
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    secret     BLOB NOT NULL,
    PRIMARY KEY (chat_id, message_id)
);

CREATE TABLE message_reactions (
    chat_id     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    sender_id   TEXT NOT NULL,
    emoji       TEXT NOT NULL,
    sender_name TEXT,
    PRIMARY KEY (chat_id, message_id, sender_id),
    FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
);

CREATE TABLE message_receipts (
    chat_id      TEXT NOT NULL,
    message_id   TEXT NOT NULL,
    user_id      TEXT NOT NULL,
    delivered_at INTEGER,
    read_at      INTEGER,
    played_at    INTEGER,
    PRIMARY KEY (chat_id, message_id, user_id),
    FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
);

CREATE VIRTUAL TABLE messages_fts USING fts5 (
    chat_id UNINDEXED,
    message_id UNINDEXED,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
    DELETE FROM messages_fts WHERE rowid = old.row_id;
END;

CREATE TABLE contacts (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
CREATE TABLE groups (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
CREATE TABLE lid_pn_map (
    lid TEXT PRIMARY KEY NOT NULL,
    pn  TEXT NOT NULL
);

CREATE TABLE pending_mutations (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id    TEXT NOT NULL,
    target_id  TEXT NOT NULL,
    author_id  TEXT NOT NULL,
    from_me    INTEGER NOT NULL,
    timestamp  INTEGER NOT NULL,
    kind_json  TEXT NOT NULL
);
CREATE INDEX pending_mutations_target ON pending_mutations (chat_id, target_id, seq);

CREATE TABLE history_sync_staging (
    chat              TEXT NOT NULL,
    sender            TEXT NOT NULL,
    id                TEXT NOT NULL,
    sync_type         INTEGER,
    chunk_order       INTEGER,
    progress          INTEGER,
    session_id        TEXT,
    notification      BLOB,
    notification_hash TEXT,
    compressed        BLOB,
    compressed_hash   TEXT,
    ingested          INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL,
    PRIMARY KEY (chat, sender, id)
);
CREATE INDEX history_sync_staging_pending
    ON history_sync_staging (ingested, created_at);
CREATE INDEX history_sync_staging_hash
    ON history_sync_staging (compressed_hash);

CREATE TABLE status_items (
    id           TEXT PRIMARY KEY NOT NULL,
    author_id    TEXT NOT NULL,
    author_name  TEXT NOT NULL,
    wire_author  TEXT,
    outgoing     INTEGER NOT NULL DEFAULT 0,
    timestamp    INTEGER NOT NULL,
    content_json TEXT NOT NULL,
    viewed       INTEGER NOT NULL DEFAULT 0,
    raw_proto    BLOB
);
CREATE INDEX status_items_author_ts ON status_items (author_id, timestamp);
CREATE TABLE status_mutes (
    user_id TEXT PRIMARY KEY NOT NULL,
    muted   INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE call_logs (
    call_id           TEXT PRIMARY KEY NOT NULL,
    peer_id           TEXT NOT NULL,
    peer_name         TEXT NOT NULL,
    chat_id           TEXT,
    direction         TEXT NOT NULL,
    is_video          INTEGER NOT NULL DEFAULT 0,
    is_group          INTEGER NOT NULL DEFAULT 0,
    outcome           TEXT NOT NULL,
    started_at        INTEGER NOT NULL,
    duration_secs     INTEGER,
    participants_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX call_logs_started_at ON call_logs(started_at DESC);
";

const CHAT_COLUMNS: &str = "id, kind, title, avatar_path, initials, last_message_preview, \
     last_message_ts, last_message_outgoing, last_receipt, unread_count, pinned, muted_until, \
     archived, last_sender, last_media, ephemeral_expiration, pinned_message_id, pinned_until, \
     is_favorite, is_locked";

const MESSAGE_COLUMNS: &str = "chat_id, id, timestamp, sender_id, sender_name, outgoing, \
     kind_json, reply_json, receipt, edited, deleted, starred, media_local_path, \
     media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once, \
     view_once_opened, kept, ephemeral_expiration, link_preview_json";

const MARK_START: char = '\u{1}';
const MARK_END: char = '\u{2}';

pub struct SqliteChatStore {
    conn: Mutex<Connection>,
}

impl SqliteChatStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let store = Self::init(Connection::open(path)?)?;
        crate::desktop::restrict_database_files(path);
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(5000))?;
        check_version(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16384;
             PRAGMA mmap_size = 67108864;",
        )?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = check_version(&tx)?;
        if version == 0 {
            tx.execute_batch(SCHEMA_V1)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        } else {
            if version < 3 {
                migrate_v2_to_v3(&tx)?;
            }
            if version < 2 {
                migrate_v1_to_v2(&tx)?;
            }
            if version < 4 {
                migrate_v3_to_v4(&tx)?;
            }
            if version < 5 {
                migrate_v4_to_v5(&tx)?;
            }
            if version < 6 {
                migrate_v5_to_v6(&tx)?;
            }
            if version < 7 {
                migrate_v6_to_v7(&tx)?;
            }
            if version < 8 {
                migrate_v7_to_v8(&tx)?;
            }
            if version < 9 {
                migrate_v8_to_v9(&tx)?;
            }
            if version < 10 {
                migrate_v9_to_v10(&tx)?;
            }
            if version < 11 {
                migrate_v10_to_v11(&tx)?;
            }
            if version < 12 {
                migrate_v11_to_v12(&tx)?;
            }
            if version < 13 {
                migrate_v11_to_v12_chat_and_message_meta(&tx)?;
            }
            if version < 14 {
                migrate_v13_to_v14_message_receipts(&tx)?;
            }
            if version < 15 {
                migrate_v14_to_v15_favorites_labels_lock(&tx)?;
            }
            if version < 16 {
                migrate_v15_to_v16_status_tables(&tx)?;
            }
            if version < 17 {
                migrate_v16_to_v17_call_logs(&tx)?;
            }
            if version < SCHEMA_VERSION {
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
        }
        tx.execute(
            "UPDATE messages
             SET media_status_json = '\"NotDownloaded\"'
             WHERE media_status_json LIKE '{\"Downloading\":%'",
            [],
        )?;
        tx.commit()?;
        conn.set_prepared_statement_cache_capacity(64);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    fn update_message_column(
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

    fn update_chat_column(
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

impl ChatStore for SqliteChatStore {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()> {
        write_chat(&self.conn(), chat)
    }

    fn upsert_messages_with_raw(
        &self,
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
    ) -> Result<()> {
        self.with_tx(|tx| {
            for message in messages {
                write_message(tx, message)?;
            }
            if let Some(chat) = messages.first().map(|m| &m.chat_id) {
                let mut stmt = tx.prepare_cached(
                    "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                )?;
                for (id, bytes) in raw {
                    stmt.execute(params![chat.0, id.0, bytes])?;
                }
            }
            Ok(())
        })
    }

    fn save_message_with_chat(
        &self,
        message: &MessageItem,
        raw: Option<&[u8]>,
        chat: &ChatSummary,
    ) -> Result<()> {
        self.with_tx(|tx| {
            write_message(tx, message)?;
            if let Some(raw) = raw {
                tx.prepare_cached(
                    "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                )?
                .execute(params![message.chat_id.0, message.id.0, raw])?;
            }
            write_chat(tx, chat)
        })
    }

    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
        let conn = self.conn();
        let mut chats = match &filter {
            ChatFilter::All => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 0 AND is_locked = 0
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Unread => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats
                     WHERE archived = 0 AND is_locked = 0 AND unread_count > 0
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Groups => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats
                     WHERE archived = 0 AND is_locked = 0 AND kind = '\"Group\"'
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Archived => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 1 AND is_locked = 0
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Favorites => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats
                     WHERE is_favorite = 1 AND archived = 0 AND is_locked = 0
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Locked => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats WHERE is_locked = 1
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [], chat_from_row)?
            }
            ChatFilter::Label(label_id) => {
                let sql = format!(
                    "SELECT {CHAT_COLUMNS} FROM chats
                     WHERE id IN (SELECT chat_id FROM chat_labels WHERE label_id = ?1)
                       AND archived = 0 AND is_locked = 0
                     ORDER BY pinned DESC, last_message_ts DESC, id"
                );
                query_rows(&conn, &sql, [label_id.as_str()], chat_from_row)?
            }
        };
        attach_label_ids(&conn, &mut chats)?;
        Ok(chats)
    }

    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>> {
        let conn = self.conn();
        let sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1");
        let mut chats = query_rows(&conn, &sql, [&chat.0], chat_from_row)?;
        attach_label_ids(&conn, &mut chats)?;
        Ok(chats.pop())
    }

    fn delete_chat(&self, chat: &ChatId) -> Result<bool> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM pending_mutations WHERE chat_id = ?1",
                [&chat.0],
            )?;
            tx.execute("DELETE FROM message_secrets WHERE chat_id = ?1", [&chat.0])?;
            tx.execute("DELETE FROM message_reactions WHERE chat_id = ?1", [&chat.0])?;
            tx.execute("DELETE FROM message_receipts WHERE chat_id = ?1", [&chat.0])?;
            tx.execute("DELETE FROM chat_labels WHERE chat_id = ?1", [&chat.0])?;
            tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&chat.0])?;
            Ok(tx.execute("DELETE FROM chats WHERE id = ?1", [&chat.0])? > 0)
        })
    }

    fn merge_chat_atomic(
        &self,
        from: &ChatId,
        into: &ChatId,
    ) -> Result<Option<(ChatSummary, bool)>> {
        if from == into {
            return Ok(None);
        }
        self.with_tx(|tx| {
            let chat_sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1");
            let Some(mut old) = tx
                .query_row(&chat_sql, [&from.0], |row| Ok(chat_from_row(row)))
                .optional()?
                .transpose()?
            else {
                return Ok(None);
            };
            let mut existing_target = tx
                .query_row(&chat_sql, [&into.0], |row| Ok(chat_from_row(row)))
                .optional()?
                .transpose()?;
            old.label_ids = label_ids_for_chat(tx, &from.0)?;
            if let Some(chat) = existing_target.as_mut() {
                chat.label_ids = label_ids_for_chat(tx, &into.0)?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO chat_labels (chat_id, label_id)
                 SELECT ?2, label_id FROM chat_labels WHERE chat_id = ?1",
                params![&from.0, &into.0],
            )?;
            tx.execute("DELETE FROM chat_labels WHERE chat_id = ?1", [&from.0])?;
            let msgs_sql = format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 ORDER BY timestamp, id"
            );
            let source_msgs = query_messages(tx, &msgs_sql, [&from.0])?;
            let mut moved_any = false;
            let mut dup_unread: u32 = 0;
            for mut message in source_msgs {
                let extra: Option<(Option<Vec<u8>>, Option<String>)> = tx
                    .query_row(
                        "SELECT raw_proto, wire_sender FROM messages WHERE chat_id = ?1 AND id = ?2",
                        [&from.0, &message.id.0],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let (raw, wire) = extra.unwrap_or((None, None));
                message.chat_id = into.clone();
                if message.sender_id.as_str() == from.as_str() {
                    message.sender_id = UserId::new(into.as_str());
                }
                for reaction in &mut message.reactions {
                    if reaction.sender_id.as_str() == from.as_str() {
                        reaction.sender_id = UserId::new(into.as_str());
                    }
                }
                if let Some(existing) = read_message(tx, into, &message.id)? {
                    if !message.outgoing && message.receipt != ReceiptState::Read {
                        dup_unread = dup_unread.saturating_add(1);
                    }
                    reconcile_duplicate_message(tx, into, &message, &existing, raw.as_deref())?;
                    backfill_media_from(tx, from, into, &message.id)?;
                    continue;
                }
                write_message(tx, &message)?;
                moved_any = true;
                if let Some(raw) = raw {
                    tx.execute(
                        "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                        params![&into.0, &message.id.0, raw],
                    )?;
                }
                if let Some(wire) = wire {
                    tx.execute(
                        "UPDATE messages SET wire_sender = ?3 WHERE chat_id = ?1 AND id = ?2",
                        params![&into.0, &message.id.0, wire],
                    )?;
                }
            }
            tx.execute(
                "UPDATE pending_mutations SET chat_id = ?2 WHERE chat_id = ?1",
                params![&from.0, &into.0],
            )?;
            tx.execute(
                "UPDATE pending_mutations SET author_id = ?2 WHERE author_id = ?1",
                params![&from.0, &into.0],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO message_secrets (chat_id, message_id, secret)
                 SELECT ?2, message_id, secret FROM message_secrets WHERE chat_id = ?1",
                params![&from.0, &into.0],
            )?;
            tx.execute(
                "INSERT INTO message_receipts
                     (chat_id, message_id, user_id, delivered_at, read_at, played_at)
                 SELECT ?2, message_id, user_id, delivered_at, read_at, played_at
                 FROM message_receipts WHERE chat_id = ?1
                 ON CONFLICT (chat_id, message_id, user_id) DO UPDATE SET
                     delivered_at = CASE
                         WHEN message_receipts.delivered_at IS NULL THEN excluded.delivered_at
                         WHEN excluded.delivered_at IS NULL THEN message_receipts.delivered_at
                         ELSE MIN(message_receipts.delivered_at, excluded.delivered_at)
                     END,
                     read_at = CASE
                         WHEN message_receipts.read_at IS NULL THEN excluded.read_at
                         WHEN excluded.read_at IS NULL THEN message_receipts.read_at
                         ELSE MIN(message_receipts.read_at, excluded.read_at)
                     END,
                     played_at = CASE
                         WHEN message_receipts.played_at IS NULL THEN excluded.played_at
                         WHEN excluded.played_at IS NULL THEN message_receipts.played_at
                         ELSE MIN(message_receipts.played_at, excluded.played_at)
                     END",
                params![&from.0, &into.0],
            )?;
            let merged = merge_chat_summaries(old, existing_target, into, dup_unread);
            write_chat(tx, &merged)?;
            tx.execute("DELETE FROM message_secrets WHERE chat_id = ?1", [&from.0])?;
            tx.execute("DELETE FROM message_reactions WHERE chat_id = ?1", [&from.0])?;
            tx.execute("DELETE FROM message_receipts WHERE chat_id = ?1", [&from.0])?;
            tx.execute("DELETE FROM messages_fts WHERE chat_id = ?1", [&from.0])?;
            tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&from.0])?;
            tx.execute("DELETE FROM chats WHERE id = ?1", [&from.0])?;
            Ok(Some((merged, moved_any)))
        })
    }

    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT row_id, id FROM messages
                 WHERE chat_id = ?1 AND timestamp <= ?2 AND (?3 = 1 OR starred = 0)",
            )?;
            let victims: Vec<(i64, String)> = stmt
                .query_map(params![&chat.0, up_to_ts, delete_starred], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            drop(stmt);
            for (row_id, msg_id) in &victims {
                tx.execute(
                    "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
                    [&chat.0, msg_id],
                )?;
                tx.execute(
                    "DELETE FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
                    [&chat.0, msg_id],
                )?;
                tx.execute(
                    "DELETE FROM message_receipts WHERE chat_id = ?1 AND message_id = ?2",
                    [&chat.0, msg_id],
                )?;
                tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
                tx.execute("DELETE FROM messages WHERE row_id = ?1", [row_id])?;
            }
            Ok(victims.len())
        })
    }

    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool> {
        self.update_chat_column("pinned", chat, pinned)
    }

    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool> {
        self.update_chat_column("muted_until", chat, until)
    }

    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool> {
        self.update_chat_column("archived", chat, archived)
    }

    fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool> {
        self.update_chat_column("is_favorite", chat, favorite)
    }

    fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("UPDATE chats SET is_favorite = 0", [])?;
            let mut stmt =
                tx.prepare_cached("UPDATE chats SET is_favorite = 1 WHERE id = ?1")?;
            for chat in chats {
                stmt.execute([&chat.0])?;
            }
            Ok(())
        })
    }

    fn set_chat_locked(&self, chat: &ChatId, locked: bool) -> Result<bool> {
        self.update_chat_column("is_locked", chat, locked)
    }

    fn list_labels(&self) -> Result<Vec<ChatLabel>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, color, order_index FROM labels
             ORDER BY order_index ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ChatLabel {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                order_index: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn upsert_label(&self, label: &ChatLabel) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT OR REPLACE INTO labels (id, name, color, order_index)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![label.id, label.name, label.color, label.order_index])?;
        Ok(())
    }

    fn delete_label(&self, label_id: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM chat_labels WHERE label_id = ?1", [label_id])?;
            tx.execute("DELETE FROM labels WHERE id = ?1", [label_id])?;
            Ok(())
        })
    }

    fn set_chat_label(&self, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()> {
        if labeled {
            self.conn()
                .prepare_cached(
                    "INSERT OR IGNORE INTO chat_labels (chat_id, label_id) VALUES (?1, ?2)",
                )?
                .execute(params![&chat.0, label_id])?;
        } else {
            self.conn()
                .prepare_cached(
                    "DELETE FROM chat_labels WHERE chat_id = ?1 AND label_id = ?2",
                )?
                .execute(params![&chat.0, label_id])?;
        }
        Ok(())
    }

    fn replace_labels_snapshot(
        &self,
        labels: &[ChatLabel],
        memberships: &[(ChatId, String)],
    ) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM chat_labels", [])?;
            tx.execute("DELETE FROM labels", [])?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR REPLACE INTO labels (id, name, color, order_index)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                for label in labels {
                    stmt.execute(params![
                        label.id,
                        label.name,
                        label.color,
                        label.order_index
                    ])?;
                }
            }
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR IGNORE INTO chat_labels (chat_id, label_id) VALUES (?1, ?2)",
                )?;
                for (chat, label_id) in memberships {
                    stmt.execute(params![&chat.0, label_id])?;
                }
            }
            Ok(())
        })
    }

    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        self.update_chat_column("unread_count", chat, count)
    }

    fn set_chat_ephemeral(&self, chat: &ChatId, secs: u32) -> Result<bool> {
        self.update_chat_column("ephemeral_expiration", chat, secs)
    }

    fn set_chat_pinned_message(
        &self,
        chat: &ChatId,
        id: Option<&MessageId>,
        until: Option<i64>,
    ) -> Result<bool> {
        let updated = self.conn().prepare_cached(
            "UPDATE chats SET pinned_message_id = ?2, pinned_until = ?3 WHERE id = ?1",
        )?
        .execute(params![chat.0, id.map(MessageId::as_str), until])?;
        Ok(updated > 0)
    }

    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        self.upsert_messages(std::slice::from_ref(message))
    }

    fn replace_message(&self, message: &MessageItem) -> Result<()> {
        self.with_tx(|tx| write_message_as(tx, message, WriteMode::Replace))
    }

    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()> {
        self.with_tx(|tx| {
            for message in messages {
                write_message(tx, message)?;
            }
            Ok(())
        })
    }

    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        older_than(&self.conn(), chat, before, limit)
    }

    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let conn = self.conn();
        let Some(target) = read_message(&conn, chat, id)? else {
            return Ok(Vec::new());
        };
        if limit == 0 {
            return Ok(Vec::new());
        }
        let cursor = target.cursor();
        let mut older = older_than(&conn, chat, Some(&cursor), limit - 1)?;
        let mut newer = query_messages(
            &conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE chat_id = ?1 AND (timestamp, id) > (?2, ?3)
                 ORDER BY timestamp, id LIMIT ?4"
            ),
            params![chat.0, cursor.timestamp, cursor.id.0, sql_limit(limit - 1)],
        )?;
        let half = (limit - 1) / 2;
        let take_older = older.len().min(half.max(limit - 1 - newer.len()));
        newer.truncate(limit - 1 - take_older);
        let mut page = older.split_off(older.len() - take_older);
        page.push(target);
        page.append(&mut newer);
        Ok(page)
    }

    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        read_message(&self.conn(), chat, id)
    }

    fn get_messages_by_ids(
        &self,
        chat: &ChatId,
        ids: &[MessageId],
    ) -> Result<HashMap<MessageId, MessageItem>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.conn();
        let mut out = HashMap::new();
        for chunk in ids.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE chat_id = ? AND id IN ({placeholders})"
            );
            let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            params_vec.push(&chat.0);
            for id in chunk {
                params_vec.push(&id.0);
            }
            let mut messages = query_rows(
                &conn,
                &sql,
                rusqlite::params_from_iter(params_vec),
                message_from_row,
            )?;
            attach_reactions(&conn, &mut messages)?;
            for message in messages {
                out.insert(message.id.clone(), message);
            }
        }
        Ok(out)
    }

    fn commit_history_conversation(
        &self,
        chat: &ChatId,
        existing_updates: &[HistoryExistingUpdate],
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
        wire_senders: &[(MessageId, String)],
    ) -> Result<Vec<MessageId>> {
        self.with_tx(|tx| {
            let mut changed = Vec::new();
            {
                let mut star_stmt = tx.prepare_cached(
                    "UPDATE messages SET starred = 1 WHERE chat_id = ?1 AND id = ?2",
                )?;
                for update in existing_updates {
                    let mut did_change = false;
                    if let Some(timestamp) = update.timestamp {
                        did_change |=
                            update_message_timestamp_in_tx(tx, chat, &update.id, timestamp)?;
                    }
                    if update.mark_deleted {
                        did_change |= mark_deleted_in_tx(tx, chat, &update.id)?;
                    }
                    if update.mark_starred {
                        did_change |= star_stmt.execute(params![&chat.0, &update.id.0])? > 0;
                    }
                    if let Some(receipt) = update.receipt {
                        did_change |= update_receipt_in_tx(tx, chat, &update.id, receipt)?;
                    }
                    if did_change {
                        changed.push(update.id.clone());
                    }
                }
            }
            for message in messages {
                write_message(tx, message)?;
            }
            if !raw.is_empty() {
                let mut stmt = tx.prepare_cached(
                    "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                )?;
                for (id, bytes) in raw {
                    stmt.execute(params![chat.0, id.0, bytes])?;
                }
            }
            if !wire_senders.is_empty() {
                let mut stmt = tx.prepare_cached(
                    "UPDATE messages SET wire_sender = ?3 WHERE chat_id = ?1 AND id = ?2",
                )?;
                for (id, sender) in wire_senders {
                    stmt.execute(params![chat.0, id.0, sender])?;
                }
            }
            Ok(changed)
        })
    }

    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, &id.0],
            )?;
            tx.execute(
                "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, &id.0],
            )?;
            tx.execute(
                "DELETE FROM message_receipts WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, &id.0],
            )?;
            let changed = tx.execute(
                "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&chat.0, &id.0],
            )?;
            Ok(changed > 0)
        })
    }

    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.with_tx(|tx| mark_deleted_in_tx(tx, chat, id))
    }

    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool> {
        self.with_tx(|tx| {
            let stored: Option<(i64, String, bool)> = tx
                .query_row(
                    "SELECT row_id, kind_json, deleted FROM messages WHERE chat_id = ?1 AND id = ?2",
                    [&chat.0, &id.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((row_id, kind_json, deleted)) = stored else {
                return Ok(false);
            };
            let mut kind: MessageKind = serde_json::from_str(&kind_json)?;
            if !apply_body_edit(&mut kind, body) {
                return Ok(true);
            }
            tx.execute(
                "UPDATE messages SET kind_json = ?2, edited = 1 WHERE row_id = ?1",
                params![row_id, to_json(&kind)?],
            )?;
            reindex(tx, row_id, chat, id, &kind, deleted)?;
            Ok(true)
        })
    }

    fn update_message_kind(
        &self,
        chat: &ChatId,
        id: &MessageId,
        kind: &MessageKind,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let stored: Option<(i64, bool)> = tx
                .query_row(
                    "SELECT row_id, deleted FROM messages WHERE chat_id = ?1 AND id = ?2",
                    [&chat.0, &id.0],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((row_id, deleted)) = stored else {
                return Ok(false);
            };
            let mut kind = kind.clone();
            let media = take_media_columns(&mut kind);
            tx.execute(
                "UPDATE messages SET kind_json = ?2,
                     media_local_path = COALESCE(?3, media_local_path),
                     media_thumbnail_path = COALESCE(?4, media_thumbnail_path),
                     media_status_json = COALESCE(?5, media_status_json)
                 WHERE row_id = ?1",
                params![
                    row_id,
                    to_json(&kind)?,
                    path_text(media.local_path.as_deref())?,
                    path_text(media.thumbnail_path.as_deref())?,
                    media.status.as_ref().map(to_json).transpose()?,
                ],
            )?;
            reindex(tx, row_id, chat, id, &kind, deleted)?;
            Ok(true)
        })
    }

    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool> {
        self.with_tx(|tx| update_message_timestamp_in_tx(tx, chat, id, timestamp))
    }

    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool> {
        self.with_tx(|tx| update_receipt_in_tx(tx, chat, id, receipt))
    }

    fn record_message_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let exists = tx
                .prepare_cached("SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2")?
                .exists([&chat.0, &id.0])?;
            if !exists {
                return Ok(false);
            }
            let existing: Option<(Option<i64>, Option<i64>, Option<i64>)> = tx
                .query_row(
                    "SELECT delivered_at, read_at, played_at FROM message_receipts
                     WHERE chat_id = ?1 AND message_id = ?2 AND user_id = ?3",
                    [&chat.0, &id.0, &user.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let (mut delivered_at, mut read_at, mut played_at) =
                existing.unwrap_or((None, None, None));
            match receipt {
                ReceiptState::Delivered => {
                    delivered_at = earlier_receipt(delivered_at, at);
                }
                ReceiptState::Read => {
                    read_at = earlier_receipt(read_at, at);
                }
                _ => {}
            }
            if played {
                played_at = earlier_receipt(played_at, at);
            }
            let next = (delivered_at, read_at, played_at);
            if next == (None, None, None) {
                return Ok(false);
            }
            if existing == Some(next) {
                return Ok(true);
            }
            tx.execute(
                "INSERT INTO message_receipts
                     (chat_id, message_id, user_id, delivered_at, read_at, played_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (chat_id, message_id, user_id) DO UPDATE SET
                     delivered_at = excluded.delivered_at,
                     read_at = excluded.read_at,
                     played_at = excluded.played_at",
                params![
                    &chat.0,
                    &id.0,
                    &user.0,
                    delivered_at,
                    read_at,
                    played_at
                ],
            )?;
            Ok(true)
        })
    }

    fn list_message_receipts(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Vec<MessageReceiptEntry>> {
        query_rows(
            &self.conn(),
            "SELECT user_id, delivered_at, read_at, played_at FROM message_receipts
             WHERE chat_id = ?1 AND message_id = ?2 ORDER BY user_id",
            [&chat.0, &id.0],
            |row| {
                Ok(MessageReceiptEntry {
                    user_id: UserId(row.get(0)?),
                    user_name: None,
                    delivered_at: row.get(1)?,
                    read_at: row.get(2)?,
                    played_at: row.get(3)?,
                })
            },
        )
    }

    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let pending_json = to_json(&ReceiptState::Pending)?;
        let sent_json = to_json(&ReceiptState::Sent)?;
        let failed_json = to_json(&ReceiptState::Failed)?;
        let updated = self.conn().execute(
            "UPDATE messages SET receipt = ?3
             WHERE chat_id = ?1 AND id = ?2 AND outgoing = 1 AND receipt IN (?4, ?5)",
            params![&chat.0, &id.0, &failed_json, &pending_json, &sent_json],
        )?;
        Ok(updated > 0)
    }

    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize> {
        let read_json = to_json(&ReceiptState::Read)?;
        let updated = self.conn().execute(
            "UPDATE messages SET receipt = ?2
             WHERE chat_id = ?1 AND outgoing = 0 AND receipt != ?2",
            params![&chat.0, &read_json],
        )?;
        Ok(updated)
    }

    fn fail_all_pending_outgoing(&self) -> Result<usize> {
        let pending_json = to_json(&ReceiptState::Pending)?;
        let failed_json = to_json(&ReceiptState::Failed)?;
        self.with_tx(|tx| {
            let updated = tx.execute(
                "UPDATE messages SET receipt = ?2 WHERE outgoing = 1 AND receipt = ?1",
                params![&pending_json, &failed_json],
            )?;
            tx.execute(
                "UPDATE chats SET last_receipt = ?2 WHERE last_message_outgoing = 1 AND last_receipt = ?1",
                params![&pending_json, &failed_json],
            )?;
            Ok(updated)
        })
    }

    fn save_pending_mutation(&self, mutation: &PendingMutation) -> Result<()> {
        let kind_json = to_json(&mutation.kind)?;
        self.with_tx(|tx| {
            let exists = tx
                .prepare_cached(
                    "SELECT 1 FROM pending_mutations
                     WHERE chat_id = ?1 AND target_id = ?2 AND author_id = ?3
                       AND from_me = ?4 AND kind_json = ?5",
                )?
                .exists(params![
                    mutation.chat_id.0,
                    mutation.target_id.0,
                    mutation.author_id.0,
                    mutation.from_me,
                    &kind_json,
                ])?;
            if !exists {
                tx.execute(
                    "INSERT INTO pending_mutations
                         (chat_id, target_id, author_id, from_me, timestamp, kind_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        mutation.chat_id.0,
                        mutation.target_id.0,
                        mutation.author_id.0,
                        mutation.from_me,
                        mutation.timestamp,
                        &kind_json,
                    ],
                )?;
            }
            Ok(())
        })
    }

    fn take_pending_mutations(
        &self,
        chat: &ChatId,
        target: &MessageId,
    ) -> Result<Vec<PendingMutation>> {
        self.with_tx(|tx| {
            let mutations = {
                let mut stmt = tx.prepare(
                    "SELECT author_id, from_me, timestamp, kind_json FROM pending_mutations
                     WHERE chat_id = ?1 AND target_id = ?2
                     ORDER BY timestamp ASC, seq ASC",
                )?;
                let rows = stmt.query_map([&chat.0, &target.0], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })?;
                let mut mutations = Vec::new();
                for row in rows {
                    let (author_id, from_me, timestamp, kind_json) = row?;
                    mutations.push(PendingMutation {
                        chat_id: chat.clone(),
                        target_id: target.clone(),
                        author_id: UserId::new(author_id),
                        from_me,
                        timestamp,
                        kind: serde_json::from_str::<PendingMutationKind>(&kind_json)?,
                    });
                }
                mutations
            };
            tx.execute(
                "DELETE FROM pending_mutations WHERE chat_id = ?1 AND target_id = ?2",
                [&chat.0, &target.0],
            )?;
            Ok(mutations)
        })
    }

    fn prune_pending_mutations_before(&self, cutoff_ts: i64) -> Result<usize> {
        let deleted = self.conn().execute(
            "DELETE FROM pending_mutations WHERE timestamp > 0 AND timestamp < ?1",
            [cutoff_ts],
        )?;
        Ok(deleted)
    }

    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool> {
        self.with_tx(|tx| {
            let exists = tx
                .prepare_cached("SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2")?
                .exists([&chat.0, &id.0])?;
            if !exists {
                return Ok(false);
            }
            if reaction.emoji.is_empty() {
                tx.execute(
                    "DELETE FROM message_reactions
                     WHERE chat_id = ?1 AND message_id = ?2 AND sender_id = ?3",
                    [&chat.0, &id.0, &reaction.sender_id.0],
                )?;
            } else {
                write_reaction(tx, chat, id, reaction)?;
            }
            Ok(true)
        })
    }

    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool> {
        self.update_message_column("starred", chat, id, starred)
    }

    fn set_message_kept(&self, chat: &ChatId, id: &MessageId, kept: bool) -> Result<bool> {
        self.update_message_column("kept", chat, id, kept)
    }

    fn mark_view_once_opened(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.update_message_column("view_once_opened", chat, id, true)
    }

    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool> {
        self.update_message_column("raw_proto", chat, id, raw)
    }

    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        let raw: Option<Option<Vec<u8>>> = self
            .conn()
            .query_row(
                "SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&chat.0, &id.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.flatten())
    }

    fn set_message_secret(&self, chat: &ChatId, id: &MessageId, secret: &[u8]) -> Result<bool> {
        let changed = self.conn().execute(
            "INSERT INTO message_secrets (chat_id, message_id, secret) VALUES (?1, ?2, ?3)
             ON CONFLICT (chat_id, message_id) DO UPDATE SET secret = excluded.secret",
            params![&chat.0, &id.0, secret],
        )?;
        Ok(changed > 0)
    }

    fn get_message_secret(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        let secret: Option<Vec<u8>> = self
            .conn()
            .query_row(
                "SELECT secret FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, &id.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(secret)
    }

    fn upsert_lid_pn(&self, lid: &str, pn: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO lid_pn_map (lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
            params![lid, pn],
        )?;
        Ok(())
    }

    fn load_lid_pn_map(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached("SELECT lid, pn FROM lid_pn_map")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn set_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &str) -> Result<bool> {
        self.update_message_column("wire_sender", chat, id, sender)
    }

    fn get_wire_sender(&self, chat: &ChatId, id: &MessageId) -> Result<Option<String>> {
        let sender: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT wire_sender FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&chat.0, &id.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(sender.flatten())
    }

    fn search_messages(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let Some(expression) = fts5_query(&query.replace('\0', " ")) else {
            return Ok(Vec::new());
        };
        query_rows(
            &self.conn(),
            "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                    snippet(messages_fts, 2, char(1), char(2), '…', 12)
             FROM messages_fts
             JOIN messages m ON m.row_id = messages_fts.rowid
             LEFT JOIN chats c ON c.id = m.chat_id
             WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2)
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT ?3",
            params![expression, chat.map(ChatId::as_str), sql_limit(limit)],
            search_hit_from_row,
        )
    }

    fn search_messages_filtered(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(filter) = filter else {
            return self.search_messages(query, chat, limit);
        };
        let conn = self.conn();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let mut hits = Vec::new();
            let mut stmt = conn.prepare_cached(
                "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                        m.kind_json, m.link_preview_json
                 FROM messages m
                 LEFT JOIN chats c ON c.id = m.chat_id
                 WHERE m.deleted = 0 AND (?1 IS NULL OR m.chat_id = ?1)
                 ORDER BY m.timestamp DESC, m.id DESC",
            )?;
            let mut rows = stmt.query(params![chat.map(ChatId::as_str)])?;
            while let Some(row) = rows.next()? {
                let kind: MessageKind = serde_json::from_str(&row.get::<_, String>(5)?)?;
                let preview: Option<LinkPreview> = from_json_opt(row.get(6)?)?;
                if !filter.matches_kind(&kind, preview.as_ref(), false) {
                    continue;
                }
                hits.push(SearchHit {
                    chat_id: ChatId(row.get(0)?),
                    chat_title: row.get(1)?,
                    message_id: MessageId(row.get(2)?),
                    sender_name: row.get(3)?,
                    timestamp: row.get(4)?,
                    snippet: plain_snippet(&kind),
                    highlights: Vec::new(),
                });
                if hits.len() >= limit {
                    break;
                }
            }
            return Ok(hits);
        }
        let Some(expression) = fts5_query(&trimmed.replace('\0', " ")) else {
            return Ok(Vec::new());
        };
        let mut hits = Vec::new();
        let mut stmt = conn.prepare_cached(
            "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                    snippet(messages_fts, 2, char(1), char(2), '…', 12),
                    m.kind_json, m.link_preview_json
             FROM messages_fts
             JOIN messages m ON m.row_id = messages_fts.rowid
             LEFT JOIN chats c ON c.id = m.chat_id
             WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2) AND m.deleted = 0
             ORDER BY m.timestamp DESC, m.id DESC",
        )?;
        let mut rows = stmt.query(params![expression, chat.map(ChatId::as_str)])?;
        while let Some(row) = rows.next()? {
            let kind: MessageKind = serde_json::from_str(&row.get::<_, String>(6)?)?;
            let preview: Option<LinkPreview> = from_json_opt(row.get(7)?)?;
            if !filter.matches_kind(&kind, preview.as_ref(), false) {
                continue;
            }
            let (snippet, highlights) = split_highlights(&row.get::<_, String>(5)?);
            hits.push(SearchHit {
                chat_id: ChatId(row.get(0)?),
                chat_title: row.get(1)?,
                message_id: MessageId(row.get(2)?),
                sender_name: row.get(3)?,
                timestamp: row.get(4)?,
                snippet,
                highlights,
            });
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    fn list_starred_messages(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        query_messages(
            &self.conn(),
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE starred = 1 AND deleted = 0 AND (?1 IS NULL OR chat_id = ?1)
                 ORDER BY timestamp DESC, id DESC LIMIT ?2"
            ),
            params![chat.map(ChatId::as_str), sql_limit(limit)],
        )
    }

    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO contacts (id, json) VALUES (?1, ?2)",
            params![contact.id.0, to_json(contact)?],
        )?;
        Ok(())
    }

    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>> {
        read_json(
            &self.conn(),
            "SELECT json FROM contacts WHERE id = ?1",
            [&id.0],
        )
    }

    fn list_contacts(&self) -> Result<Vec<ContactInfo>> {
        let mut contacts: Vec<ContactInfo> = query_rows(
            &self.conn(),
            "SELECT json FROM contacts",
            [],
            |row| {
                let json: String = row.get(0)?;
                Ok(serde_json::from_str(&json)?)
            },
        )?;
        contacts.sort_by(|a, b| {
            let (a_name, b_name) = (a.display_name(), b.display_name());
            a_name
                .starts_with('+')
                .cmp(&b_name.starts_with('+'))
                .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(contacts)
    }

    fn upsert_group(&self, group: &GroupInfo) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO groups (id, json) VALUES (?1, ?2)",
            params![group.id.0, to_json(group)?],
        )?;
        Ok(())
    }

    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>> {
        read_json(
            &self.conn(),
            "SELECT json FROM groups WHERE id = ?1",
            [&id.0],
        )
    }

    fn list_common_groups(&self, user: &UserId) -> Result<Vec<GroupInfo>> {
        let mut groups: Vec<GroupInfo> = query_rows(
            &self.conn(),
            "SELECT json FROM groups",
            [],
            |row| {
                let json: String = row.get(0)?;
                Ok(serde_json::from_str(&json)?)
            },
        )?;
        groups.retain(|group| group.participants.iter().any(|p| &p.id == user));
        groups.sort_by(|a, b| {
            a.subject
                .to_lowercase()
                .cmp(&b.subject.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(groups)
    }

    fn list_chat_gallery(&self, chat: &ChatId, limit: usize) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let batch = 256usize;
        let mut out = Vec::new();
        let mut before: Option<(i64, String)> = None;
        loop {
            let rows = match &before {
                Some((timestamp, id)) => query_messages(
                    &conn,
                    &format!(
                        "SELECT {MESSAGE_COLUMNS} FROM messages
                         WHERE chat_id = ?1 AND deleted = 0
                           AND (timestamp < ?2 OR (timestamp = ?2 AND id < ?3))
                         ORDER BY timestamp DESC, id DESC LIMIT ?4"
                    ),
                    params![chat.0, timestamp, id, sql_limit(batch)],
                )?,
                None => query_messages(
                    &conn,
                    &format!(
                        "SELECT {MESSAGE_COLUMNS} FROM messages
                         WHERE chat_id = ?1 AND deleted = 0
                         ORDER BY timestamp DESC, id DESC LIMIT ?2"
                    ),
                    params![chat.0, sql_limit(batch)],
                )?,
            };
            if rows.is_empty() {
                break;
            }
            let fetched = rows.len();
            if let Some(last) = rows.last() {
                before = Some((last.timestamp, last.id.0.clone()));
            }
            for message in rows {
                if !message_in_gallery(&message) {
                    continue;
                }
                out.push(message);
                if out.len() >= limit {
                    return Ok(out);
                }
            }
            if fetched < batch {
                break;
            }
        }
        Ok(out)
    }

    fn find_message_on_or_after(
        &self,
        chat: &ChatId,
        timestamp: i64,
    ) -> Result<Option<MessageId>> {
        let conn = self.conn();
        let after: Option<String> = conn
            .prepare_cached(
                "SELECT id FROM messages
                 WHERE chat_id = ?1 AND deleted = 0 AND timestamp >= ?2
                 ORDER BY timestamp ASC, id ASC LIMIT 1",
            )?
            .query_row(params![chat.0, timestamp], |row| row.get(0))
            .optional()?;
        if let Some(id) = after {
            return Ok(Some(MessageId(id)));
        }
        let before: Option<String> = conn
            .prepare_cached(
                "SELECT id FROM messages
                 WHERE chat_id = ?1 AND deleted = 0 AND timestamp < ?2
                 ORDER BY timestamp DESC, id DESC LIMIT 1",
            )?
            .query_row(params![chat.0, timestamp], |row| row.get(0))
            .optional()?;
        Ok(before.map(MessageId))
    }

    fn upsert_status(&self, item: &StatusItem, raw_proto: Option<&[u8]>) -> Result<()> {
        let content = to_json(&item.content)?;
        let raw = raw_proto.or(item.raw_proto.as_deref());
        self.conn().execute(
            "INSERT INTO status_items
                 (id, author_id, author_name, wire_author, outgoing, timestamp,
                  content_json, viewed, raw_proto)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                 author_id = excluded.author_id,
                 author_name = excluded.author_name,
                 wire_author = COALESCE(excluded.wire_author, status_items.wire_author),
                 outgoing = excluded.outgoing,
                 timestamp = excluded.timestamp,
                 content_json = excluded.content_json,
                 viewed = MAX(status_items.viewed, excluded.viewed),
                 raw_proto = COALESCE(excluded.raw_proto, status_items.raw_proto)",
            params![
                item.id.0,
                item.author.0,
                item.author_name,
                item.wire_author,
                item.outgoing,
                item.timestamp,
                content,
                item.viewed,
                raw,
            ],
        )?;
        Ok(())
    }

    fn delete_status(&self, id: &MessageId) -> Result<bool> {
        let removed = self
            .conn()
            .execute("DELETE FROM status_items WHERE id = ?1", [&id.0])?;
        Ok(removed > 0)
    }

    fn list_active_statuses(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM status_items WHERE timestamp < ?1",
                [since_ts],
            )?;
            let mut stmt = tx.prepare(
                "SELECT id, author_id, author_name, wire_author, outgoing, timestamp,
                        content_json, viewed
                 FROM status_items
                 ORDER BY author_id ASC, timestamp ASC, id ASC",
            )?;
            let mut rows = stmt.query([])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                let content_json: String = row.get(6)?;
                let content: StatusContent = serde_json::from_str(&content_json)?;
                items.push(StatusItem {
                    id: MessageId(row.get(0)?),
                    author: UserId(row.get(1)?),
                    author_name: row.get(2)?,
                    wire_author: row.get(3)?,
                    outgoing: row.get::<_, i64>(4)? != 0,
                    timestamp: row.get(5)?,
                    content,
                    viewed: row.get::<_, i64>(7)? != 0,
                    raw_proto: None,
                });
            }
            Ok(items)
        })
    }

    fn mark_status_viewed(&self, id: &MessageId) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE status_items SET viewed = 1 WHERE id = ?1 AND viewed = 0",
            [&id.0],
        )?;
        Ok(changed > 0)
    }

    fn set_status_muted(&self, user: &UserId, muted: bool) -> Result<()> {
        let conn = self.conn();
        if muted {
            conn.execute(
                "INSERT INTO status_mutes (user_id, muted) VALUES (?1, 1)
                 ON CONFLICT(user_id) DO UPDATE SET muted = 1",
                [&user.0],
            )?;
        } else {
            conn.execute("DELETE FROM status_mutes WHERE user_id = ?1", [&user.0])?;
        }
        Ok(())
    }

    fn list_muted_status_users(&self) -> Result<Vec<UserId>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT user_id FROM status_mutes WHERE muted = 1 ORDER BY user_id ASC",
        )?;
        let rows = stmt.query_map([], |row| Ok(UserId(row.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn get_status_raw_proto(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        let raw: Option<Option<Vec<u8>>> = self
            .conn()
            .prepare_cached("SELECT raw_proto FROM status_items WHERE id = ?1")?
            .query_row([&id.0], |row| row.get(0))
            .optional()?;
        Ok(raw.flatten())
    }

    fn update_status_media(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        let conn = self.conn();
        let existing: Option<String> = conn
            .prepare_cached("SELECT content_json FROM status_items WHERE id = ?1")?
            .query_row([&id.0], |row| row.get(0))
            .optional()?;
        let Some(json) = existing else {
            return Ok(false);
        };
        let mut content: StatusContent = serde_json::from_str(&json)?;
        let Some(media) = content.media_mut() else {
            return Ok(false);
        };
        media.status = status;
        if let Some(path) = local_path {
            media.local_path = Some(path.to_path_buf());
            let thumbnail = path.with_extension("thumb.jpg");
            if thumbnail.is_file() {
                media.thumbnail_path = Some(thumbnail);
            }
        }
        let updated = conn.execute(
            "UPDATE status_items SET content_json = ?2 WHERE id = ?1",
            params![id.0, to_json(&content)?],
        )?;
        Ok(updated > 0)
    }

    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE messages SET media_status_json = ?3,
                 media_local_path = COALESCE(?4, media_local_path),
                 media_thumbnail_path = COALESCE(?5, media_thumbnail_path)
             WHERE chat_id = ?1 AND id = ?2",
            params![
                chat.0,
                id.0,
                to_json(status)?,
                path_text(local_path)?,
                path_text(thumbnail_path)?,
            ],
        )?;
        Ok(changed > 0)
    }

    fn clear_media_path(&self, path: &Path) -> Result<usize> {
        let Some(text) = path_text(Some(path))? else {
            return Ok(0);
        };
        let status = to_json(&MediaStatus::NotDownloaded)?;
        let updated = self.conn().execute(
            "UPDATE messages
             SET media_local_path = NULL, media_status_json = ?2
             WHERE media_local_path = ?1",
            params![text, status],
        )?;
        Ok(updated)
    }

    fn irreplaceable_media_paths(&self) -> Result<Vec<PathBuf>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT media_local_path FROM messages
             WHERE media_local_path IS NOT NULL AND raw_proto IS NULL",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(PathBuf::from(row?));
        }
        Ok(out)
    }

    fn load_settings(&self) -> Result<AppSettings> {
        let settings = read_json(&self.conn(), "SELECT json FROM settings WHERE id = ?1", [1])?;
        Ok(settings.unwrap_or_default())
    }

    fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
            [to_json(settings)?],
        )?;
        Ok(())
    }

    fn upsert_call_log(&self, record: &CallRecord) -> Result<()> {
        let participants = to_json(&record.participants)?;
        self.conn().execute(
            "INSERT INTO call_logs
                 (call_id, peer_id, peer_name, chat_id, direction, is_video, is_group,
                  outcome, started_at, duration_secs, participants_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(call_id) DO UPDATE SET
                 peer_id = excluded.peer_id,
                 peer_name = excluded.peer_name,
                 chat_id = excluded.chat_id,
                 direction = excluded.direction,
                 is_video = excluded.is_video,
                 is_group = excluded.is_group,
                 outcome = excluded.outcome,
                 started_at = excluded.started_at,
                 duration_secs = excluded.duration_secs,
                 participants_json = excluded.participants_json",
            params![
                record.call_id,
                record.peer_id.0,
                record.peer_name,
                record.chat_id.as_ref().map(|chat| chat.0.as_str()),
                record.direction.as_str(),
                record.is_video,
                record.is_group,
                record.outcome.as_str(),
                record.started_at,
                record.duration_secs.map(i64::from),
                participants,
            ],
        )?;
        Ok(())
    }

    fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        query_rows(
            &self.conn(),
            "SELECT call_id, peer_id, peer_name, chat_id, direction, is_video, is_group,
                    outcome, started_at, duration_secs, participants_json
             FROM call_logs
             ORDER BY started_at DESC, call_id ASC
             LIMIT ?1",
            [sql_limit(limit)],
            call_log_from_row,
        )
    }

    fn delete_call_log(&self, call_id: &str) -> Result<bool> {
        let removed = self
            .conn()
            .execute("DELETE FROM call_logs WHERE call_id = ?1", [call_id])?;
        Ok(removed > 0)
    }

    fn clear_call_logs(&self) -> Result<()> {
        self.conn().execute("DELETE FROM call_logs", [])?;
        Ok(())
    }

    fn stage_history_notification(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        notification: &[u8],
        created_at: i64,
    ) -> Result<()> {
        let hash = super::sha256_hex(notification);
        self.with_tx(|tx| {
            let existing: Option<Option<String>> = tx
                .query_row(
                    "SELECT notification_hash FROM history_sync_staging
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                    [&key.chat, &key.sender, &key.id],
                    |row| row.get(0),
                )
                .optional()?;
            match existing {
                Some(Some(stored)) => {
                    if stored == hash {
                        Ok(())
                    } else {
                        Err(StorageError::Corrupt(
                            "conflicting history sync notification for key".into(),
                        ))
                    }
                }
                Some(None) => {
                    tx.execute(
                        "UPDATE history_sync_staging
                         SET notification = ?4, notification_hash = ?5
                         WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                        params![&key.chat, &key.sender, &key.id, notification, hash],
                    )?;
                    Ok(())
                }
                None => {
                    tx.execute(
                        "INSERT INTO history_sync_staging
                             (chat, sender, id, sync_type, chunk_order, progress, session_id,
                              notification, notification_hash, ingested, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)",
                        params![
                            &key.chat,
                            &key.sender,
                            &key.id,
                            meta.sync_type,
                            meta.chunk_order,
                            meta.progress,
                            meta.session_id,
                            notification,
                            hash,
                            created_at,
                        ],
                    )?;
                    Ok(())
                }
            }
        })
    }

    fn stage_history_chunk(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        compressed: &[u8],
        created_at: i64,
    ) -> Result<()> {
        let hash = super::sha256_hex(compressed);
        self.with_tx(|tx| {
            let existing: Option<Option<String>> = tx
                .query_row(
                    "SELECT compressed_hash FROM history_sync_staging
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                    [&key.chat, &key.sender, &key.id],
                    |row| row.get(0),
                )
                .optional()?;
            match existing {
                Some(Some(stored)) => {
                    if stored == hash {
                        Ok(())
                    } else {
                        Err(StorageError::Corrupt(
                            "conflicting history sync chunk for key".into(),
                        ))
                    }
                }
                Some(None) => {
                    tx.execute(
                        "UPDATE history_sync_staging
                         SET compressed = ?4, compressed_hash = ?5,
                             sync_type = COALESCE(?6, sync_type),
                             chunk_order = COALESCE(?7, chunk_order),
                             progress = COALESCE(?8, progress),
                             session_id = COALESCE(?9, session_id)
                         WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                        params![
                            &key.chat,
                            &key.sender,
                            &key.id,
                            compressed,
                            hash,
                            meta.sync_type,
                            meta.chunk_order,
                            meta.progress,
                            meta.session_id,
                        ],
                    )?;
                    Ok(())
                }
                None => {
                    tx.execute(
                        "INSERT INTO history_sync_staging
                             (chat, sender, id, sync_type, chunk_order, progress, session_id,
                              compressed, compressed_hash, ingested, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)",
                        params![
                            &key.chat,
                            &key.sender,
                            &key.id,
                            meta.sync_type,
                            meta.chunk_order,
                            meta.progress,
                            meta.session_id,
                            compressed,
                            hash,
                            created_at,
                        ],
                    )?;
                    Ok(())
                }
            }
        })
    }

    fn mark_staged_history_ingested_by_hash(&self, compressed_hash: &str) -> Result<usize> {
        let updated = self.conn().execute(
            "UPDATE history_sync_staging
             SET ingested = 1, notification = NULL, compressed = NULL
             WHERE compressed_hash = ?1 AND ingested = 0",
            [compressed_hash],
        )?;
        Ok(updated)
    }

    fn mark_staged_history_ingested_by_key(&self, key: &StagedHistoryKey) -> Result<bool> {
        let updated = self.conn().execute(
            "UPDATE history_sync_staging
             SET ingested = 1, notification = NULL, compressed = NULL
             WHERE chat = ?1 AND sender = ?2 AND id = ?3 AND ingested = 0",
            [&key.chat, &key.sender, &key.id],
        )?;
        Ok(updated > 0)
    }

    fn list_pending_staged_history_chunks(&self) -> Result<Vec<StagedHistoryChunk>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT chat, sender, id, sync_type, chunk_order, progress, session_id, compressed
             FROM history_sync_staging
             WHERE ingested = 0 AND compressed IS NOT NULL
             ORDER BY created_at ASC, chunk_order ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StagedHistoryChunk {
                key: StagedHistoryKey {
                    chat: row.get(0)?,
                    sender: row.get(1)?,
                    id: row.get(2)?,
                },
                meta: StagedHistoryMeta {
                    sync_type: row.get(3)?,
                    chunk_order: row.get(4)?,
                    progress: row.get(5)?,
                    session_id: row.get(6)?,
                },
                compressed: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn list_pending_staged_history_notifications(
        &self,
        created_before: i64,
    ) -> Result<Vec<StagedHistoryNotification>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT chat, sender, id, notification, created_at
             FROM history_sync_staging
             WHERE ingested = 0 AND compressed IS NULL AND notification IS NOT NULL
               AND created_at < ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([created_before], |row| {
            Ok(StagedHistoryNotification {
                key: StagedHistoryKey {
                    chat: row.get(0)?,
                    sender: row.get(1)?,
                    id: row.get(2)?,
                },
                notification: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn clear_account_data(&self) -> Result<()> {
        self.with_tx(|tx| {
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
                 DELETE FROM call_logs;",
            )?;
            Ok(())
        })
    }
}

fn reconcile_duplicate_message(
    tx: &Transaction<'_>,
    into: &ChatId,
    message: &MessageItem,
    existing: &MessageItem,
    raw: Option<&[u8]>,
) -> Result<()> {
    if message.starred && !existing.starred {
        tx.execute(
            "UPDATE messages SET starred = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.forwarded && !existing.forwarded {
        tx.execute(
            "UPDATE messages SET forwarded = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.view_once && !existing.view_once {
        tx.execute(
            "UPDATE messages SET view_once = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.view_once_opened && !existing.view_once_opened {
        tx.execute(
            "UPDATE messages SET view_once_opened = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.kept && !existing.kept {
        tx.execute(
            "UPDATE messages SET kept = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.ephemeral_expiration > existing.ephemeral_expiration {
        tx.execute(
            "UPDATE messages SET ephemeral_expiration = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, message.ephemeral_expiration],
        )?;
    }
    if existing.link_preview.is_none() && message.link_preview.is_some() {
        tx.execute(
            "UPDATE messages SET link_preview_json = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![
                &into.0,
                &message.id.0,
                message.link_preview.as_ref().map(to_json).transpose()?,
            ],
        )?;
    }
    let row_id: Option<i64> = tx
        .query_row(
            "SELECT row_id FROM messages WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
            |r| r.get(0),
        )
        .optional()?;
    if message.deleted && !existing.deleted {
        tx.execute(
            "UPDATE messages SET deleted = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
        if let Some(row_id) = row_id {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
        }
    } else if message.edited && !existing.edited && !existing.deleted {
        tx.execute(
            "UPDATE messages SET kind_json = ?3, edited = 1 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, to_json(&message.kind)?],
        )?;
        if let Some(raw) = raw {
            tx.execute(
                "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                params![&into.0, &message.id.0, raw],
            )?;
        }
        if let Some(row_id) = row_id {
            reindex(tx, row_id, into, &message.id, &message.kind, false)?;
        }
    }
    for reaction in message.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        tx.execute(
            "INSERT OR IGNORE INTO message_reactions (chat_id, message_id, sender_id, emoji, sender_name)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &into.0,
                &message.id.0,
                &reaction.sender_id.0,
                &reaction.emoji,
                &reaction.sender_name,
            ],
        )?;
    }
    let next_receipt = existing.receipt.advance(message.receipt);
    if next_receipt != existing.receipt {
        tx.execute(
            "UPDATE messages SET receipt = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, to_json(&next_receipt)?],
        )?;
    }
    Ok(())
}

fn backfill_media_from(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
    id: &MessageId,
) -> Result<()> {
    tx.execute(
        "UPDATE messages SET
             raw_proto = COALESCE(raw_proto,
                 (SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?3)),
             wire_sender = COALESCE(wire_sender,
                 (SELECT wire_sender FROM messages WHERE chat_id = ?1 AND id = ?3)),
             media_status_json = CASE
                 WHEN media_local_path IS NULL
                      AND (SELECT media_local_path FROM messages WHERE chat_id = ?1 AND id = ?3) IS NOT NULL
                 THEN (SELECT media_status_json FROM messages WHERE chat_id = ?1 AND id = ?3)
                 ELSE media_status_json END,
             media_local_path = COALESCE(media_local_path,
                 (SELECT media_local_path FROM messages WHERE chat_id = ?1 AND id = ?3)),
             media_thumbnail_path = COALESCE(media_thumbnail_path,
                 (SELECT media_thumbnail_path FROM messages WHERE chat_id = ?1 AND id = ?3))
         WHERE chat_id = ?2 AND id = ?3",
        params![&from.0, &into.0, &id.0],
    )?;
    Ok(())
}

fn merge_chat_summaries(
    old: ChatSummary,
    existing_target: Option<ChatSummary>,
    into: &ChatId,
    dup_unread: u32,
) -> ChatSummary {
    match existing_target {
        Some(mut chat) => {
            if old.last_message_ts > chat.last_message_ts {
                chat.last_message_ts = old.last_message_ts;
                chat.last_message_preview = old.last_message_preview.clone();
                chat.last_sender = old.last_sender.clone();
                chat.last_media = old.last_media;
                chat.last_message_outgoing = old.last_message_outgoing;
                chat.last_receipt = old.last_receipt;
            }
            chat.pinned |= old.pinned;
            chat.muted_until = match (chat.muted_until, old.muted_until) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            if chat.avatar_path.is_none() {
                chat.avatar_path = old.avatar_path.clone();
            }
            if chat.ephemeral_expiration == 0 {
                chat.ephemeral_expiration = old.ephemeral_expiration;
            }
            if chat.pinned_message_id.is_none() {
                chat.pinned_message_id = old.pinned_message_id.clone();
                chat.pinned_until = old.pinned_until;
            }
            chat.favorite |= old.favorite;
            chat.locked |= old.locked;
            for label in old.label_ids {
                if !chat.label_ids.contains(&label) {
                    chat.label_ids.push(label);
                }
            }
            chat.label_ids.sort();
            let added_unread = old.unread_count.saturating_sub(dup_unread);
            chat.unread_count = chat.unread_count.saturating_add(added_unread);
            chat
        }
        None => ChatSummary {
            id: into.clone(),
            ..old
        },
    }
}

fn check_version(conn: &Connection) -> Result<u32> {
    let found: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if found > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(found)
}

fn migrate_v2_to_v3(tx: &Transaction<'_>) -> Result<()> {
    let has_forwarded: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'forwarded')",
        [],
        |row| row.get(0),
    )?;
    if !has_forwarded {
        tx.execute(
            "ALTER TABLE messages ADD COLUMN forwarded INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}

fn migrate_v9_to_v10(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'mentions_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN mentions_json TEXT;")?;
    }
    Ok(())
}

fn earlier_receipt(existing: Option<i64>, at: i64) -> Option<i64> {
    Some(existing.map_or(at, |previous| previous.min(at)))
}

fn migrate_v13_to_v14_message_receipts(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_receipts (
             chat_id      TEXT NOT NULL,
             message_id   TEXT NOT NULL,
             user_id      TEXT NOT NULL,
             delivered_at INTEGER,
             read_at      INTEGER,
             played_at    INTEGER,
             PRIMARY KEY (chat_id, message_id, user_id),
             FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

fn migrate_v15_to_v16_status_tables(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS status_items (
             id           TEXT PRIMARY KEY NOT NULL,
             author_id    TEXT NOT NULL,
             author_name  TEXT NOT NULL,
             wire_author  TEXT,
             outgoing     INTEGER NOT NULL DEFAULT 0,
             timestamp    INTEGER NOT NULL,
             content_json TEXT NOT NULL,
             viewed       INTEGER NOT NULL DEFAULT 0,
             raw_proto    BLOB
         );
         CREATE INDEX IF NOT EXISTS status_items_author_ts
             ON status_items (author_id, timestamp);
         CREATE TABLE IF NOT EXISTS status_mutes (
             user_id TEXT PRIMARY KEY NOT NULL,
             muted   INTEGER NOT NULL DEFAULT 1
         );",
    )?;
    Ok(())
}

fn migrate_v16_to_v17_call_logs(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS call_logs (
             call_id           TEXT PRIMARY KEY NOT NULL,
             peer_id           TEXT NOT NULL,
             peer_name         TEXT NOT NULL,
             chat_id           TEXT,
             direction         TEXT NOT NULL,
             is_video          INTEGER NOT NULL DEFAULT 0,
             is_group          INTEGER NOT NULL DEFAULT 0,
             outcome           TEXT NOT NULL,
             started_at        INTEGER NOT NULL,
             duration_secs     INTEGER,
             participants_json TEXT NOT NULL DEFAULT '[]'
         );
         CREATE INDEX IF NOT EXISTS call_logs_started_at
             ON call_logs (started_at DESC);",
    )?;
    Ok(())
}

fn migrate_v14_to_v15_favorites_labels_lock(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_chat_column("is_favorite")? {
        tx.execute_batch(
            "ALTER TABLE chats ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_chat_column("is_locked")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN is_locked INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS labels (
             id          TEXT PRIMARY KEY NOT NULL,
             name        TEXT NOT NULL,
             color       INTEGER NOT NULL DEFAULT 0,
             order_index INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS chat_labels (
             chat_id  TEXT NOT NULL,
             label_id TEXT NOT NULL,
             PRIMARY KEY (chat_id, label_id)
         );
         CREATE INDEX IF NOT EXISTS chat_labels_by_label ON chat_labels (label_id);",
    )?;
    Ok(())
}

fn migrate_v11_to_v12(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_secrets (
             chat_id    TEXT NOT NULL,
             message_id TEXT NOT NULL,
             secret     BLOB NOT NULL,
             PRIMARY KEY (chat_id, message_id)
         );",
    )?;
    Ok(())
}

fn migrate_v10_to_v11(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_starred
             ON messages (starred, timestamp DESC)
             WHERE starred = 1;",
    )?;
    Ok(())
}

fn migrate_v11_to_v12_chat_and_message_meta(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_chat_column("ephemeral_expiration")? {
        tx.execute_batch(
            "ALTER TABLE chats ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_chat_column("pinned_message_id")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN pinned_message_id TEXT;")?;
    }
    if !has_chat_column("pinned_until")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN pinned_until INTEGER;")?;
    }
    let has_message_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_message_column("view_once")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN view_once INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_message_column("view_once_opened")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN view_once_opened INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_message_column("kept")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN kept INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !has_message_column("ephemeral_expiration")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_message_column("link_preview_json")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN link_preview_json TEXT;")?;
    }
    Ok(())
}

fn migrate_v8_to_v9(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_media')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_media TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_media = (
             SELECT CASE
                 WHEN m.deleted THEN NULL
                 WHEN m.kind_json LIKE '{\"Image\"%' THEN 'photo'
                 WHEN m.kind_json LIKE '{\"Video\"%' THEN 'video'
                 WHEN m.kind_json LIKE '{\"Audio\"%'
                     THEN CASE WHEN json_extract(m.kind_json, '$.Audio.ptt') THEN 'voice' ELSE 'audio' END
                 WHEN m.kind_json LIKE '{\"Document\"%' THEN 'document'
                 WHEN m.kind_json LIKE '{\"Sticker\"%' THEN 'sticker'
             END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

fn migrate_v7_to_v8(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_sender')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_sender TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_sender = (
             SELECT CASE
                 WHEN m.outgoing = 0 AND m.kind_json NOT LIKE '{\"System\"%' AND m.sender_name <> ''
                 THEN m.sender_name
             END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

fn migrate_v6_to_v7(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_irreplaceable_media
             ON messages (media_local_path)
             WHERE media_local_path IS NOT NULL AND raw_proto IS NULL;
         CREATE INDEX IF NOT EXISTS messages_replies
             ON messages (chat_id)
             WHERE reply_json IS NOT NULL;",
    )?;
    Ok(())
}

fn migrate_v5_to_v6(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_sync_staging (
             chat              TEXT NOT NULL,
             sender            TEXT NOT NULL,
             id                TEXT NOT NULL,
             sync_type         INTEGER,
             chunk_order       INTEGER,
             progress          INTEGER,
             session_id        TEXT,
             notification      BLOB,
             notification_hash TEXT,
             compressed        BLOB,
             compressed_hash   TEXT,
             ingested          INTEGER NOT NULL DEFAULT 0,
             created_at        INTEGER NOT NULL,
             PRIMARY KEY (chat, sender, id)
         );
         CREATE INDEX IF NOT EXISTS history_sync_staging_pending
             ON history_sync_staging (ingested, created_at);
         CREATE INDEX IF NOT EXISTS history_sync_staging_hash
             ON history_sync_staging (compressed_hash);",
    )?;
    Ok(())
}

fn migrate_v4_to_v5(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_mutations (
             seq        INTEGER PRIMARY KEY AUTOINCREMENT,
             chat_id    TEXT NOT NULL,
             target_id  TEXT NOT NULL,
             author_id  TEXT NOT NULL,
             from_me    INTEGER NOT NULL,
             timestamp  INTEGER NOT NULL,
             kind_json  TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS pending_mutations_target
             ON pending_mutations (chat_id, target_id, seq);",
    )?;
    Ok(())
}

fn migrate_v3_to_v4(tx: &Transaction<'_>) -> Result<()> {
    let has_wire_sender: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'wire_sender')",
        [],
        |row| row.get(0),
    )?;
    if !has_wire_sender {
        tx.execute("ALTER TABLE messages ADD COLUMN wire_sender TEXT", [])?;
    }
    tx.execute(
        "CREATE TABLE IF NOT EXISTS lid_pn_map (lid TEXT PRIMARY KEY NOT NULL, pn TEXT NOT NULL)",
        [],
    )?;
    Ok(())
}

fn migrate_v1_to_v2(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM chats
         WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id)
           AND pinned = 0 AND archived = 0 AND muted_until IS NULL AND unread_count = 0;
         UPDATE chats
         SET last_message_ts = 0, last_message_preview = '', last_message_outgoing = 0, last_receipt = NULL
         WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id);
         UPDATE messages
         SET media_status_json = '\"NotDownloaded\"'
         WHERE media_status_json LIKE '{\"Downloading\":%';",
    )?;

    let mut min_reply_ts: std::collections::HashMap<(String, String), i64> =
        std::collections::HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT chat_id, timestamp, reply_json FROM messages WHERE reply_json IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let chat_id: String = row.get(0)?;
            let ts: i64 = row.get(1)?;
            let reply_json: String = row.get(2)?;
            if let Ok(quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json) {
                let key = (chat_id, quote.message_id.0);
                min_reply_ts
                    .entry(key)
                    .and_modify(|cur| *cur = (*cur).min(ts))
                    .or_insert(ts);
            }
        }
    }
    for ((chat_id, msg_id), reply_ts) in min_reply_ts {
        let clamped = reply_ts.saturating_sub(1).max(1);
        tx.execute(
            "UPDATE messages SET timestamp = ?3 WHERE chat_id = ?1 AND id = ?2 AND timestamp > ?3",
            params![chat_id, msg_id, clamped],
        )?;
    }

    let chat_ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM chats WHERE EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id)",
        )?;
        let mut rows = stmt.query([])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            ids.push(row.get(0)?);
        }
        ids
    };
    let latest_sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 ORDER BY timestamp DESC, id DESC LIMIT 1"
    );
    for chat_id in chat_ids {
        let newest = tx
            .query_row(&latest_sql, [&chat_id], |row| Ok(message_from_row(row)))
            .optional()?
            .transpose()?;
        if let Some(msg) = newest {
            let preview = if msg.deleted {
                "This message was deleted".to_owned()
            } else {
                msg.kind.preview()
            };
            let receipt_json = msg.outgoing.then(|| to_json(&msg.receipt)).transpose()?;
            tx.execute(
                "UPDATE chats
                 SET last_message_ts = ?2,
                     last_message_preview = ?3,
                     last_message_outgoing = ?4,
                     last_receipt = ?5,
                     last_sender = ?6,
                     last_media = ?7
                 WHERE id = ?1",
                params![
                    chat_id,
                    msg.timestamp,
                    preview,
                    msg.outgoing,
                    receipt_json,
                    crate::domain::last_sender_of(&msg),
                    MediaPreview::of(&msg).map(MediaPreview::as_str),
                ],
            )?;
        }
    }
    Ok(())
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn from_json_opt<T: DeserializeOwned>(json: Option<String>) -> Result<Option<T>> {
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
}

fn read_json<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Option<T>> {
    from_json_opt(conn.query_row(sql, params, |row| row.get(0)).optional()?)
}

fn query_rows<T>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    mut map: impl FnMut(&Row<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    let mut statement = conn.prepare_cached(sql)?;
    let mut rows = statement.query(params)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(map(row)?);
    }
    Ok(out)
}

fn apply_body_edit(kind: &mut MessageKind, body: &str) -> bool {
    match kind {
        MessageKind::Text(text) => {
            body.clone_into(text);
            true
        }
        MessageKind::Image { caption, .. }
        | MessageKind::Video { caption, .. }
        | MessageKind::Document { caption, .. } => {
            *caption = (!body.is_empty()).then(|| body.to_owned());
            true
        }
        MessageKind::Audio { .. }
        | MessageKind::Sticker { .. }
        | MessageKind::Poll { .. }
        | MessageKind::Event { .. }
        | MessageKind::Location { .. }
        | MessageKind::ContactCard { .. }
        | MessageKind::GroupInvite { .. }
        | MessageKind::System(_)
        | MessageKind::Unavailable => false,
    }
}

fn message_in_gallery(message: &MessageItem) -> bool {
    if message.deleted {
        return false;
    }
    matches!(
        message.kind,
        MessageKind::Image { .. } | MessageKind::Video { .. } | MessageKind::Document { .. }
    ) || message.link_preview.is_some()
        || !message_urls(message).is_empty()
}

fn plain_snippet(kind: &MessageKind) -> String {
    let raw = kind
        .searchable_text()
        .unwrap_or_else(|| kind.preview());
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 160 {
        let mut out: String = collapsed.chars().take(159).collect();
        out.push('…');
        out
    } else {
        collapsed
    }
}

fn search_hit_from_row(row: &Row<'_>) -> Result<SearchHit> {
    let (snippet, highlights) = split_highlights(&row.get::<_, String>(5)?);
    Ok(SearchHit {
        chat_id: ChatId(row.get(0)?),
        chat_title: row.get(1)?,
        message_id: MessageId(row.get(2)?),
        sender_name: row.get(3)?,
        timestamp: row.get(4)?,
        snippet,
        highlights,
    })
}

fn path_text(path: Option<&Path>) -> Result<Option<&str>> {
    path.map(|path| {
        path.to_str().ok_or_else(|| {
            StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "path is not valid UTF-8",
            ))
        })
    })
    .transpose()
}

fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn call_log_from_row(row: &Row<'_>) -> Result<CallRecord> {
    let direction = row.get::<_, String>(4)?;
    let outcome = row.get::<_, String>(7)?;
    let duration = row.get::<_, Option<i64>>(9)?;
    let participants_json: String = row.get(10)?;
    Ok(CallRecord {
        call_id: row.get(0)?,
        peer_id: UserId(row.get(1)?),
        peer_name: row.get(2)?,
        chat_id: row.get::<_, Option<String>>(3)?.map(ChatId),
        direction: CallDirection::parse(&direction).ok_or_else(|| {
            StorageError::Corrupt(format!("unknown call direction {direction}"))
        })?,
        is_video: row.get::<_, i64>(5)? != 0,
        is_group: row.get::<_, i64>(6)? != 0,
        outcome: CallOutcome::parse(&outcome).ok_or_else(|| {
            StorageError::Corrupt(format!("unknown call outcome {outcome}"))
        })?,
        started_at: row.get(8)?,
        duration_secs: duration.and_then(|value| u32::try_from(value).ok()),
        participants: serde_json::from_str(&participants_json)?,
    })
}

fn chat_from_row(row: &Row<'_>) -> Result<ChatSummary> {
    Ok(ChatSummary {
        id: ChatId(row.get(0)?),
        kind: serde_json::from_str(&row.get::<_, String>(1)?)?,
        title: row.get(2)?,
        avatar_path: row.get::<_, Option<String>>(3)?.map(Into::into),
        initials: row.get(4)?,
        last_message_preview: row.get(5)?,
        last_sender: row.get(13)?,
        last_media: row
            .get::<_, Option<String>>(14)?
            .as_deref()
            .and_then(MediaPreview::parse),
        last_message_ts: row.get(6)?,
        last_message_outgoing: row.get(7)?,
        last_receipt: from_json_opt(row.get(8)?)?,
        unread_count: row.get(9)?,
        pinned: row.get(10)?,
        muted_until: row.get(11)?,
        archived: row.get(12)?,
        typing_users: Vec::new(),
        ephemeral_expiration: row.get(15)?,
        pinned_message_id: row.get::<_, Option<String>>(16)?.map(MessageId),
        pinned_until: row.get(17)?,
        favorite: row.get(18)?,
        locked: row.get(19)?,
        label_ids: Vec::new(),
    })
}

fn label_ids_for_chat(conn: &Connection, chat_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT label_id FROM chat_labels WHERE chat_id = ?1 ORDER BY label_id ASC",
    )?;
    let rows = stmt.query_map([chat_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn attach_label_ids(conn: &Connection, chats: &mut [ChatSummary]) -> Result<()> {
    if chats.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT label_id FROM chat_labels WHERE chat_id = ?1 ORDER BY label_id ASC",
    )?;
    for chat in chats {
        chat.label_ids = stmt
            .query_map([&chat.id.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(())
}

fn message_from_row(row: &Row<'_>) -> Result<MessageItem> {
    let mut kind: MessageKind = serde_json::from_str(&row.get::<_, String>(6)?)?;
    if let Some(media) = kind.media_mut() {
        media.local_path = row.get::<_, Option<String>>(12)?.map(Into::into);
        media.thumbnail_path = row.get::<_, Option<String>>(13)?.map(Into::into);
        media.status = from_json_opt(row.get(14)?)?.unwrap_or_default();
    }
    Ok(MessageItem {
        chat_id: ChatId(row.get(0)?),
        id: MessageId(row.get(1)?),
        timestamp: row.get(2)?,
        sender_id: UserId(row.get(3)?),
        sender_name: row.get(4)?,
        outgoing: row.get(5)?,
        kind,
        reply_to: from_json_opt(row.get(7)?)?,
        reactions: Vec::new(),
        receipt: serde_json::from_str(&row.get::<_, String>(8)?)?,
        edited: row.get(9)?,
        deleted: row.get(10)?,
        starred: row.get(11)?,
        forwarded: row.get(15)?,
        mentions: from_json_opt(row.get(16)?)?.unwrap_or_default(),
        view_once: row.get(17)?,
        view_once_opened: row.get(18)?,
        kept: row.get(19)?,
        ephemeral_expiration: row.get(20)?,
        link_preview: from_json_opt(row.get(21)?)?,
    })
}

fn query_messages(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<MessageItem>> {
    let mut messages = query_rows(conn, sql, params, message_from_row)?;
    attach_reactions(conn, &mut messages)?;
    Ok(messages)
}

fn attach_reactions(conn: &Connection, messages: &mut [MessageItem]) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    if messages.len() == 1 {
        let message = &mut messages[0];
        let mut stmt = conn.prepare_cached(
            "SELECT emoji, sender_id, sender_name FROM message_reactions
             WHERE chat_id = ?1 AND message_id = ?2 ORDER BY rowid",
        )?;
        message.reactions = stmt
            .query_map([&message.chat_id.0, &message.id.0], |row| {
                Ok(Reaction {
                    emoji: row.get(0)?,
                    sender_id: UserId(row.get(1)?),
                    sender_name: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        return Ok(());
    }
    let mut by_chat: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        by_chat
            .entry(message.chat_id.0.clone())
            .or_default()
            .push(index);
    }
    for (chat_id, indices) in by_chat {
        for chunk in indices.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT message_id, emoji, sender_id, sender_name FROM message_reactions
                 WHERE chat_id = ? AND message_id IN ({placeholders}) ORDER BY rowid"
            );
            let mut lookup: HashMap<&str, usize> = HashMap::with_capacity(chunk.len());
            for &index in chunk {
                lookup.insert(messages[index].id.0.as_str(), index);
            }
            let mut collected: Vec<(usize, Reaction)> = Vec::new();
            {
                let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
                params_vec.push(&chat_id);
                for &index in chunk {
                    params_vec.push(&messages[index].id.0);
                }
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(rusqlite::params_from_iter(params_vec))?;
                while let Some(row) = rows.next()? {
                    let message_id: String = row.get(0)?;
                    if let Some(&index) = lookup.get(message_id.as_str()) {
                        collected.push((
                            index,
                            Reaction {
                                emoji: row.get(1)?,
                                sender_id: UserId(row.get(2)?),
                                sender_name: row.get(3)?,
                            },
                        ));
                    }
                }
            }
            drop(lookup);
            for (index, reaction) in collected {
                messages[index].reactions.push(reaction);
            }
        }
    }
    Ok(())
}

fn update_message_timestamp_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    timestamp: i64,
) -> Result<bool> {
    let mut clamped = timestamp;
    {
        let mut stmt = tx.prepare_cached(
            "SELECT timestamp, reply_json FROM messages
             WHERE chat_id = ?1 AND reply_json IS NOT NULL AND instr(reply_json, ?2) > 0",
        )?;
        let mut rows = stmt.query([&chat.0, &id.0])?;
        while let Some(row) = rows.next()? {
            let reply_ts: i64 = row.get(0)?;
            let reply_json: String = row.get(1)?;
            if let Ok(quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
                && quote.message_id == *id
            {
                clamped = clamped.min(reply_ts.saturating_sub(1).max(1));
            }
        }
    }
    let updated = tx.execute(
        "UPDATE messages SET timestamp = ?3 WHERE chat_id = ?1 AND id = ?2",
        params![&chat.0, &id.0, clamped],
    )?;
    Ok(updated > 0)
}

fn mark_deleted_in_tx(tx: &Transaction<'_>, chat: &ChatId, id: &MessageId) -> Result<bool> {
    let row_id: Option<i64> = tx
        .query_row(
            "UPDATE messages SET deleted = 1 WHERE chat_id = ?1 AND id = ?2 RETURNING row_id",
            [&chat.0, &id.0],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(row_id) = row_id {
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
    }
    Ok(row_id.is_some())
}

fn update_receipt_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    receipt: ReceiptState,
) -> Result<bool> {
    let stored: Option<String> = tx
        .query_row(
            "SELECT receipt FROM messages WHERE chat_id = ?1 AND id = ?2",
            [&chat.0, &id.0],
            |row| row.get(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(false);
    };
    let next = serde_json::from_str::<ReceiptState>(&stored)?.advance(receipt);
    tx.execute(
        "UPDATE messages SET receipt = ?3 WHERE chat_id = ?1 AND id = ?2",
        params![chat.0, id.0, to_json(&next)?],
    )?;
    Ok(true)
}

fn read_message(conn: &Connection, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 AND id = ?2");
    Ok(query_messages(conn, &sql, [&chat.0, &id.0])?.pop())
}

fn older_than(
    conn: &Connection,
    chat: &ChatId,
    before: Option<&MessageCursor>,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    let mut page = match before {
        Some(cursor) => query_messages(
            conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE chat_id = ?1 AND (timestamp, id) < (?2, ?3)
                 ORDER BY timestamp DESC, id DESC LIMIT ?4"
            ),
            params![chat.0, cursor.timestamp, cursor.id.0, sql_limit(limit)],
        )?,
        None => query_messages(
            conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1
                 ORDER BY timestamp DESC, id DESC LIMIT ?2"
            ),
            params![chat.0, sql_limit(limit)],
        )?,
    };
    page.reverse();
    Ok(page)
}

struct MediaColumns {
    local_path: Option<std::path::PathBuf>,
    thumbnail_path: Option<std::path::PathBuf>,
    status: Option<MediaStatus>,
}

fn take_media_columns(kind: &mut MessageKind) -> MediaColumns {
    let Some(media) = kind.media_mut() else {
        return MediaColumns {
            local_path: None,
            thumbnail_path: None,
            status: None,
        };
    };
    MediaColumns {
        local_path: media.local_path.take(),
        thumbnail_path: media.thumbnail_path.take(),
        status: Some(std::mem::take(&mut media.status)),
    }
}

fn merge_with_existing(
    conn: &Connection,
    message: &MessageItem,
    media: &MediaColumns,
) -> Result<(ReceiptState, Option<String>)> {
    let stored: Option<(String, Option<String>, Option<String>)> = conn
        .prepare_cached(
            "SELECT receipt, media_local_path, media_status_json FROM messages
             WHERE chat_id = ?1 AND id = ?2",
        )?
        .query_row([&message.chat_id.0, &message.id.0], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;

    let mut receipt = message.receipt;
    let mut status_json = media.status.as_ref().map(to_json).transpose()?;
    if let Some((old_receipt, old_path, old_status)) = stored {
        receipt = serde_json::from_str::<ReceiptState>(&old_receipt)?.advance(receipt);
        if media.local_path.is_none()
            && old_path.is_some()
            && media.status == Some(MediaStatus::NotDownloaded)
            && old_status.is_some()
        {
            status_json = old_status;
        }
    }
    Ok((receipt, status_json))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    Merge,
    Replace,
}

const MERGE_UPSERT: &str = "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name,
         outgoing, kind_json, reply_json, receipt, edited, deleted, starred, media_local_path,
         media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once,
         view_once_opened, kept, ephemeral_expiration, link_preview_json)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
     ON CONFLICT (chat_id, id) DO UPDATE SET
         timestamp = excluded.timestamp,
         sender_id = excluded.sender_id,
         sender_name = excluded.sender_name,
         outgoing = excluded.outgoing,
         kind_json = CASE
             WHEN messages.deleted = 1 THEN messages.kind_json
             WHEN excluded.kind_json = '\"Unavailable\"' THEN messages.kind_json
             WHEN messages.edited = 1 AND excluded.edited = 0 THEN messages.kind_json
             ELSE excluded.kind_json END,
         reply_json = COALESCE(excluded.reply_json, messages.reply_json),
         receipt = excluded.receipt,
         edited = MAX(messages.edited, excluded.edited),
         deleted = MAX(messages.deleted, excluded.deleted),
         starred = MAX(messages.starred, excluded.starred),
         media_local_path = COALESCE(excluded.media_local_path, media_local_path),
         media_thumbnail_path = COALESCE(excluded.media_thumbnail_path, media_thumbnail_path),
         media_status_json = excluded.media_status_json,
         forwarded = MAX(forwarded, excluded.forwarded),
         mentions_json = COALESCE(excluded.mentions_json, messages.mentions_json),
         view_once = MAX(messages.view_once, excluded.view_once),
         view_once_opened = MAX(messages.view_once_opened, excluded.view_once_opened),
         kept = MAX(messages.kept, excluded.kept),
         ephemeral_expiration = MAX(messages.ephemeral_expiration, excluded.ephemeral_expiration),
         link_preview_json = COALESCE(excluded.link_preview_json, messages.link_preview_json)
     RETURNING row_id, kind_json, deleted";

const REPLACE_UPSERT: &str = "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name,
         outgoing, kind_json, reply_json, receipt, edited, deleted, starred, media_local_path,
         media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once,
         view_once_opened, kept, ephemeral_expiration, link_preview_json)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
     ON CONFLICT (chat_id, id) DO UPDATE SET
         timestamp = excluded.timestamp,
         sender_id = excluded.sender_id,
         sender_name = excluded.sender_name,
         outgoing = excluded.outgoing,
         kind_json = excluded.kind_json,
         reply_json = excluded.reply_json,
         receipt = excluded.receipt,
         edited = excluded.edited,
         deleted = excluded.deleted,
         starred = excluded.starred,
         media_local_path = COALESCE(excluded.media_local_path, media_local_path),
         media_thumbnail_path = COALESCE(excluded.media_thumbnail_path, media_thumbnail_path),
         media_status_json = excluded.media_status_json,
         forwarded = MAX(forwarded, excluded.forwarded),
         mentions_json = excluded.mentions_json,
         view_once = excluded.view_once,
         view_once_opened = excluded.view_once_opened,
         kept = excluded.kept,
         ephemeral_expiration = excluded.ephemeral_expiration,
         link_preview_json = excluded.link_preview_json
     RETURNING row_id, kind_json, deleted";

fn write_chat(conn: &Connection, chat: &ChatSummary) -> Result<()> {
    let sql = format!(
        "INSERT OR REPLACE INTO chats ({CHAT_COLUMNS})
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)"
    );
    conn.prepare_cached(&sql)?.execute(params![
        chat.id.0,
        to_json(&chat.kind)?,
        chat.title,
        path_text(chat.avatar_path.as_deref())?,
        chat.initials,
        chat.last_message_preview,
        chat.last_message_ts,
        chat.last_message_outgoing,
        chat.last_receipt.as_ref().map(to_json).transpose()?,
        chat.unread_count,
        chat.pinned,
        chat.muted_until,
        chat.archived,
        chat.last_sender,
        chat.last_media.map(MediaPreview::as_str),
        chat.ephemeral_expiration,
        chat.pinned_message_id.as_ref().map(MessageId::as_str),
        chat.pinned_until,
        chat.favorite,
        chat.locked,
    ])?;
    Ok(())
}

fn write_message(conn: &Connection, message: &MessageItem) -> Result<()> {
    write_message_as(conn, message, WriteMode::Merge)
}

fn write_message_as(conn: &Connection, message: &MessageItem, mode: WriteMode) -> Result<()> {
    let mut kind = message.kind.clone();
    let media = take_media_columns(&mut kind);
    let (receipt, status_json) = merge_with_existing(conn, message, &media)?;
    let sql = match mode {
        WriteMode::Merge => MERGE_UPSERT,
        WriteMode::Replace => REPLACE_UPSERT,
    };

    let (row_id, stored_kind, stored_deleted): (i64, String, bool) =
        conn.prepare_cached(sql)?.query_row(
            params![
                message.chat_id.0,
                message.id.0,
                message.timestamp,
                message.sender_id.0,
                message.sender_name,
                message.outgoing,
                to_json(&kind)?,
                message.reply_to.as_ref().map(to_json).transpose()?,
                to_json(&receipt)?,
                message.edited,
                message.deleted,
                message.starred,
                path_text(media.local_path.as_deref())?,
                path_text(media.thumbnail_path.as_deref())?,
                status_json,
                message.forwarded,
                (!message.mentions.is_empty())
                    .then(|| to_json(&message.mentions))
                    .transpose()?,
                message.view_once,
                message.view_once_opened,
                message.kept,
                message.ephemeral_expiration,
                message.link_preview.as_ref().map(to_json).transpose()?,
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    if mode == WriteMode::Replace {
        conn.prepare_cached(
            "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
        )?
        .execute([&message.chat_id.0, &message.id.0])?;
    }
    for reaction in &message.reactions {
        if reaction.emoji.is_empty() {
            conn.prepare_cached(
                "DELETE FROM message_reactions
                 WHERE chat_id = ?1 AND message_id = ?2 AND sender_id = ?3",
            )?
            .execute([&message.chat_id.0, &message.id.0, &reaction.sender_id.0])?;
        } else {
            write_reaction(conn, &message.chat_id, &message.id, reaction)?;
        }
    }

    let indexed_kind: MessageKind = serde_json::from_str(&stored_kind)?;
    reindex(
        conn,
        row_id,
        &message.chat_id,
        &message.id,
        &indexed_kind,
        stored_deleted,
    )
}

fn write_reaction(
    conn: &Connection,
    chat: &ChatId,
    id: &MessageId,
    reaction: &Reaction,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO message_reactions (chat_id, message_id, sender_id, emoji, sender_name)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (chat_id, message_id, sender_id)
         DO UPDATE SET emoji = excluded.emoji, sender_name = excluded.sender_name",
    )?
    .execute(params![
        chat.0,
        id.0,
        reaction.sender_id.0,
        reaction.emoji,
        reaction.sender_name,
    ])?;
    Ok(())
}

fn reindex(
    conn: &Connection,
    row_id: i64,
    chat: &ChatId,
    id: &MessageId,
    kind: &MessageKind,
    deleted: bool,
) -> Result<()> {
    conn.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?
        .execute([row_id])?;
    if let Some(text) = kind.searchable_text().filter(|_| !deleted) {
        conn.prepare_cached(
            "INSERT INTO messages_fts (rowid, chat_id, message_id, body) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![
            row_id,
            chat.0,
            id.0,
            text.replace([MARK_START, MARK_END], " ")
        ])?;
    }
    Ok(())
}

fn split_highlights(marked: &str) -> (String, Vec<(usize, usize)>) {
    let mut snippet = String::with_capacity(marked.len());
    let mut highlights = Vec::new();
    let mut start = None;
    for c in marked.chars() {
        match c {
            MARK_START => start = Some(snippet.len()),
            MARK_END => {
                if let Some(start) = start.take() {
                    highlights.push((start, snippet.len()));
                }
            }
            '\n' | '\r' => snippet.push(' '),
            _ => snippet.push(c),
        }
    }
    (snippet, highlights)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::domain::{
        ChatKind, GroupParticipant, LinkPreview, MUTED_FOREVER, MediaMeta, Mention, QuotedMessage,
        STATUS_TTL_SECS, ThemePreference,
    };

    fn store() -> SqliteChatStore {
        SqliteChatStore::open_in_memory().unwrap()
    }

    fn chat(id: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: format!("Title {id}"),
            avatar_path: Some("/avatars/a.jpg".into()),
            initials: "T".into(),
            last_message_preview: "hi".into(),
            last_sender: None,
            last_media: None,
            last_message_ts: ts,
            last_message_outgoing: true,
            last_receipt: Some(ReceiptState::Delivered),
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    fn message(id: &str, ts: i64, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new("c"),
            sender_id: UserId::new("u"),
            sender_name: "Ana".into(),
            outgoing: true,
            timestamp: ts,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Pending,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    fn text(id: &str, ts: i64, body: &str) -> MessageItem {
        message(id, ts, MessageKind::Text(body.into()))
    }

    fn image(id: &str, caption: &str) -> MessageItem {
        message(
            id,
            1,
            MessageKind::Image {
                media: MediaMeta {
                    mime_type: "image/jpeg".into(),
                    size_bytes: Some(10),
                    ..MediaMeta::default()
                },
                caption: Some(caption.into()),
            },
        )
    }

    fn reaction(sender: &str, emoji: &str) -> Reaction {
        Reaction {
            emoji: emoji.into(),
            sender_id: UserId::new(sender),
            sender_name: Some(sender.to_uppercase()),
        }
    }

    fn ids(messages: &[MessageItem]) -> Vec<&str> {
        messages.iter().map(|m| m.id.as_str()).collect()
    }

    fn c() -> ChatId {
        ChatId::new("c")
    }

    fn m(id: &str) -> MessageId {
        MessageId::new(id)
    }

    fn hits(store: &SqliteChatStore, query: &str) -> Vec<String> {
        store
            .search_messages(query, None, 50)
            .unwrap()
            .into_iter()
            .map(|hit| hit.message_id.0)
            .collect()
    }

    fn count(store: &SqliteChatStore, table: &str) -> i64 {
        store
            .conn()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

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
    fn lid_map_and_wire_sender_persist_survive_upsert_and_merge() {
        let store = store();
        let pn = ChatId::new("1555@s.whatsapp.net");
        let lid = ChatId::new("123@lid");
        store.upsert_chat(&chat("1555@s.whatsapp.net", 10)).unwrap();
        store.upsert_chat(&chat("123@lid", 20)).unwrap();

        let mut target_msg = text("dup", 20, "target");
        target_msg.chat_id = pn.clone();
        target_msg.sender_id = UserId::new(pn.as_str());
        target_msg.outgoing = false;
        store.upsert_message(&target_msg).unwrap();
        assert_eq!(store.get_wire_sender(&pn, &m("dup")).unwrap(), None);

        let mut source_msg = text("dup", 20, "source");
        source_msg.chat_id = lid.clone();
        source_msg.sender_id = UserId::new(lid.as_str());
        source_msg.outgoing = false;
        store.upsert_message(&source_msg).unwrap();
        assert!(store.set_wire_sender(&lid, &m("dup"), "123@lid").unwrap());

        let mut kept = text("m1", 5, "hello");
        kept.chat_id = pn.clone();
        store.upsert_message(&kept).unwrap();
        assert!(store.set_wire_sender(&pn, &m("m1"), "999@lid").unwrap());
        kept.starred = true;
        store.upsert_message(&kept).unwrap();
        assert_eq!(
            store.get_wire_sender(&pn, &m("m1")).unwrap(),
            Some("999@lid".to_owned())
        );

        store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
        assert_eq!(
            store.get_wire_sender(&pn, &m("dup")).unwrap(),
            Some("123@lid".to_owned())
        );

        store
            .upsert_lid_pn("123@lid", "1555@s.whatsapp.net")
            .unwrap();
        store
            .upsert_lid_pn("456@lid", "1666@s.whatsapp.net")
            .unwrap();
        let mut map = store.load_lid_pn_map().unwrap();
        map.sort();
        assert_eq!(
            map,
            vec![
                ("123@lid".to_owned(), "1555@s.whatsapp.net".to_owned()),
                ("456@lid".to_owned(), "1666@s.whatsapp.net".to_owned()),
            ]
        );

        store.clear_account_data().unwrap();
        assert!(store.load_lid_pn_map().unwrap().is_empty());
        assert_eq!(store.get_wire_sender(&pn, &m("m1")).unwrap(), None);
        assert_eq!(store.get_wire_sender(&pn, &m("dup")).unwrap(), None);
    }

    #[test]
    fn merge_chat_atomic_preserves_archived_flags_and_moves_messages() {
        let store = store();
        let lid = ChatId::new("123@lid");
        let pn = ChatId::new("555@s.whatsapp.net");
        let mut target = chat("555@s.whatsapp.net", 100);
        target.archived = true;
        store.upsert_chat(&target).unwrap();
        let mut src = chat("123@lid", 200);
        src.pinned = true;
        src.unread_count = 1;
        store.upsert_chat(&src).unwrap();
        let mut m = text("m1", 200, "from lid");
        m.chat_id = lid.clone();
        store.upsert_message(&m).unwrap();

        let (merged, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
        assert!(moved);
        assert!(merged.archived);
        assert!(merged.pinned);
        assert_eq!(merged.unread_count, 1);
        assert!(store.get_chat(&lid).unwrap().is_none());
        assert!(
            store
                .get_message(&pn, &MessageId::new("m1"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn clear_messages_before_respects_starred_and_fail_pending_outgoing() {
        let store = store();
        let cid = c();
        store.upsert_chat(&chat("c", 300)).unwrap();
        let mut m1 = text("m1", 100, "old plain");
        m1.outgoing = true;
        m1.receipt = ReceiptState::Pending;
        let mut m2 = text("m2", 150, "old starred");
        m2.receipt = ReceiptState::Read;
        m2.starred = true;
        let mut m3 = text("m3", 300, "newer");
        m3.outgoing = false;
        store.upsert_messages(&[m1, m2, m3]).unwrap();

        assert_eq!(store.fail_all_pending_outgoing().unwrap(), 1);
        assert_eq!(
            store.get_message(&cid, &m("m1")).unwrap().unwrap().receipt,
            ReceiptState::Failed
        );

        let removed = store.clear_messages_before(&cid, 200, false).unwrap();
        assert_eq!(removed, 1);
        assert!(store.get_message(&cid, &m("m1")).unwrap().is_none());
        assert!(store.get_message(&cid, &m("m2")).unwrap().is_some());
        assert!(store.get_message(&cid, &m("m3")).unwrap().is_some());
    }

    #[test]
    fn chats_round_trip_filter_and_sort() {
        let store = store();
        let mut pinned = chat("pinned", 1);
        pinned.pinned = true;
        let mut group = chat("group", 20);
        group.kind = ChatKind::Group;
        group.unread_count = 3;
        let mut archived = chat("archived", 99);
        archived.archived = true;
        archived.unread_count = 1;
        archived.kind = ChatKind::Group;
        let all = [
            chat("b", 10),
            chat("a", 10),
            pinned.clone(),
            group,
            archived,
        ];
        for item in &all {
            let mut typing = item.clone();
            typing.typing_users = vec!["x".into()];
            store.upsert_chat(&typing).unwrap();
        }

        for filter in [
            ChatFilter::All,
            ChatFilter::Unread,
            ChatFilter::Groups,
            ChatFilter::Archived,
        ] {
            let mut expected: Vec<_> = all.iter().filter(|c| filter.matches(c)).cloned().collect();
            expected.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            assert_eq!(store.list_chats(filter.clone()).unwrap(), expected, "{filter:?}");
        }
        assert_eq!(store.get_chat(&pinned.id).unwrap(), Some(pinned));
        assert_eq!(store.get_chat(&ChatId::new("none")).unwrap(), None);
    }

    #[test]
    fn chat_setters_report_existence() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        assert!(store.set_pinned(&c(), true).unwrap());
        assert!(store.set_muted_until(&c(), Some(MUTED_FOREVER)).unwrap());
        assert!(store.set_archived(&c(), true).unwrap());
        assert!(store.set_unread_count(&c(), u32::MAX).unwrap());
        let saved = store.get_chat(&c()).unwrap().unwrap();
        assert!(saved.pinned && saved.archived);
        assert_eq!(saved.muted_until, Some(MUTED_FOREVER));
        assert_eq!(saved.unread_count, u32::MAX);
        assert!(store.set_muted_until(&c(), None).unwrap());
        assert_eq!(store.get_chat(&c()).unwrap().unwrap().muted_until, None);

        let none = ChatId::new("none");
        assert!(!store.set_pinned(&none, true).unwrap());
        assert!(!store.set_muted_until(&none, None).unwrap());
        assert!(!store.set_archived(&none, true).unwrap());
        assert!(!store.set_unread_count(&none, 1).unwrap());
    }

    #[test]
    fn delete_chat_removes_messages_reactions_and_index() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("1", 1, "hello");
        item.reactions = vec![reaction("a", "👍")];
        store.upsert_message(&item).unwrap();
        let mut other = text("1", 1, "hello");
        other.chat_id = ChatId::new("other");
        store.upsert_message(&other).unwrap();

        assert!(store.delete_chat(&c()).unwrap());
        assert!(!store.delete_chat(&c()).unwrap());
        assert!(store.list_messages(&c(), None, 10).unwrap().is_empty());
        assert_eq!(count(&store, "message_reactions"), 0);
        assert_eq!(count(&store, "messages_fts"), 1);
    }

    #[test]
    fn same_second_cursor_pagination() {
        let store = store();
        let batch: Vec<_> = [("e", 7), ("c", 5), ("a", 5), ("d", 5), ("b", 5), ("0", 1)]
            .into_iter()
            .map(|(id, ts)| text(id, ts, id))
            .collect();
        store.upsert_messages(&batch).unwrap();

        let mut cursor = None;
        let mut pages = Vec::new();
        loop {
            let page = store.list_messages(&c(), cursor.as_ref(), 2).unwrap();
            let Some(first) = page.first() else { break };
            cursor = Some(first.cursor());
            pages.push(ids(&page).join(""));
        }
        assert_eq!(pages, ["de", "bc", "0a"]);
        assert!(store.list_messages(&c(), None, 0).unwrap().is_empty());
    }

    #[test]
    fn pages_around_a_message() {
        let store = store();
        for (ts, id) in (1..).zip(["a", "b", "c", "d", "e", "f", "g"]) {
            store.upsert_message(&text(id, ts, id)).unwrap();
        }
        let around = |id: &str, limit| {
            ids(&store.list_messages_around(&c(), &m(id), limit).unwrap()).join("")
        };
        assert_eq!(around("d", 5), "bcdef");
        assert_eq!(around("d", 4), "cdef");
        assert_eq!(around("a", 4), "abcd");
        assert_eq!(around("g", 4), "defg");
        assert_eq!(around("b", 5), "abcde");
        assert_eq!(around("d", 1), "d");
        assert_eq!(around("d", 100), "abcdefg");
        assert_eq!(around("d", 0), "");
        assert_eq!(around("missing", 5), "");
    }

    #[test]
    fn messages_round_trip() {
        let store = store();
        let mut item = image("1", "look");
        item.reply_to = Some(QuotedMessage {
            message_id: m("0"),
            sender_name: "Bo".into(),
            preview: "yo".into(),
            thumbnail_path: None,
            remote_jid: None,
        });
        item.reactions = vec![reaction("a", "👍"), reaction("b", "🎉")];
        let media = item.kind.media_mut().unwrap();
        media.local_path = Some("/m/full.jpg".into());
        media.status = MediaStatus::Ready;
        store.upsert_message(&item).unwrap();
        assert_eq!(store.get_message(&c(), &m("1")).unwrap(), Some(item));
        assert_eq!(store.get_message(&c(), &m("none")).unwrap(), None);
    }

    #[test]
    fn receipts_only_move_forward() {
        let store = store();
        let mut item = text("1", 1, "hi");
        item.receipt = ReceiptState::Read;
        store.upsert_message(&item).unwrap();
        item.receipt = ReceiptState::Sent;
        store.upsert_message(&item).unwrap();
        assert!(
            store
                .update_receipt(&c(), &m("1"), ReceiptState::Delivered)
                .unwrap()
        );
        let saved = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert_eq!(saved.receipt, ReceiptState::Read);

        store.upsert_message(&text("2", 2, "hi")).unwrap();
        store
            .update_receipt(&c(), &m("2"), ReceiptState::Delivered)
            .unwrap();
        let saved = store.get_message(&c(), &m("2")).unwrap().unwrap();
        assert_eq!(saved.receipt, ReceiptState::Delivered);
        assert!(
            !store
                .update_receipt(&c(), &m("none"), ReceiptState::Read)
                .unwrap()
        );
    }

    #[test]
    fn media_paths_survive_replacement_and_update() {
        let store = store();
        let original = image("1", "cat");
        store.upsert_message(&original).unwrap();
        let (local, thumb) = (Path::new("/m/f.jpg"), Path::new("/m/t.jpg"));
        assert!(
            store
                .update_media(&c(), &m("1"), &MediaStatus::Ready, Some(local), Some(thumb))
                .unwrap()
        );
        store
            .upsert_messages(std::slice::from_ref(&original))
            .unwrap();

        let media = |store: &SqliteChatStore| {
            let item = store.get_message(&c(), &m("1")).unwrap().unwrap();
            item.kind.media().unwrap().clone()
        };
        let saved = media(&store);
        assert_eq!(saved.local_path, Some(PathBuf::from(local)));
        assert_eq!(saved.thumbnail_path, Some(PathBuf::from(thumb)));
        assert_eq!(saved.status, MediaStatus::Ready);

        let failed = MediaStatus::Failed("nope".into());
        store
            .update_media(&c(), &m("1"), &failed, None, None)
            .unwrap();
        assert_eq!(media(&store).status, failed);
        assert_eq!(media(&store).local_path, Some(PathBuf::from(local)));

        let mut replaced = original;
        replaced.kind.media_mut().unwrap().local_path = Some("/m/new.jpg".into());
        store.upsert_message(&replaced).unwrap();
        assert_eq!(media(&store).local_path, Some("/m/new.jpg".into()));
        assert!(
            !store
                .update_media(&c(), &m("none"), &MediaStatus::Ready, None, None)
                .unwrap()
        );
    }

    #[test]
    fn upserts_never_undo_deletes_edits_stars_or_downgrade_content() {
        let store = store();
        let mut original = text("1", 1, "hello");
        original.starred = true;
        store.upsert_message(&original).unwrap();
        assert!(store.update_body(&c(), &m("1"), "edited").unwrap());
        let mut stale = text("1", 1, "hello");
        stale.starred = false;
        store.upsert_message(&stale).unwrap();
        let after = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert_eq!(after.kind, MessageKind::Text("edited".into()));
        assert!(after.edited && after.starred);

        let mut placeholder = text("1", 1, "");
        placeholder.kind = MessageKind::Unavailable;
        store.upsert_message(&placeholder).unwrap();
        let kept = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert_eq!(kept.kind, MessageKind::Text("edited".into()));

        assert!(store.mark_deleted(&c(), &m("1")).unwrap());
        store.upsert_message(&text("1", 1, "hello")).unwrap();
        assert!(store.get_message(&c(), &m("1")).unwrap().unwrap().deleted);
    }

    #[test]
    fn placeholders_are_replaced_by_the_real_message() {
        let store = store();
        let mut placeholder = text("p", 1, "");
        placeholder.kind = MessageKind::Unavailable;
        store.upsert_message(&placeholder).unwrap();
        store.upsert_message(&text("p", 1, "arrived")).unwrap();
        let real = store.get_message(&c(), &m("p")).unwrap().unwrap();
        assert_eq!(real.kind, MessageKind::Text("arrived".into()));
        assert_eq!(store.search_messages("arrived", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn merging_a_chat_into_itself_keeps_it() {
        let store = store();
        store.upsert_chat(&chat(&c().0, 1)).unwrap();
        store.upsert_message(&text("1", 1, "keep")).unwrap();
        assert!(store.merge_chat_atomic(&c(), &c()).unwrap().is_none());
        assert!(store.get_message(&c(), &m("1")).unwrap().is_some());
        assert!(store.get_chat(&c()).unwrap().is_some());
    }

    #[test]
    fn reactions_add_replace_remove() {
        let store = store();
        let item = text("1", 1, "hi");
        store.upsert_message(&item).unwrap();
        let set = |r: Reaction| store.set_reaction(&c(), &m("1"), &r).unwrap();
        let current = || store.get_message(&c(), &m("1")).unwrap().unwrap().reactions;

        assert!(set(reaction("a", "👍")));
        assert!(set(reaction("b", "🎉")));
        assert!(set(reaction("a", "❤️")));
        assert_eq!(current(), [reaction("a", "❤️"), reaction("b", "🎉")]);
        assert!(set(reaction("a", "")));
        assert_eq!(current(), [reaction("b", "🎉")]);
        assert!(
            !store
                .set_reaction(&c(), &m("none"), &reaction("a", "👍"))
                .unwrap()
        );

        let mut merged = item.clone();
        merged.reactions = vec![reaction("z", "🔥"), reaction("b", "")];
        store.upsert_message(&merged).unwrap();
        assert_eq!(current(), [reaction("z", "🔥")]);
        set(reaction("b", "🎉"));
        let mut replaced = item;
        replaced.reactions = vec![reaction("y", "👀")];
        store.replace_message(&replaced).unwrap();
        assert_eq!(current(), [reaction("y", "👀")]);
        assert!(store.delete_message(&c(), &m("1")).unwrap());
        assert_eq!(count(&store, "message_reactions"), 0);
    }

    #[test]
    fn edits_and_deletes_follow_the_index() {
        let store = store();
        store.upsert_message(&text("1", 1, "apple")).unwrap();
        store.upsert_message(&image("2", "banana")).unwrap();
        store.upsert_message(&text("2", 1, "banana")).unwrap();
        store.upsert_message(&image("3", "banana")).unwrap();

        assert!(store.update_body(&c(), &m("1"), "cherry").unwrap());
        assert!(store.update_body(&c(), &m("3"), "mango").unwrap());
        assert!(hits(&store, "apple").is_empty());
        assert_eq!(hits(&store, "cherry"), ["1"]);
        assert_eq!(hits(&store, "mango"), ["3"]);
        let edited = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert!(edited.edited);
        assert_eq!(edited.kind, MessageKind::Text("cherry".into()));
        assert!(!store.update_body(&c(), &m("none"), "x").unwrap());

        assert!(store.mark_deleted(&c(), &m("1")).unwrap());
        assert!(hits(&store, "cherry").is_empty());
        let tombstone = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert!(tombstone.deleted);
        store.update_body(&c(), &m("1"), "cherry").unwrap();
        store.upsert_message(&tombstone).unwrap();
        assert!(hits(&store, "cherry").is_empty());
        assert!(!store.mark_deleted(&c(), &m("none")).unwrap());

        assert!(store.delete_message(&c(), &m("2")).unwrap());
        assert!(!store.delete_message(&c(), &m("2")).unwrap());
        assert!(hits(&store, "banana").is_empty());
        assert_eq!(count(&store, "messages_fts"), 1);
    }

    #[test]
    fn search_ranges_filters_and_special_characters() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        store
            .upsert_message(&text("1", 1, "Reunión mañana a las 5"))
            .unwrap();
        let mut other = text("2", 2, "say \"hi\" OR NEAR(bye) reunion");
        other.chat_id = ChatId::new("orphan");
        store.upsert_message(&other).unwrap();
        store
            .upsert_message(&message(
                "3",
                3,
                MessageKind::Document {
                    media: MediaMeta::default(),
                    file_name: "report.pdf".into(),
                    caption: Some("quarterly\u{1}numbers".into()),
                },
            ))
            .unwrap();

        let found = store.search_messages("reunion", None, 10).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].chat_title, "orphan");
        assert_eq!(found[1].chat_title, "Title c");
        assert_eq!(found[1].sender_name, "Ana");
        let (start, end) = found[1].highlights[0];
        assert_eq!(&found[1].snippet[start..end], "Reunión");

        assert_eq!(
            store
                .search_messages("reunion", Some(&c()), 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.search_messages("reunion", None, 1).unwrap().len(), 1);

        let doc = &store.search_messages("report quarterly", None, 10).unwrap()[0];
        assert_eq!(doc.snippet, "report.pdf quarterly numbers");
        let matched: Vec<_> = doc
            .highlights
            .iter()
            .map(|&(s, e)| &doc.snippet[s..e])
            .collect();
        assert_eq!(matched, ["report", "quarterly"]);

        for query in [
            "\"hi\"",
            "OR",
            "NEAR(bye)",
            "\"",
            "*",
            "-",
            "a:b",
            "(",
            "^",
            "x\0y",
            "  ",
            "",
        ] {
            store.search_messages(query, None, 10).unwrap();
        }
        assert_eq!(hits(&store, "NEAR(bye)"), ["2"]);
        assert_eq!(hits(&store, "\"hi\" OR"), ["2"]);
    }

    #[test]
    fn raw_message_and_star_survive_upsert() {
        let store = store();
        let mut item = text("1", 1, "hi");
        assert!(!store.set_raw_message(&c(), &m("1"), &[1]).unwrap());
        store.upsert_message(&item).unwrap();
        assert_eq!(store.get_raw_message(&c(), &m("1")).unwrap(), None);
        assert!(store.set_raw_message(&c(), &m("1"), &[0, 255, 7]).unwrap());
        item.starred = true;
        store.upsert_message(&item).unwrap();
        assert_eq!(
            store.get_raw_message(&c(), &m("1")).unwrap(),
            Some(vec![0, 255, 7])
        );
        assert_eq!(store.get_raw_message(&c(), &m("none")).unwrap(), None);

        assert!(store.set_starred(&c(), &m("1"), false).unwrap());
        assert!(!store.get_message(&c(), &m("1")).unwrap().unwrap().starred);
        assert!(!store.set_starred(&c(), &m("none"), true).unwrap());
    }

    #[test]
    fn list_contacts_returns_sorted_saved_contacts() {
        let store = store();
        let contact = |id: &str, name: Option<&str>, push: Option<&str>, phone: Option<&str>| {
            ContactInfo {
                id: UserId::new(id),
                name: name.map(str::to_owned),
                push_name: push.map(str::to_owned),
                phone: phone.map(str::to_owned),
                about: None,
                avatar_path: None,
            }
        };
        let zoe = contact("zoe@s.whatsapp.net", Some("Zoe"), None, None);
        let ana = contact("ana@s.whatsapp.net", None, Some("Ana Push"), None);
        let bob = contact("bob@s.whatsapp.net", Some("bob"), None, None);
        let phone = contact("15551234567@s.whatsapp.net", None, None, Some("15551234567"));
        for c in [&zoe, &ana, &bob, &phone] {
            store.upsert_contact(c).unwrap();
        }
        let list = store.list_contacts().unwrap();
        let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ana@s.whatsapp.net",
                "bob@s.whatsapp.net",
                "zoe@s.whatsapp.net",
                "15551234567@s.whatsapp.net"
            ]
        );
        assert!(store.list_contacts().unwrap().contains(&zoe));
    }

    #[test]
    fn list_starred_messages_filters_chat_deleted_and_limits_newest_first() {
        let store = store();
        let mut a_old = text("a-old", 100, "old star");
        a_old.chat_id = ChatId::new("a");
        a_old.starred = true;
        let mut a_new = text("a-new", 300, "new star");
        a_new.chat_id = ChatId::new("a");
        a_new.starred = true;
        let mut b_star = text("b-star", 200, "b star");
        b_star.chat_id = ChatId::new("b");
        b_star.starred = true;
        let mut plain = text("a-plain", 400, "not starred");
        plain.chat_id = ChatId::new("a");
        let mut deleted = text("a-deleted", 500, "deleted star");
        deleted.chat_id = ChatId::new("a");
        deleted.starred = true;
        deleted.deleted = true;
        let mut reacted = text("a-reacted", 250, "reacted star");
        reacted.chat_id = ChatId::new("a");
        reacted.starred = true;
        reacted.reactions = vec![reaction("u", "👍")];
        store
            .upsert_messages(&[a_old, a_new.clone(), b_star, plain, deleted, reacted])
            .unwrap();

        let all_ids: Vec<String> = store
            .list_starred_messages(None, 10)
            .unwrap()
            .into_iter()
            .map(|m| m.id.0)
            .collect();
        assert_eq!(all_ids, ["a-new", "a-reacted", "b-star", "a-old"]);
        let limited = store.list_starred_messages(None, 2).unwrap();
        assert_eq!(ids(&limited), ["a-new", "a-reacted"]);
        assert_eq!(limited[1].reactions.len(), 1);

        let a = ChatId::new("a");
        assert_eq!(
            ids(&store.list_starred_messages(Some(&a), 10).unwrap()),
            ["a-new", "a-reacted", "a-old"]
        );
        assert!(store.list_starred_messages(None, 0).unwrap().is_empty());
        assert!(
            store
                .list_starred_messages(Some(&ChatId::new("missing")), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn migrate_v10_to_v11_adds_starred_index() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v11-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            let mut item = text("starred", 10, "keep me");
            item.chat_id = ChatId::new("c");
            item.starred = true;
            store.upsert_message(&item).unwrap();
            store
                .conn()
                .execute_batch(
                    "DROP INDEX messages_starred;
                     PRAGMA user_version = 10;",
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
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'messages_starred')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists);
            let plan: Vec<String> = conn
                .prepare(
                    "EXPLAIN QUERY PLAN SELECT id FROM messages
                     WHERE starred = 1 AND deleted = 0
                     ORDER BY timestamp DESC, id DESC LIMIT 10",
                )
                .unwrap()
                .query_map([], |row| row.get(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(
                plan.iter().any(|step| step.contains("messages_starred")),
                "{plan:?}"
            );
        }
        let cid = ChatId::new("c");
        let found = reopened.list_starred_messages(Some(&cid), 10).unwrap();
        assert_eq!(ids(&found), ["starred"]);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn migrate_v13_to_v14_adds_message_receipts_and_preserves_messages() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v14-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("old", 9, "hello")).unwrap();
            store
                .conn()
                .execute_batch(
                    "DROP TABLE message_receipts;
                     PRAGMA user_version = 13;",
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
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'table' AND name = 'message_receipts')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists);
        }
        let message = reopened
            .get_message(&c(), &m("old"))
            .unwrap()
            .expect("existing message preserved");
        assert_eq!(message.kind, MessageKind::Text("hello".into()));
        let user = UserId::new("ana@s.whatsapp.net");
        assert!(
            reopened
                .record_message_receipt(
                    &c(),
                    &m("old"),
                    &user,
                    ReceiptState::Delivered,
                    false,
                    123,
                )
                .unwrap()
        );
        let receipts = reopened.list_message_receipts(&c(), &m("old")).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].user_id, user);
        assert_eq!(receipts[0].delivered_at, Some(123));
        assert_eq!(receipts[0].read_at, None);
        assert_eq!(receipts[0].played_at, None);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn message_receipts_preserve_earliest_timestamps_and_require_message() {
        let store = store();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("m1", 9, "hello")).unwrap();
        let user = UserId::new("bob@s.whatsapp.net");
        assert!(store
            .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 200)
            .unwrap());
        assert!(store
            .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 150)
            .unwrap());
        assert!(store
            .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 180)
            .unwrap());
        assert!(store
            .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Read, false, 220)
            .unwrap());
        assert!(store
            .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Read, true, 205)
            .unwrap());
        let receipts = store.list_message_receipts(&c(), &m("m1")).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].delivered_at, Some(150));
        assert_eq!(receipts[0].read_at, Some(205));
        assert_eq!(receipts[0].played_at, Some(205));

        assert!(!store
            .record_message_receipt(
                &c(),
                &m("missing"),
                &user,
                ReceiptState::Delivered,
                false,
                100,
            )
            .unwrap());
        assert!(store.list_message_receipts(&c(), &m("missing")).unwrap().is_empty());
        assert_eq!(count(&store, "message_receipts"), 1);
    }

    #[test]
    fn merge_chat_moves_and_merges_message_receipts_and_delete_clears_them() {
        let store = store();
        let lid = ChatId::new("100@lid");
        let pn = ChatId::new("15550001111@s.whatsapp.net");
        store.upsert_chat(&chat("100@lid", 10)).unwrap();
        store.upsert_chat(&chat("15550001111@s.whatsapp.net", 5)).unwrap();
        let mut target_msg = text("m1", 9, "hello");
        target_msg.chat_id = pn.clone();
        let mut source_msg = target_msg.clone();
        source_msg.chat_id = lid.clone();
        let mut unique_msg = text("m2", 10, "unique");
        unique_msg.chat_id = lid.clone();
        store.upsert_messages(&[target_msg, source_msg, unique_msg]).unwrap();

        let bob = UserId::new("bob@s.whatsapp.net");
        let carol = UserId::new("carol@s.whatsapp.net");
        store
            .record_message_receipt(&pn, &m("m1"), &bob, ReceiptState::Delivered, false, 250)
            .unwrap();
        store
            .record_message_receipt(&lid, &m("m1"), &bob, ReceiptState::Delivered, false, 300)
            .unwrap();
        store
            .record_message_receipt(&lid, &m("m1"), &bob, ReceiptState::Read, true, 280)
            .unwrap();
        store
            .record_message_receipt(&lid, &m("m2"), &carol, ReceiptState::Delivered, false, 150)
            .unwrap();

        let (_, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
        assert!(moved);
        let merged = store.list_message_receipts(&pn, &m("m1")).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].delivered_at, Some(250));
        assert_eq!(merged[0].read_at, Some(280));
        assert_eq!(merged[0].played_at, Some(280));
        let unique = store.list_message_receipts(&pn, &m("m2")).unwrap();
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].user_id, carol);
        assert_eq!(unique[0].delivered_at, Some(150));
        assert!(store.list_message_receipts(&lid, &m("m1")).unwrap().is_empty());
        let source_count = store
            .conn()
            .query_row(
                "SELECT count(*) FROM message_receipts WHERE chat_id = ?1",
                [&lid.0],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(source_count, 0);

        assert!(store.delete_chat(&pn).unwrap());
        assert_eq!(count(&store, "message_receipts"), 0);
    }

    #[test]
    fn clearing_and_deleting_messages_removes_their_receipts() {
        let store = store();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store
            .upsert_messages(&[text("old", 10, "old"), text("new", 20, "new")])
            .unwrap();
        let user = UserId::new("ana@s.whatsapp.net");
        for id in ["old", "new"] {
            store
                .record_message_receipt(
                    &c(),
                    &m(id),
                    &user,
                    ReceiptState::Delivered,
                    false,
                    100,
                )
                .unwrap();
        }
        assert_eq!(store.clear_messages_before(&c(), 10, true).unwrap(), 1);
        assert_eq!(count(&store, "message_receipts"), 1);
        assert!(store.delete_message(&c(), &m("new")).unwrap());
        assert_eq!(count(&store, "message_receipts"), 0);
    }

    #[test]
    fn migrate_v12_to_v13_adds_chat_and_message_meta() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v13-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("old", 9, "hello")).unwrap();
            store
                .conn()
                .execute_batch(
                    "ALTER TABLE chats DROP COLUMN ephemeral_expiration;
                     ALTER TABLE chats DROP COLUMN pinned_message_id;
                     ALTER TABLE chats DROP COLUMN pinned_until;
                     ALTER TABLE messages DROP COLUMN view_once;
                     ALTER TABLE messages DROP COLUMN view_once_opened;
                     ALTER TABLE messages DROP COLUMN kept;
                     ALTER TABLE messages DROP COLUMN ephemeral_expiration;
                     ALTER TABLE messages DROP COLUMN link_preview_json;
                     PRAGMA user_version = 12;",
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
        }
        let cid = ChatId::new("c");
        let summary = reopened.get_chat(&cid).unwrap().unwrap();
        assert_eq!(summary.ephemeral_expiration, 0);
        assert_eq!(summary.pinned_message_id, None);
        assert_eq!(summary.pinned_until, None);
        let old = reopened
            .get_message(&cid, &MessageId::new("old"))
            .unwrap()
            .unwrap();
        assert!(!old.view_once);
        assert!(!old.view_once_opened);
        assert!(!old.kept);
        assert_eq!(old.ephemeral_expiration, 0);
        assert_eq!(old.link_preview, None);

        assert!(reopened.set_chat_ephemeral(&cid, 86_400).unwrap());
        assert!(reopened
            .set_chat_pinned_message(&cid, Some(&MessageId::new("old")), Some(500))
            .unwrap());
        assert!(reopened.set_message_kept(&cid, &MessageId::new("old"), true).unwrap());
        assert!(reopened
            .mark_view_once_opened(&cid, &MessageId::new("old"))
            .unwrap());
        let updated = reopened.get_chat(&cid).unwrap().unwrap();
        assert_eq!(updated.ephemeral_expiration, 86_400);
        assert_eq!(updated.pinned_message_id, Some(MessageId::new("old")));
        assert_eq!(updated.pinned_until, Some(500));
        let updated_message = reopened
            .get_message(&cid, &MessageId::new("old"))
            .unwrap()
            .unwrap();
        assert!(updated_message.kept);
        assert!(updated_message.view_once_opened);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stores_chat_and_message_meta_and_preserves_opened_and_kept() {
        let store = store();
        let mut summary = chat("c", 10);
        summary.ephemeral_expiration = 86_400;
        summary.pinned_message_id = Some(m("pin"));
        summary.pinned_until = Some(900);
        store.upsert_chat(&summary).unwrap();
        assert_eq!(store.get_chat(&c()).unwrap(), Some(summary));

        let mut item = text("m1", 10, "secret");
        item.view_once = true;
        item.ephemeral_expiration = 604_800;
        item.kept = true;
        item.link_preview = Some(LinkPreview {
            url: "https://example.com".into(),
            title: Some("Example".into()),
            description: Some("Desc".into()),
            canonical_url: Some("https://example.com".into()),
            thumbnail_path: Some("/tmp/link.jpg".into()),
        });
        store.upsert_message(&item).unwrap();
        let loaded = store.get_message(&c(), &m("m1")).unwrap().unwrap();
        assert!(loaded.view_once);
        assert_eq!(loaded.ephemeral_expiration, 604_800);
        assert!(loaded.kept);
        assert_eq!(loaded.link_preview, item.link_preview);
        assert!(store.mark_view_once_opened(&c(), &m("m1")).unwrap());

        let mut resent = item.clone();
        resent.kept = false;
        resent.ephemeral_expiration = 0;
        resent.link_preview = None;
        store.upsert_message(&resent).unwrap();
        let merged = store.get_message(&c(), &m("m1")).unwrap().unwrap();
        assert!(merged.view_once_opened);
        assert!(merged.kept);
        assert_eq!(merged.ephemeral_expiration, 604_800);
        assert!(merged.link_preview.is_some());
    }

    #[test]
    fn contacts_groups_settings_and_clear() {
        let store = store();
        let contact = ContactInfo {
            id: UserId::new("u"),
            name: Some("Ana".into()),
            push_name: None,
            phone: Some("15551234567".into()),
            about: None,
            avatar_path: Some("/a.jpg".into()),
        };
        let group = GroupInfo {
            id: ChatId::new("g"),
            subject: "Team".into(),
            description: None,
            owner: Some(UserId::new("u")),
            created_at: Some(5),
            participants: vec![GroupParticipant {
                id: UserId::new("u"),
                name: None,
                is_admin: true,
                is_super_admin: false,
                wire: None,
            }],
            admins_only: true,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        };
        store.upsert_contact(&contact).unwrap();
        store.upsert_group(&group).unwrap();
        assert_eq!(
            store.get_contact(&contact.id).unwrap(),
            Some(contact.clone())
        );
        assert_eq!(store.get_group(&group.id).unwrap(), Some(group.clone()));

        assert_eq!(store.load_settings().unwrap(), AppSettings::default());
        let settings = AppSettings {
            theme: ThemePreference::Dark,
            download_dir: Some("/dl".into()),
            ..AppSettings::default()
        };
        store.save_settings(&AppSettings::default()).unwrap();
        store.save_settings(&settings).unwrap();
        assert_eq!(store.load_settings().unwrap(), settings);

        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("1", 1, "secret");
        item.reactions = vec![reaction("a", "👍")];
        store.upsert_message(&item).unwrap();
        store
            .record_message_receipt(
                &c(),
                &m("1"),
                &UserId::new("u1"),
                ReceiptState::Delivered,
                false,
                50,
            )
            .unwrap();
        store.clear_account_data().unwrap();

        for table in [
            "chats",
            "messages",
            "message_reactions",
            "message_receipts",
            "messages_fts",
            "contacts",
            "groups",
        ] {
            assert_eq!(count(&store, table), 0, "{table}");
        }
        assert_eq!(store.get_contact(&contact.id).unwrap(), None);
        assert_eq!(store.get_group(&group.id).unwrap(), None);
        assert_eq!(store.load_settings().unwrap(), settings);
    }

    #[test]
    fn set_receipt_failed_overrides_sent_and_merge_unions_reactions_and_edits() {
        let store = store();
        let lid = ChatId::new("100@lid");
        let pn = ChatId::new("15550001111@s.whatsapp.net");
        let mut out = text("out-1", 10, "hello");
        out.chat_id = pn.clone();
        out.receipt = ReceiptState::Sent;
        store
            .upsert_chat(&chat("15550001111@s.whatsapp.net", 10))
            .unwrap();
        store.upsert_message(&out).unwrap();
        assert!(store.set_receipt_failed(&pn, &m("out-1")).unwrap());
        assert_eq!(
            store
                .get_message(&pn, &m("out-1"))
                .unwrap()
                .unwrap()
                .receipt,
            ReceiptState::Failed
        );

        let mut dup_pn = text("dup-1", 20, "orig");
        dup_pn.chat_id = pn.clone();
        dup_pn.outgoing = false;
        dup_pn.sender_id = UserId::new(pn.as_str());
        dup_pn.reactions = vec![reaction("other@s.whatsapp.net", "👍")];
        store.upsert_message(&dup_pn).unwrap();

        let mut dup_lid = text("dup-1", 20, "edited body");
        dup_lid.chat_id = lid.clone();
        dup_lid.outgoing = false;
        dup_lid.edited = true;
        dup_lid.sender_id = UserId::new(lid.as_str());
        dup_lid.reactions = vec![reaction("100@lid", "❤️")];
        store.upsert_chat(&chat("100@lid", 20)).unwrap();
        store.upsert_message(&dup_lid).unwrap();

        let merged = store.merge_chat_atomic(&lid, &pn).unwrap();
        assert!(merged.is_some());
        let saved = store.get_message(&pn, &m("dup-1")).unwrap().unwrap();
        assert!(saved.edited);
        assert_eq!(saved.kind, MessageKind::Text("edited body".into()));
        assert!(
            saved
                .reactions
                .iter()
                .any(|r| r.sender_id.as_str() == pn.as_str() && r.emoji == "❤️")
        );
        assert!(
            saved
                .reactions
                .iter()
                .any(|r| r.sender_id.as_str() == "other@s.whatsapp.net" && r.emoji == "👍")
        );
        let hits = store.search_messages("edited", Some(&pn), 10).unwrap();
        assert_eq!(hits.len(), 1);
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
    fn pending_mutations_round_trip_dedupe_merge_delete_and_prune() {
        let store = store();
        let cid = c();
        let target = m("m1");
        let author = UserId::new("u");
        let edit = PendingMutation {
            chat_id: cid.clone(),
            target_id: target.clone(),
            author_id: author.clone(),
            from_me: false,
            timestamp: 200,
            kind: PendingMutationKind::Edit {
                body: "edited".into(),
            },
        };
        let react = PendingMutation {
            chat_id: cid.clone(),
            target_id: target.clone(),
            author_id: author.clone(),
            from_me: false,
            timestamp: 100,
            kind: PendingMutationKind::React {
                emoji: "👍".into()
            },
        };
        store.save_pending_mutation(&edit).unwrap();
        let mut duplicate = edit.clone();
        duplicate.timestamp = 300;
        store.save_pending_mutation(&duplicate).unwrap();
        store.save_pending_mutation(&react).unwrap();
        assert_eq!(
            store.take_pending_mutations(&cid, &target).unwrap(),
            vec![react, edit]
        );
        assert!(
            store
                .take_pending_mutations(&cid, &target)
                .unwrap()
                .is_empty()
        );

        let from = ChatId::new("111@lid");
        let into = ChatId::new("111@s.whatsapp.net");
        store.upsert_chat(&chat(&into.0, 1)).unwrap();
        let mut source_chat = chat(&from.0, 1);
        source_chat.id = from.clone();
        store.upsert_chat(&source_chat).unwrap();
        let moving = PendingMutation {
            chat_id: from.clone(),
            target_id: m("mv"),
            author_id: UserId::new(from.as_str()),
            from_me: false,
            timestamp: 10,
            kind: PendingMutationKind::Revoke { admin: false },
        };
        store.save_pending_mutation(&moving).unwrap();
        store.merge_chat_atomic(&from, &into).unwrap().unwrap();
        let mut merged = moving;
        merged.chat_id = into.clone();
        merged.author_id = UserId::new(into.as_str());
        assert_eq!(
            store.take_pending_mutations(&into, &m("mv")).unwrap(),
            vec![merged]
        );
        assert!(
            store
                .take_pending_mutations(&from, &m("mv"))
                .unwrap()
                .is_empty()
        );

        let doomed = ChatId::new("doomed");
        store.upsert_chat(&chat("doomed", 1)).unwrap();
        store
            .save_pending_mutation(&PendingMutation {
                chat_id: doomed.clone(),
                target_id: m("gone"),
                author_id: UserId::new("x"),
                from_me: false,
                timestamp: 10,
                kind: PendingMutationKind::React {
                    emoji: "❤️".into()
                },
            })
            .unwrap();
        assert!(store.delete_chat(&doomed).unwrap());
        assert!(
            store
                .take_pending_mutations(&doomed, &m("gone"))
                .unwrap()
                .is_empty()
        );

        for (target_id, timestamp) in [("old0", 0), ("old", 50), ("new", 150)] {
            store
                .save_pending_mutation(&PendingMutation {
                    chat_id: cid.clone(),
                    target_id: m(target_id),
                    author_id: UserId::new("u"),
                    from_me: true,
                    timestamp,
                    kind: PendingMutationKind::Edit {
                        body: target_id.to_owned(),
                    },
                })
                .unwrap();
        }
        assert_eq!(store.prune_pending_mutations_before(100).unwrap(), 1);
        assert!(
            store
                .take_pending_mutations(&cid, &m("old"))
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .take_pending_mutations(&cid, &m("old0"))
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .take_pending_mutations(&cid, &m("new"))
                .unwrap()
                .is_empty()
        );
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
    fn history_sync_staging_is_idempotent_rejects_conflicts_and_reclaims_blobs() {
        let store = store();
        let key = StagedHistoryKey {
            chat: "me@s.whatsapp.net".into(),
            sender: "me@s.whatsapp.net".into(),
            id: "sync-1".into(),
        };
        let meta = StagedHistoryMeta {
            sync_type: Some(0),
            chunk_order: Some(1),
            progress: Some(40),
            session_id: Some("session-1".into()),
        };
        let notification = b"notification-bytes".to_vec();
        store
            .stage_history_notification(&key, &meta, &notification, 100)
            .unwrap();
        store
            .stage_history_notification(&key, &meta, &notification, 101)
            .unwrap();
        assert!(matches!(
            store.stage_history_notification(&key, &meta, b"other", 102),
            Err(StorageError::Corrupt(_))
        ));
        assert_eq!(
            store
                .list_pending_staged_history_notifications(200)
                .unwrap(),
            vec![StagedHistoryNotification {
                key: key.clone(),
                notification: notification.clone(),
                created_at: 100,
            }]
        );

        let compressed = b"compressed-chunk-bytes".to_vec();
        let chunk_meta = StagedHistoryMeta {
            sync_type: Some(0),
            chunk_order: Some(2),
            progress: Some(55),
            session_id: Some("session-2".into()),
        };
        store
            .stage_history_chunk(&key, &chunk_meta, &compressed, 110)
            .unwrap();
        store
            .stage_history_chunk(&key, &chunk_meta, &compressed, 111)
            .unwrap();
        assert!(matches!(
            store.stage_history_chunk(&key, &chunk_meta, b"different", 112),
            Err(StorageError::Corrupt(_))
        ));
        assert_eq!(
            store.list_pending_staged_history_chunks().unwrap(),
            vec![StagedHistoryChunk {
                key: key.clone(),
                meta: chunk_meta.clone(),
                compressed: compressed.clone(),
            }]
        );
        assert!(
            store
                .list_pending_staged_history_notifications(200)
                .unwrap()
                .is_empty()
        );

        let hash = crate::storage::sha256_hex(&compressed);
        assert_eq!(
            store.mark_staged_history_ingested_by_hash(&hash).unwrap(),
            1
        );
        assert!(
            store
                .list_pending_staged_history_chunks()
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .list_pending_staged_history_notifications(200)
                .unwrap()
                .is_empty()
        );
        let blobs: (Option<Vec<u8>>, Option<Vec<u8>>) = store
            .conn()
            .query_row(
                "SELECT notification, compressed FROM history_sync_staging
                 WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                [&key.chat, &key.sender, &key.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(blobs, (None, None));
        assert!(matches!(
            store.stage_history_notification(&key, &meta, b"other", 120),
            Err(StorageError::Corrupt(_))
        ));
        assert!(matches!(
            store.stage_history_chunk(&key, &chunk_meta, b"different", 120),
            Err(StorageError::Corrupt(_))
        ));
        assert_eq!(
            store.mark_staged_history_ingested_by_hash(&hash).unwrap(),
            0
        );

        let second = StagedHistoryKey {
            id: "sync-2".into(),
            ..key.clone()
        };
        store
            .stage_history_chunk(&second, &chunk_meta, b"chunk-two", 130)
            .unwrap();
        assert!(store.mark_staged_history_ingested_by_key(&second).unwrap());
        assert!(!store.mark_staged_history_ingested_by_key(&second).unwrap());
        assert!(
            store
                .list_pending_staged_history_chunks()
                .unwrap()
                .is_empty()
        );

        store.clear_account_data().unwrap();
        assert_eq!(count(&store, "history_sync_staging"), 0);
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
        let old = reopened.get_message(&chat_id, &MessageId::new("old")).unwrap().unwrap();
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
            store.get_message(&chat_id, &MessageId::new("old")).unwrap().unwrap().mentions
        };
        assert_eq!(read(&reopened), tagged.mentions);

        reopened.upsert_message(&old).unwrap();
        assert_eq!(read(&reopened), tagged.mentions);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn batched_reactions_preserve_order_across_large_page() {
        let store = store();
        let mut expected = Vec::new();
        let mut batch = Vec::new();
        for i in 0..60 {
            let id = format!("m{i:02}");
            let mut item = text(&id, i as i64 + 1, &id);
            item.reactions = if i % 7 == 0 {
                vec![
                    reaction("a", "👍"),
                    reaction("b", "🎉"),
                    reaction("c", "🔥"),
                ]
            } else if i % 3 == 0 {
                vec![reaction("b", "🎉"), reaction("a", "👍")]
            } else {
                Vec::new()
            };
            expected.push((id, item.reactions.clone()));
            batch.push(item);
        }
        store.upsert_messages(&batch).unwrap();
        let page = store.list_messages(&c(), None, 60).unwrap();
        assert_eq!(page.len(), 60);
        for message in page {
            let (_, reactions) = expected
                .iter()
                .find(|(id, _)| id == message.id.as_str())
                .unwrap();
            assert_eq!(&message.reactions, reactions, "{}", message.id.0);
        }
    }

    #[test]
    fn get_messages_by_ids_and_commit_history_conversation_are_atomic_and_complete() {
        let store = store();
        let cid = c();
        store.upsert_chat(&chat("c", 1000)).unwrap();

        let mut origin = text("origin", 100, "original");
        origin.receipt = ReceiptState::Pending;
        store.upsert_message(&origin).unwrap();
        let mut reply = text("reply", 50, "quoted");
        reply.reply_to = Some(QuotedMessage {
            message_id: m("origin"),
            sender_name: "Ana".into(),
            preview: "original".into(),
            thumbnail_path: None,
            remote_jid: None,
        });
        store.upsert_message(&reply).unwrap();
        store
            .upsert_message(&text("doomed", 60, "vanishword"))
            .unwrap();
        store.upsert_message(&text("plain", 70, "plain")).unwrap();
        let mut reacted = text("reacted", 80, "with reactions");
        reacted.reactions = vec![reaction("a", "👍"), reaction("b", "🎉")];
        store.upsert_message(&reacted).unwrap();

        let found = store
            .get_messages_by_ids(&cid, &[m("origin"), m("reacted"), m("missing")])
            .unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.contains_key(&m("origin")));
        assert!(!found.contains_key(&m("missing")));
        assert_eq!(
            found.get(&m("reacted")).unwrap().reactions,
            vec![reaction("a", "👍"), reaction("b", "🎉")]
        );
        assert!(store.get_messages_by_ids(&cid, &[]).unwrap().is_empty());

        let updates = vec![
            HistoryExistingUpdate {
                id: m("origin"),
                timestamp: Some(1_000),
                mark_deleted: false,
                mark_starred: true,
                receipt: Some(ReceiptState::Delivered),
            },
            HistoryExistingUpdate {
                id: m("doomed"),
                timestamp: None,
                mark_deleted: true,
                mark_starred: false,
                receipt: None,
            },
            HistoryExistingUpdate {
                id: m("plain"),
                timestamp: None,
                mark_deleted: false,
                mark_starred: true,
                receipt: None,
            },
            HistoryExistingUpdate {
                id: m("missing"),
                timestamp: Some(1),
                mark_deleted: true,
                mark_starred: true,
                receipt: Some(ReceiptState::Read),
            },
        ];
        let mut incoming = text("incoming", 90, "fresh");
        incoming.chat_id = cid.clone();
        let mut wire_msg = text("wired", 95, "wired");
        wire_msg.chat_id = cid.clone();
        let raw_bytes = vec![9u8, 8, 7];
        let changed = store
            .commit_history_conversation(
                &cid,
                &updates,
                &[incoming, wire_msg],
                &[(m("incoming"), raw_bytes.clone())],
                &[(m("wired"), "999@lid".to_owned())],
            )
            .unwrap();
        assert_eq!(changed.len(), 3);
        assert!(changed.contains(&m("origin")));
        assert!(changed.contains(&m("doomed")));
        assert!(changed.contains(&m("plain")));
        assert!(!changed.contains(&m("missing")));

        let origin = store.get_message(&cid, &m("origin")).unwrap().unwrap();
        assert_eq!(origin.timestamp, 49);
        assert!(origin.starred);
        assert_eq!(origin.receipt, ReceiptState::Delivered);
        assert!(hits(&store, "vanishword").is_empty());
        assert!(
            store
                .get_message(&cid, &m("doomed"))
                .unwrap()
                .unwrap()
                .deleted
        );
        assert!(
            store
                .get_message(&cid, &m("plain"))
                .unwrap()
                .unwrap()
                .starred
        );
        assert_eq!(
            store.get_raw_message(&cid, &m("incoming")).unwrap(),
            Some(raw_bytes)
        );
        assert_eq!(
            store.get_wire_sender(&cid, &m("wired")).unwrap(),
            Some("999@lid".to_owned())
        );
        let incoming = store.get_message(&cid, &m("incoming")).unwrap().unwrap();
        assert_eq!(incoming.kind, MessageKind::Text("fresh".into()));
        let wired = store.get_message(&cid, &m("wired")).unwrap().unwrap();
        assert_eq!(wired.timestamp, 95);
        assert!(store.get_message(&cid, &m("missing")).unwrap().is_none());
    }

    #[test]
    fn migrate_v11_to_v12_creates_message_secrets_and_preserves_messages() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v12-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("m1", 10, "keep me")).unwrap();
            let conn = store.conn();
            conn.execute_batch(
                "DROP TABLE message_secrets;
                 PRAGMA user_version = 11;",
            )
            .unwrap();
        }
        let reopened = SqliteChatStore::open(&path).unwrap();
        let version: u32 = reopened
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(reopened.get_message(&c(), &m("m1")).unwrap().unwrap().kind, MessageKind::Text("keep me".into()));
        let secret = vec![7u8; 32];
        assert!(reopened.set_message_secret(&c(), &m("m1"), &secret).unwrap());
        assert_eq!(reopened.get_message_secret(&c(), &m("m1")).unwrap(), Some(secret));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn message_secrets_follow_merge_and_disappear_on_delete_and_wipe() {
        let store = store();
        let secret = vec![9u8; 32];
        store.upsert_chat(&chat("c", 1)).unwrap();
        store.upsert_message(&text("m1", 1, "hello")).unwrap();
        assert!(store.set_message_secret(&c(), &m("m1"), &secret).unwrap());
        assert_eq!(store.get_message_secret(&c(), &m("m1")).unwrap(), Some(secret.clone()));
        assert!(store.set_message_secret(&c(), &m("m1"), &[1u8; 32]).unwrap());
        assert_eq!(store.get_message_secret(&c(), &m("m1")).unwrap(), Some(vec![1u8; 32]));

        assert!(store.delete_chat(&c()).unwrap());
        assert_eq!(store.get_message_secret(&c(), &m("m1")).unwrap(), None);

        let from = ChatId::new("from");
        let into = ChatId::new("into");
        let mut from_chat = chat("from", 5);
        from_chat.id = from.clone();
        let mut into_chat = chat("into", 1);
        into_chat.id = into.clone();
        store.upsert_chat(&from_chat).unwrap();
        store.upsert_chat(&into_chat).unwrap();
        let mut message = text("m2", 5, "move me");
        message.chat_id = from.clone();
        store.upsert_message(&message).unwrap();
        store.set_message_secret(&from, &m("m2"), &secret).unwrap();
        assert!(store.merge_chat_atomic(&from, &into).unwrap().is_some());
        assert_eq!(store.get_message_secret(&from, &m("m2")).unwrap(), None);
        assert_eq!(store.get_message_secret(&into, &m("m2")).unwrap(), Some(secret.clone()));

        store.set_message_secret(&into, &m("m2"), &secret).unwrap();
        store.clear_account_data().unwrap();
        assert_eq!(store.get_message_secret(&into, &m("m2")).unwrap(), None);
        assert_eq!(count(&store, "message_secrets"), 0);
    }

    #[test]
    fn update_message_kind_persists_poll_votes_without_touching_media_columns() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("p1", 1, "placeholder");
        item.kind = MessageKind::Poll {
            question: "Lunch?".into(),
            options: vec![
                crate::domain::PollOption { name: "Yes".into() },
                crate::domain::PollOption { name: "No".into() },
            ],
            selectable_count: 1,
            is_quiz: false,
            correct_option: None,
            votes: vec![],
        };
        store.upsert_message(&item).unwrap();
        let mut updated = item.kind.clone();
        assert!(updated.apply_poll_vote(crate::domain::PollVote {
            voter_id: crate::domain::UserId::new("bob"),
            voter_name: Some("Bob".into()),
            selected: vec!["Yes".into()],
            timestamp: 42,
        }));
        assert!(store.update_message_kind(&c(), &m("p1"), &updated).unwrap());
        assert!(!store.update_message_kind(&c(), &m("missing"), &updated).unwrap());
        let saved = store.get_message(&c(), &m("p1")).unwrap().unwrap();
        assert_eq!(saved.kind, updated);
        let MessageKind::Poll { votes, .. } = &saved.kind else {
            panic!("expected poll");
        };
        assert_eq!(votes.len(), 1);
        assert_eq!(votes[0].selected, vec!["Yes".to_owned()]);
    }

    #[test]
    fn list_chat_gallery_returns_media_docs_and_links_newest_first() {
        let store = store();
        let mut image = text("img", 100, "photo");
        image.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("look".into()),
        };
        let mut video = text("vid", 200, "video");
        video.kind = MessageKind::Video {
            media: MediaMeta {
                mime_type: "video/mp4".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: Some(4),
            gif_playback: false,
        };
        let mut doc = text("doc", 300, "report.pdf");
        doc.kind = MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "report.pdf".into(),
            caption: None,
        };
        let link = text("link", 400, "see https://example.com/news today");
        let mut preview = text("preview", 500, "https://preview.test");
        preview.link_preview = Some(LinkPreview {
            url: "https://preview.test/article".into(),
            title: Some("Preview".into()),
            description: None,
            canonical_url: None,
            thumbnail_path: None,
        });
        let plain = text("plain", 600, "just words");
        let mut deleted = text("deleted", 700, "https://deleted.test");
        deleted.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        };
        deleted.deleted = true;
        let mut other = text("other", 800, "https://other.test");
        other.chat_id = ChatId::new("other");
        store
            .upsert_messages(&[
                image, video, doc, link, preview, plain, deleted, other,
            ])
            .unwrap();
        let gallery = store.list_chat_gallery(&c(), 10).unwrap();
        assert_eq!(
            ids(&gallery),
            ["preview", "link", "doc", "vid", "img"]
        );
        assert_eq!(
            ids(&store.list_chat_gallery(&c(), 2).unwrap()),
            ["preview", "link"]
        );
        assert!(store.list_chat_gallery(&c(), 0).unwrap().is_empty());
        assert!(
            store
                .list_chat_gallery(&ChatId::new("missing"), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn list_common_groups_filters_by_participant_and_sorts_by_subject() {
        let store = store();
        let group = |id: &str, subject: &str, members: &[&str]| GroupInfo {
            id: ChatId::new(id),
            subject: subject.into(),
            description: None,
            owner: None,
            created_at: None,
            participants: members
                .iter()
                .map(|member| GroupParticipant {
                    id: UserId::new(*member),
                    name: None,
                    is_admin: false,
                    is_super_admin: false,
                    wire: None,
                })
                .collect(),
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        };
        store
            .upsert_group(&group("g1", "Zebra", &["u", "other"]))
            .unwrap();
        store
            .upsert_group(&group("g2", "alpha", &["u"]))
            .unwrap();
        store
            .upsert_group(&group("g3", "Beta", &["other"]))
            .unwrap();
        let common = store.list_common_groups(&UserId::new("u")).unwrap();
        assert_eq!(
            common
                .iter()
                .map(|g| g.subject.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "Zebra"]
        );
        assert!(
            store
                .list_common_groups(&UserId::new("nobody"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn filtered_search_combines_query_and_media_types_without_query() {
        let store = store();
        let mut photo = text("photo", 100, "beach day");
        photo.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("beach day".into()),
        };
        let mut video = text("video", 200, "surf clip");
        video.kind = MessageKind::Video {
            media: MediaMeta::default(),
            caption: Some("surf clip".into()),
            duration_secs: Some(2),
            gif_playback: false,
        };
        let gif = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: Some("party gif".into()),
            duration_secs: None,
            gif_playback: true,
        };
        let mut gif_msg = text("gif", 250, "party");
        gif_msg.kind = gif;
        let mut audio = text("audio", 300, "");
        audio.kind = MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: Some(5),
            ptt: true,
            waveform: Vec::new(),
        };
        let mut doc = text("doc", 400, "quarterly report");
        doc.kind = MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "quarterly-report.pdf".into(),
            caption: Some("quarterly report".into()),
        };
        let link = text("link", 500, "quarterly https://example.com/q");
        let poll = text(
            "poll",
            600,
            "quarterly poll",
        );
        let mut poll_msg = poll;
        poll_msg.kind = MessageKind::Poll {
            question: "quarterly poll".into(),
            options: Vec::new(),
            selectable_count: 1,
            is_quiz: false,
            correct_option: None,
            votes: Vec::new(),
        };
        let mut deleted = text("deleted", 700, "quarterly https://example.com/deleted");
        deleted.deleted = true;
        store
            .upsert_chat(&chat("other", 300))
            .unwrap();
        store
            .upsert_messages(&[
                photo, video, gif_msg, audio, doc, link, poll_msg, deleted,
            ])
            .unwrap();

        let ids_of = |hits: Vec<SearchHit>| {
            hits.into_iter()
                .map(|hit| hit.message_id.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", Some(&c()), Some(SearchMediaFilter::Photos), 10)
                    .unwrap()
            ),
            ["photo"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Gifs), 10)
                    .unwrap()
            ),
            ["gif"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Audio), 10)
                    .unwrap()
            ),
            ["audio"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Links), 10)
                    .unwrap()
            ),
            ["link"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Polls), 10)
                    .unwrap()
            ),
            ["poll"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered(
                        "quarterly",
                        None,
                        Some(SearchMediaFilter::Documents),
                        10,
                    )
                    .unwrap()
            ),
            ["doc"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered(
                        "quarterly",
                        None,
                        Some(SearchMediaFilter::Links),
                        10,
                    )
                    .unwrap()
            ),
            ["link"]
        );
        assert!(
            store
                .search_messages_filtered(
                    "quarterly",
                    None,
                    Some(SearchMediaFilter::Photos),
                    10,
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ids_of(store.search_messages_filtered("quarterly", None, None, 10).unwrap()),
            ["poll", "link", "doc"]
        );
        let limited = store
            .search_messages_filtered("", None, Some(SearchMediaFilter::Photos), 0)
            .unwrap();
        assert!(limited.is_empty());
    }

    #[test]
    fn jump_to_date_finds_earliest_after_or_latest_before_and_skips_deleted() {
        let store = store();
        for (id, ts) in [("m1", 100), ("m2", 200), ("m3", 300)] {
            store.upsert_message(&text(id, ts, id)).unwrap();
        }
        let mut deleted = text("deleted", 250, "gone");
        deleted.deleted = true;
        store.upsert_message(&deleted).unwrap();

        assert_eq!(
            store.find_message_on_or_after(&c(), 50).unwrap(),
            Some(m("m1"))
        );
        assert_eq!(
            store.find_message_on_or_after(&c(), 100).unwrap(),
            Some(m("m1"))
        );
        assert_eq!(
            store.find_message_on_or_after(&c(), 150).unwrap(),
            Some(m("m2"))
        );
        assert_eq!(
            store.find_message_on_or_after(&c(), 250).unwrap(),
            Some(m("m3"))
        );
        assert_eq!(
            store.find_message_on_or_after(&c(), 1000).unwrap(),
            Some(m("m3"))
        );
        assert_eq!(
            store
                .find_message_on_or_after(&ChatId::new("missing"), 100)
                .unwrap(),
            None
        );
        let mut only_deleted = text("d2", 400, "gone");
        only_deleted.chat_id = ChatId::new("empty");
        only_deleted.deleted = true;
        store.upsert_message(&only_deleted).unwrap();
        assert_eq!(
            store
                .find_message_on_or_after(&ChatId::new("empty"), 100)
                .unwrap(),
            None
        );
    }

    #[test]
    fn migrate_v14_to_v15_adds_favorites_labels_and_lock() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v15-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("old", 9, "hello")).unwrap();
            store
                .conn()
                .execute_batch(
                    "DROP TABLE chat_labels;
                     DROP TABLE labels;
                     CREATE TABLE chats_v14 (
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
                         archived              INTEGER NOT NULL,
                         last_sender           TEXT,
                         last_media            TEXT,
                         ephemeral_expiration  INTEGER NOT NULL DEFAULT 0,
                         pinned_message_id     TEXT,
                         pinned_until          INTEGER
                     );
                     INSERT INTO chats_v14
                         (id, kind, title, avatar_path, initials, last_message_preview,
                          last_message_ts, last_message_outgoing, last_receipt, unread_count,
                          pinned, muted_until, archived, last_sender, last_media,
                          ephemeral_expiration, pinned_message_id, pinned_until)
                     SELECT id, kind, title, avatar_path, initials, last_message_preview,
                            last_message_ts, last_message_outgoing, last_receipt, unread_count,
                            pinned, muted_until, archived, last_sender, last_media,
                            ephemeral_expiration, pinned_message_id, pinned_until
                     FROM chats;
                     DROP TABLE chats;
                     ALTER TABLE chats_v14 RENAME TO chats;
                     CREATE INDEX chats_order ON chats (archived, pinned DESC, last_message_ts DESC, id);
                     PRAGMA user_version = 14;",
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
            for column in ["is_favorite", "is_locked"] {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
                        [column],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(exists, "{column}");
            }
            for table in ["labels", "chat_labels"] {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master
                         WHERE type = 'table' AND name = ?1)",
                        [table],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(exists, "{table}");
            }
            let index: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'chat_labels_by_label')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(index);
        }
        let saved = reopened.get_chat(&c()).unwrap().unwrap();
        assert!(!saved.favorite);
        assert!(!saved.locked);
        assert!(saved.label_ids.is_empty());
        assert_eq!(
            reopened.get_message(&c(), &m("old")).unwrap().unwrap().kind,
            MessageKind::Text("hello".into())
        );
        assert!(reopened.set_chat_favorite(&c(), true).unwrap());
        assert!(reopened.set_chat_locked(&c(), true).unwrap());
        reopened
            .upsert_label(&ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 3,
                order_index: 1,
            })
            .unwrap();
        reopened.set_chat_label(&c(), "work", true).unwrap();
        let saved = reopened.get_chat(&c()).unwrap().unwrap();
        assert!(saved.favorite && saved.locked);
        assert_eq!(saved.label_ids, vec!["work".to_owned()]);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn favorites_labels_and_locked_chat_filters_and_crud() {
        let store = store();
        let mut summary_a = chat("a", 60);
        summary_a.favorite = true;
        let mut summary_b = chat("b", 50);
        summary_b.locked = true;
        summary_b.favorite = true;
        let mut summary_c = chat("c", 40);
        summary_c.archived = true;
        let mut summary_d = chat("d", 30);
        summary_d.label_ids = vec!["work".into()];
        let mut summary_e = chat("e", 20);
        summary_e.kind = ChatKind::Group;
        let mut summary_f = chat("f", 10);
        summary_f.locked = true;
        summary_f.label_ids = vec!["work".into()];
        let mut summary_g = chat("g", 5);
        summary_g.archived = true;
        summary_g.label_ids = vec!["work".into()];
        for item in [
            &summary_a,
            &summary_b,
            &summary_c,
            &summary_d,
            &summary_e,
            &summary_f,
            &summary_g,
        ] {
            store.upsert_chat(item).unwrap();
        }
        let a = summary_a.id;
        let b = summary_b.id;
        let d = summary_d.id;
        let f = summary_f.id;
        let g = summary_g.id;
        store
            .upsert_label(&ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 2,
                order_index: 1,
            })
            .unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "family".into(),
                name: "Family".into(),
                color: 5,
                order_index: 0,
            })
            .unwrap();
        assert_eq!(
            store
                .list_labels()
                .unwrap()
                .iter()
                .map(|l| l.id.as_str())
                .collect::<Vec<_>>(),
            ["family", "work"]
        );
        store.set_chat_label(&d, "work", true).unwrap();
        store.set_chat_label(&f, "work", true).unwrap();
        store.set_chat_label(&g, "work", true).unwrap();

        let ids_for = |filter: ChatFilter| -> Vec<String> {
            store
                .list_chats(filter)
                .unwrap()
                .into_iter()
                .map(|chat| chat.id.0)
                .collect()
        };
        assert_eq!(
            ids_for(ChatFilter::All),
            ["a".to_owned(), "d".to_owned(), "e".to_owned()]
        );
        assert_eq!(ids_for(ChatFilter::Favorites), ["a".to_owned()]);
        assert_eq!(
            ids_for(ChatFilter::Locked),
            ["b".to_owned(), "f".to_owned()]
        );
        assert_eq!(
            ids_for(ChatFilter::Archived),
            ["c".to_owned(), "g".to_owned()]
        );
        assert_eq!(
            ids_for(ChatFilter::Label("work".into())),
            ["d".to_owned()]
        );
        assert_eq!(ids_for(ChatFilter::Groups), ["e".to_owned()]);
        assert_eq!(ids_for(ChatFilter::Unread), Vec::<String>::new());
        let saved = store.get_chat(&b).unwrap().unwrap();
        assert!(saved.locked && saved.favorite);
        let saved = store.get_chat(&g).unwrap().unwrap();
        assert_eq!(saved.label_ids, vec!["work".to_owned()]);

        store
            .replace_favorite_chats(&[ChatId::new("b"), ChatId::new("d")])
            .unwrap();
        assert!(!store.get_chat(&a).unwrap().unwrap().favorite);
        assert!(store.get_chat(&b).unwrap().unwrap().favorite);
        assert!(store.get_chat(&d).unwrap().unwrap().favorite);
        assert_eq!(ids_for(ChatFilter::Favorites), ["d".to_owned()]);

        store.set_chat_label(&d, "work", false).unwrap();
        assert!(store.get_chat(&d).unwrap().unwrap().label_ids.is_empty());
        store.delete_label("work").unwrap();
        assert!(store.list_labels().unwrap().iter().all(|l| l.id != "work"));
        assert!(store.get_chat(&f).unwrap().unwrap().label_ids.is_empty());
        assert!(store.get_chat(&g).unwrap().unwrap().label_ids.is_empty());

        store.set_chat_label(&d, "family", true).unwrap();
        assert_eq!(
            store.get_chat(&d).unwrap().unwrap().label_ids,
            vec!["family".to_owned()]
        );
        assert!(store.delete_chat(&d).unwrap());
        let left: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'd'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn merge_transfers_favorites_lock_and_labels_and_wipe_clears_labels() {
        let store = store();
        let from = ChatId::new("from");
        let into = ChatId::new("into");
        let mut from_chat = chat("from", 20);
        from_chat.favorite = true;
        from_chat.locked = true;
        from_chat.label_ids = vec!["work".into(), "family".into()];
        let mut into_chat = chat("into", 10);
        into_chat.label_ids = vec!["work".into()];
        store.upsert_chat(&from_chat).unwrap();
        store.upsert_chat(&into_chat).unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 1,
                order_index: 0,
            })
            .unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "family".into(),
                name: "Family".into(),
                color: 2,
                order_index: 1,
            })
            .unwrap();
        store.set_chat_label(&from, "work", true).unwrap();
        store.set_chat_label(&from, "family", true).unwrap();
        store.set_chat_label(&into, "work", true).unwrap();

        let (merged, _) = store.merge_chat_atomic(&from, &into).unwrap().unwrap();
        assert!(merged.favorite && merged.locked);
        assert_eq!(merged.label_ids, vec!["family".to_owned(), "work".to_owned()]);
        assert_eq!(
            store.get_chat(&into).unwrap().unwrap().label_ids,
            vec!["family".to_owned(), "work".to_owned()]
        );
        let moved: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'into'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(moved, 2);
        let leftover: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'from'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftover, 0);
        assert!(!store.list_chats(ChatFilter::All).unwrap().iter().any(|c| c.id == into));
        assert!(store.list_chats(ChatFilter::Locked).unwrap().iter().any(|c| c.id == into));

        store.clear_account_data().unwrap();
        assert!(store.list_labels().unwrap().is_empty());
        assert_eq!(count(&store, "chat_labels"), 0);
        assert_eq!(count(&store, "labels"), 0);
    }

    fn status_item(
        id: &str,
        author: &str,
        timestamp: i64,
        content: StatusContent,
    ) -> StatusItem {
        StatusItem {
            id: MessageId::new(id),
            author: UserId::new(author),
            author_name: "Author".into(),
            wire_author: Some(author.to_owned()),
            outgoing: false,
            timestamp,
            content,
            viewed: false,
            raw_proto: None,
        }
    }

    #[test]
    fn migrate_v16_to_v17_adds_call_logs() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v17-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("old", 9, "hello")).unwrap();
            store
                .conn()
                .execute_batch(
                    "DROP INDEX call_logs_started_at;
                     DROP TABLE call_logs;
                     PRAGMA user_version = 16;",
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
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'table' AND name = 'call_logs')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists);
            let index: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'call_logs_started_at')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(index);
        }
        assert!(reopened.get_chat(&ChatId::new("c")).unwrap().is_some());
        assert_eq!(
            reopened
                .get_message(&ChatId::new("c"), &MessageId::new("old"))
                .unwrap()
                .unwrap()
                .kind,
            MessageKind::Text("hello".into())
        );
        let record = call_record("call-1", "ana@s.whatsapp.net", 1_700_000_000);
        reopened.upsert_call_log(&record).unwrap();
        assert_eq!(reopened.list_call_logs(10).unwrap(), vec![record]);
        reopened.clear_account_data().unwrap();
        assert_eq!(count(&reopened, "call_logs"), 0);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn call_logs_upsert_list_delete_clear_and_wipe() {
        let store = store();
        let mut newest = call_record("newest", "ana@s.whatsapp.net", 300);
        newest.outcome = CallOutcome::Missed;
        newest.is_video = false;
        newest.participants = vec![UserId::new("ana@s.whatsapp.net"), UserId::new("bob@s.whatsapp.net")];
        let middle = CallRecord {
            call_id: "middle".into(),
            peer_id: UserId::new("bob@s.whatsapp.net"),
            peer_name: "Bob".into(),
            chat_id: Some(ChatId::new("group@g.us")),
            direction: CallDirection::Outgoing,
            is_video: true,
            is_group: true,
            outcome: CallOutcome::Connected,
            started_at: 200,
            duration_secs: Some(125),
            participants: vec![UserId::new("bob@s.whatsapp.net")],
        };
        let oldest = call_record("oldest", "mia@s.whatsapp.net", 100);
        for record in [&oldest, &middle, &newest] {
            store.upsert_call_log(record).unwrap();
        }
        let listed = store.list_call_logs(10).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "middle", "oldest"]
        );
        assert_eq!(listed[0], newest);
        assert_eq!(listed[1], middle);
        assert_eq!(
            store
                .list_call_logs(2)
                .unwrap()
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "middle"]
        );
        assert!(store.list_call_logs(0).unwrap().is_empty());

        newest.peer_name = "Ana Updated".into();
        newest.outcome = CallOutcome::Connected;
        newest.duration_secs = Some(42);
        store.upsert_call_log(&newest).unwrap();
        let updated = store.list_call_logs(1).unwrap();
        assert_eq!(updated[0].peer_name, "Ana Updated");
        assert_eq!(updated[0].outcome, CallOutcome::Connected);
        assert_eq!(updated[0].duration_secs, Some(42));
        assert_eq!(updated[0].participants, newest.participants);

        assert!(store.delete_call_log("middle").unwrap());
        assert!(!store.delete_call_log("middle").unwrap());
        assert_eq!(
            store
                .list_call_logs(10)
                .unwrap()
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "oldest"]
        );
        store.clear_call_logs().unwrap();
        assert!(store.list_call_logs(10).unwrap().is_empty());

        store.upsert_call_log(&newest).unwrap();
        store.clear_account_data().unwrap();
        assert!(store.list_call_logs(10).unwrap().is_empty());
    }

    fn call_record(call_id: &str, peer: &str, started_at: i64) -> CallRecord {
        CallRecord {
            call_id: call_id.into(),
            peer_id: UserId::new(peer),
            peer_name: "Ana".into(),
            chat_id: Some(ChatId::new(peer)),
            direction: CallDirection::Incoming,
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Connected,
            started_at,
            duration_secs: Some(60),
            participants: vec![UserId::new(peer)],
        }
    }

    #[test]
    fn migrate_v15_to_v16_adds_status_tables() {
        let dir = std::env::temp_dir().join(format!("wr-mig-v16-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_chat(&chat("c", 9)).unwrap();
            store.upsert_message(&text("old", 9, "hello")).unwrap();
            store
                .conn()
                .execute_batch(
                    "DROP TABLE status_items;
                     DROP TABLE status_mutes;
                     PRAGMA user_version = 15;",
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
            for table in ["status_items", "status_mutes"] {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master
                         WHERE type = 'table' AND name = ?1)",
                        [table],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert!(exists, "{table}");
            }
            let index: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = 'status_items_author_ts')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(index);
        }
        assert!(reopened.get_chat(&ChatId::new("c")).unwrap().is_some());
        assert_eq!(
            reopened
                .get_message(&ChatId::new("c"), &MessageId::new("old"))
                .unwrap()
                .unwrap()
                .kind,
            MessageKind::Text("hello".into())
        );
        let item = status_item(
            "s1",
            "15550001111@s.whatsapp.net",
            1_700_000_000,
            StatusContent::Text {
                text: "hello".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
        );
        reopened.upsert_status(&item, Some(&[1, 2, 3])).unwrap();
        assert_eq!(reopened.list_active_statuses(0).unwrap().len(), 1);
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn status_items_prune_ttl_and_persist_views_mutes_and_media() {
        let dir = std::env::temp_dir().join(format!("wr-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        let now = 1_700_000_000i64;
        let author_a = "15550001111@s.whatsapp.net";
        let author_b = "15550002222@s.whatsapp.net";
        let old = status_item(
            "old",
            author_a,
            now - STATUS_TTL_SECS - 1,
            StatusContent::Text {
                text: "expired".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
        );
        let recent = status_item(
            "recent",
            author_a,
            now - 1_000,
            StatusContent::Image {
                media: MediaMeta {
                    mime_type: "image/jpeg".into(),
                    ..MediaMeta::default()
                },
                caption: Some("photo".into()),
            },
        );
        let other = status_item(
            "other",
            author_b,
            now - 200,
            StatusContent::Text {
                text: "hi".into(),
                background_argb: 0xFF1E6E4F,
                font: 2,
            },
        );
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_status(&old, Some(&[9])).unwrap();
            store.upsert_status(&recent, Some(&[7, 8])).unwrap();
            store.upsert_status(&other, None).unwrap();
            let active = store
                .list_active_statuses(now - STATUS_TTL_SECS)
                .unwrap();
            assert_eq!(
                active
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                ["recent".to_owned(), "other".to_owned()]
            );
            assert!(store.get_status_raw_proto(&old.id).unwrap().is_none());
            assert_eq!(
                store.get_status_raw_proto(&recent.id).unwrap(),
                Some(vec![7, 8])
            );
            assert!(store.mark_status_viewed(&recent.id).unwrap());
            assert!(!store.mark_status_viewed(&recent.id).unwrap());
            store.set_status_muted(&other.author, true).unwrap();
            assert_eq!(
                store.list_muted_status_users().unwrap(),
                vec![other.author.clone()]
            );
            assert!(
                store
                    .update_status_media(&recent.id, MediaStatus::Downloading(0.0), None)
                    .unwrap()
            );
            assert!(
                store
                    .update_status_media(
                        &recent.id,
                        MediaStatus::Ready,
                        Some(Path::new("/tmp/status.jpg"))
                    )
                    .unwrap()
            );
        }
        let reopened = SqliteChatStore::open(&path).unwrap();
        let active = reopened.list_active_statuses(0).unwrap();
        assert_eq!(active.len(), 2);
        let recent = active
            .iter()
            .find(|item| item.id.as_str() == "recent")
            .unwrap();
        assert!(recent.viewed);
        let media = recent.content.media().unwrap();
        assert_eq!(media.status, MediaStatus::Ready);
        assert_eq!(media.local_path.as_deref(), Some(Path::new("/tmp/status.jpg")));
        assert_eq!(
            reopened.get_status_raw_proto(&recent.id).unwrap(),
            Some(vec![7, 8])
        );
        assert_eq!(
            reopened.list_muted_status_users().unwrap(),
            vec![UserId::new(author_b)]
        );
        reopened
            .set_status_muted(&UserId::new(author_b), false)
            .unwrap();
        assert!(reopened.list_muted_status_users().unwrap().is_empty());
        reopened.clear_account_data().unwrap();
        assert!(reopened.list_active_statuses(0).unwrap().is_empty());
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
