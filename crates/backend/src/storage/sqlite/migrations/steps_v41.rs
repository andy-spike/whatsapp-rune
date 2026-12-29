use rusqlite::Transaction;

use crate::storage::Result;

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(tx.query_row(&sql, [column], |row| row.get(0))?)
}

fn add_column_if_missing(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<()> {
    if !has_column(tx, table, column)? {
        tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition};"))?;
    }
    Ok(())
}

pub(super) fn migrate_v40_to_v41(tx: &Transaction<'_>) -> Result<()> {
    add_column_if_missing(
        tx,
        "account_meta",
        "app_state_needs_resync",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(tx, "messages", "edited_at", "INTEGER NOT NULL DEFAULT 0")?;
    add_column_if_missing(
        tx,
        "message_reactions",
        "timestamp",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(
        tx,
        "pending_mutations",
        "created_at",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(tx, "chats", "marked_unread", "INTEGER NOT NULL DEFAULT 0")?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS contact_disappearing_defaults (
             user_id           TEXT PRIMARY KEY NOT NULL,
             duration          INTEGER NOT NULL DEFAULT 0,
             setting_timestamp INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS incoming_scheduled_envelopes (
             reveal_key_id TEXT PRIMARY KEY NOT NULL,
             chat_id       TEXT NOT NULL,
             message_id    TEXT NOT NULL,
             sender_id     TEXT NOT NULL,
             sender_name   TEXT NOT NULL,
             wire_sender   TEXT,
             outgoing      INTEGER NOT NULL DEFAULT 0,
             timestamp     INTEGER NOT NULL,
             scheduled_at  INTEGER NOT NULL DEFAULT 0,
             raw_proto     BLOB NOT NULL,
             created_at    INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS incoming_scheduled_envelopes_chat
             ON incoming_scheduled_envelopes (chat_id);
         CREATE TABLE IF NOT EXISTS pending_scheduled_reveals (
             reveal_key_id TEXT PRIMARY KEY NOT NULL,
             chat_id       TEXT,
             reveal_key    BLOB NOT NULL,
             scheduled_at  INTEGER,
             created_at    INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS pending_read_receipts (
             id          INTEGER PRIMARY KEY AUTOINCREMENT,
             chat_id     TEXT NOT NULL,
             sender_jid  TEXT,
             message_ids TEXT NOT NULL,
             created_at  INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS pending_read_receipts_chat
             ON pending_read_receipts (chat_id);
         CREATE TABLE IF NOT EXISTS pending_unread_marks (
             chat_id    TEXT PRIMARY KEY NOT NULL,
             created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS community_comments (
             chat_id           TEXT NOT NULL,
             parent_message_id TEXT NOT NULL,
             id                TEXT NOT NULL,
             sender_id         TEXT NOT NULL,
             sender_name       TEXT NOT NULL,
             outgoing          INTEGER NOT NULL DEFAULT 0,
             timestamp         INTEGER NOT NULL,
             text              TEXT NOT NULL,
             PRIMARY KEY (chat_id, parent_message_id, id)
         );
         CREATE INDEX IF NOT EXISTS community_comments_thread
             ON community_comments (chat_id, parent_message_id, timestamp, id);",
    )?;
    Ok(())
}
