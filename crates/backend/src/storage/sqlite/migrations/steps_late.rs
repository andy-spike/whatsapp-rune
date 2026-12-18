use rusqlite::Transaction;

use crate::storage::Result;

pub(super) fn migrate_v10_to_v11(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_starred
             ON messages (starred, timestamp DESC)
             WHERE starred = 1;",
    )?;
    Ok(())
}

pub(super) fn migrate_v11_to_v12(tx: &Transaction<'_>) -> Result<()> {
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

pub(super) fn migrate_v11_to_v12_chat_and_message_meta(tx: &Transaction<'_>) -> Result<()> {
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
        tx.execute_batch("ALTER TABLE messages ADD COLUMN view_once INTEGER NOT NULL DEFAULT 0;")?;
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

pub(super) fn migrate_v13_to_v14_message_receipts(tx: &Transaction<'_>) -> Result<()> {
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

pub(super) fn migrate_v14_to_v15_favorites_labels_lock(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_chat_column("is_favorite")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0;")?;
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

pub(super) fn migrate_v15_to_v16_status_tables(tx: &Transaction<'_>) -> Result<()> {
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

pub(super) fn migrate_v16_to_v17_call_logs(tx: &Transaction<'_>) -> Result<()> {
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

pub(super) fn migrate_v18_to_v19_media_sha256_index(tx: &Transaction<'_>) -> Result<()> {
    let has_message_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_message_column("media_sha256")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN media_sha256 BLOB;")?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_media_sha256
             ON messages (media_sha256, timestamp DESC)
             WHERE media_sha256 IS NOT NULL;
         UPDATE messages SET media_status_json = '\"NotDownloaded\"'
             WHERE media_local_path IS NULL
               AND media_status_json LIKE '{\"Failed\":%';",
    )?;
    Ok(())
}

pub(super) fn migrate_v19_to_v20(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_mentions_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_chat_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_mentions_json TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_mentions_json = (
             SELECT CASE WHEN m.deleted THEN NULL ELSE m.mentions_json END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v20_to_v21(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_downloading
             ON messages (chat_id, id)
             WHERE media_status_json LIKE '{\"Downloading\":%';
         CREATE INDEX IF NOT EXISTS messages_pending_outgoing
             ON messages (chat_id, id)
             WHERE outgoing = 1 AND receipt = '\"Pending\"';
         CREATE INDEX IF NOT EXISTS messages_unindexed_media_raw
             ON messages (row_id)
             WHERE raw_proto IS NOT NULL
               AND media_status_json IS NOT NULL
               AND media_sha256 IS NULL;",
    )?;
    Ok(())
}

pub(super) fn migrate_v21_to_v22(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_active_ts
             ON messages (timestamp DESC, id DESC)
             WHERE deleted = 0;",
    )?;
    Ok(())
}

pub(super) fn repair_stale_unread_after_outgoing(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "UPDATE messages SET receipt = '\"Read\"'
         WHERE outgoing = 0
           AND receipt != '\"Read\"'
           AND EXISTS (
               SELECT 1 FROM chats c
               WHERE c.id = messages.chat_id
                 AND c.unread_count > 0
                 AND c.last_message_outgoing = 1
                 AND messages.timestamp <= c.last_message_ts
                 AND NOT EXISTS (
                     SELECT 1 FROM messages m
                     WHERE m.chat_id = c.id
                       AND m.outgoing = 0
                       AND m.deleted = 0
                       AND m.timestamp > c.last_message_ts
                 )
           );
         UPDATE chats SET unread_count = 0
         WHERE unread_count > 0
           AND last_message_outgoing = 1
           AND NOT EXISTS (
               SELECT 1 FROM messages m
               WHERE m.chat_id = chats.id
                 AND m.outgoing = 0
                 AND m.deleted = 0
                 AND m.timestamp > chats.last_message_ts
           );",
    )?;
    Ok(())
}
