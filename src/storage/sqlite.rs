//! [`ChatStore`] backed by a single SQLite database file.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{ChatStore, Result, StorageError, fts5_query};
use crate::domain::{
    AppSettings, ChatFilter, ChatId, ChatSummary, ContactInfo, GroupInfo, MediaStatus,
    MessageCursor, MessageId, MessageItem, MessageKind, Reaction, ReceiptState, SearchHit, UserId,
};

const SCHEMA_VERSION: u32 = 1;

// `messages.row_id` is an explicit rowid so it survives VACUUM: it is also the FTS rowid, which
// makes index maintenance a key lookup instead of a scan over the UNINDEXED columns.
// Messages have no foreign key to chats: they may be stored before their chat row.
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
    archived              INTEGER NOT NULL
);
CREATE INDEX chats_order ON chats (archived, pinned DESC, last_message_ts DESC, id);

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
    media_local_path     TEXT,
    media_thumbnail_path TEXT,
    media_status_json    TEXT,
    raw_proto            BLOB,
    UNIQUE (chat_id, id)
);
CREATE INDEX messages_page ON messages (chat_id, timestamp, id);

CREATE TABLE message_reactions (
    chat_id     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    sender_id   TEXT NOT NULL,
    emoji       TEXT NOT NULL,
    sender_name TEXT,
    PRIMARY KEY (chat_id, message_id, sender_id),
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
";

const CHAT_COLUMNS: &str = "id, kind, title, avatar_path, initials, last_message_preview, \
     last_message_ts, last_message_outgoing, last_receipt, unread_count, pinned, muted_until, \
     archived";

const MESSAGE_COLUMNS: &str = "chat_id, id, timestamp, sender_id, sender_name, outgoing, \
     kind_json, reply_json, receipt, edited, deleted, starred, media_local_path, \
     media_thumbnail_path, media_status_json";

// Control characters `snippet()` wraps matches in; they are stripped from indexed text.
const MARK_START: char = '\u{1}';
const MARK_END: char = '\u{2}';

/// The app database. Share it behind an `Arc`; calls serialize on one connection.
pub struct SqliteChatStore {
    conn: Mutex<Connection>,
}

impl SqliteChatStore {
    /// Opens or creates the database at `path`, creating parent directories.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// A private database that vanishes on drop.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(5000))?;
        // Checked before anything that writes, so a newer database is left untouched.
        check_version(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if check_version(&tx)? == 0 {
            tx.execute_batch(SCHEMA_V1)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        tx.commit()?;
        conn.set_prepared_statement_cache_capacity(32);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while locked rolls its transaction back on unwind, so the data stays sound.
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Up to `limit` messages centred on `id` (included), oldest first. Near either end of the
    /// chat the page is filled from the other side. Empty when the message does not exist.
    pub fn list_messages_around(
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
        let sql = format!(
            "INSERT OR REPLACE INTO chats ({CHAT_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        );
        self.conn().prepare_cached(&sql)?.execute(params![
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
        ])?;
        Ok(())
    }

    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
        // Mirrors `ChatFilter::matches`.
        let condition = match filter {
            ChatFilter::All => "archived = 0",
            ChatFilter::Unread => "archived = 0 AND unread_count > 0",
            ChatFilter::Groups => "archived = 0 AND kind = '\"Group\"'",
            ChatFilter::Archived => "archived = 1",
        };
        let sql = format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE {condition}
             ORDER BY pinned DESC, last_message_ts DESC, id"
        );
        query_rows(&self.conn(), &sql, [], chat_from_row)
    }

    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>> {
        let sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1");
        Ok(query_rows(&self.conn(), &sql, [&chat.0], chat_from_row)?.pop())
    }

    fn delete_chat(&self, chat: &ChatId) -> Result<bool> {
        self.with_tx(|tx| {
            // Reactions cascade and the trigger drops the index entries.
            tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&chat.0])?;
            Ok(tx.execute("DELETE FROM chats WHERE id = ?1", [&chat.0])? > 0)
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

    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        self.update_chat_column("unread_count", chat, count)
    }

    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        self.upsert_messages(std::slice::from_ref(message))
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

    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        read_message(&self.conn(), chat, id)
    }

    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let changed = self.conn().execute(
            "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2",
            [&chat.0, &id.0],
        )?;
        Ok(changed > 0)
    }

    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.with_tx(|tx| {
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
        })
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

    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool> {
        self.with_tx(|tx| {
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
        })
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

    fn search_messages(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        // FTS5 treats NUL as the end of the expression, leaving a quote unterminated.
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

    fn clear_account_data(&self) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute_batch(
                "DELETE FROM message_reactions;
                 DELETE FROM messages;
                 DELETE FROM messages_fts;
                 DELETE FROM chats;
                 DELETE FROM contacts;
                 DELETE FROM groups;",
            )?;
            Ok(())
        })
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
        MessageKind::Audio { .. } | MessageKind::Sticker { .. } | MessageKind::System(_) => false,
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

fn chat_from_row(row: &Row<'_>) -> Result<ChatSummary> {
    Ok(ChatSummary {
        id: ChatId(row.get(0)?),
        kind: serde_json::from_str(&row.get::<_, String>(1)?)?,
        title: row.get(2)?,
        avatar_path: row.get::<_, Option<String>>(3)?.map(Into::into),
        initials: row.get(4)?,
        last_message_preview: row.get(5)?,
        last_message_ts: row.get(6)?,
        last_message_outgoing: row.get(7)?,
        last_receipt: from_json_opt(row.get(8)?)?,
        unread_count: row.get(9)?,
        pinned: row.get(10)?,
        muted_until: row.get(11)?,
        archived: row.get(12)?,
        typing_users: Vec::new(),
    })
}

/// A message row without its reactions.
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
    })
}

fn query_messages(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<MessageItem>> {
    let mut messages = query_rows(conn, sql, params, message_from_row)?;
    let mut reactions = conn.prepare_cached(
        "SELECT emoji, sender_id, sender_name FROM message_reactions
         WHERE chat_id = ?1 AND message_id = ?2 ORDER BY rowid",
    )?;
    for message in &mut messages {
        message.reactions = reactions
            .query_map([&message.chat_id.0, &message.id.0], |row| {
                Ok(Reaction {
                    emoji: row.get(0)?,
                    sender_id: UserId(row.get(1)?),
                    sender_name: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(messages)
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
    // Two statements so that each one can seek in the `(chat_id, timestamp, id)` index.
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

/// Media paths and status are persisted in dedicated columns rather than `kind_json`.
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

/// Preserves monotonic receipts and already-downloaded media status when replaying a message.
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
        // A replay that knows nothing of the download must not undo it.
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

/// Upserts one message inside the caller's transaction. `raw_proto` is never touched.
fn write_message(conn: &Connection, message: &MessageItem) -> Result<()> {
    let mut kind = message.kind.clone();
    let media = take_media_columns(&mut kind);
    let (receipt, status_json) = merge_with_existing(conn, message, &media)?;

    let row_id: i64 = conn
        .prepare_cached(
            "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name, outgoing,
                 kind_json, reply_json, receipt, edited, deleted, starred, media_local_path,
                 media_thumbnail_path, media_status_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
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
                 media_thumbnail_path =
                     COALESCE(excluded.media_thumbnail_path, media_thumbnail_path),
                 media_status_json = excluded.media_status_json
             RETURNING row_id",
        )?
        .query_row(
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
            ],
            |row| row.get(0),
        )?;

    conn.prepare_cached("DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2")?
        .execute([&message.chat_id.0, &message.id.0])?;
    for reaction in message.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        write_reaction(conn, &message.chat_id, &message.id, reaction)?;
    }

    reindex(
        conn,
        row_id,
        &message.chat_id,
        &message.id,
        &message.kind,
        message.deleted,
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

/// Removes the match markers, returning the plain one-line snippet and the matched byte ranges.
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
        ChatKind, GroupParticipant, MUTED_FOREVER, MediaMeta, QuotedMessage, ThemePreference,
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
            last_message_ts: ts,
            last_message_outgoing: true,
            last_receipt: Some(ReceiptState::Delivered),
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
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
                found: 2,
                supported: 1
            })
        ));
        std::fs::remove_dir_all(&dir).unwrap();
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
            assert_eq!(store.list_chats(filter).unwrap(), expected, "{filter:?}");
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

        // An upsert replaces reactions and never stores empty ones.
        let mut replaced = item;
        replaced.reactions = vec![reaction("z", "🔥"), reaction("y", "")];
        store.upsert_message(&replaced).unwrap();
        assert_eq!(current(), [reaction("z", "🔥")]);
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
            }],
            admins_only: true,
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
        store.clear_account_data().unwrap();

        for table in [
            "chats",
            "messages",
            "message_reactions",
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
}
