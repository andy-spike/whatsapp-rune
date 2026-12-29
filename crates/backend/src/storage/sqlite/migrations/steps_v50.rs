use rusqlite::{OptionalExtension, Transaction};

use super::super::messages::wipe_cutoffs::scrub_all_raw_proto_quotes_in_tx;
use crate::storage::Result;

fn table_exists(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(tx.query_row(&sql, [column], |row| row.get(0))?)
}

fn column_pk_pos(tx: &Transaction<'_>, table: &str, column: &str) -> Result<i64> {
    let sql = format!("SELECT pk FROM pragma_table_info('{table}') WHERE name = ?1");
    Ok(tx
        .query_row(&sql, [column], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

fn rebuild_incoming_scheduled_envelopes(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "incoming_scheduled_envelopes")?
        || !has_column(tx, "incoming_scheduled_envelopes", "chat_id")?
        || !has_column(tx, "incoming_scheduled_envelopes", "reveal_key_id")?
    {
        return Ok(());
    }
    if column_pk_pos(tx, "incoming_scheduled_envelopes", "chat_id")? == 0 {
        tx.execute_batch(
            "DROP TABLE IF EXISTS incoming_scheduled_envelopes_v50;
             CREATE TABLE incoming_scheduled_envelopes_v50 (
                 reveal_key_id TEXT NOT NULL,
                 chat_id       TEXT NOT NULL,
                 message_id    TEXT NOT NULL,
                 sender_id     TEXT NOT NULL,
                 sender_name   TEXT NOT NULL,
                 wire_sender   TEXT,
                 outgoing      INTEGER NOT NULL DEFAULT 0,
                 timestamp     INTEGER NOT NULL,
                 scheduled_at  INTEGER NOT NULL DEFAULT 0,
                 raw_proto     BLOB NOT NULL,
                 created_at    INTEGER NOT NULL,
                 PRIMARY KEY (chat_id, reveal_key_id)
             );
             INSERT INTO incoming_scheduled_envelopes_v50 (
                 reveal_key_id, chat_id, message_id, sender_id, sender_name,
                 wire_sender, outgoing, timestamp, scheduled_at, raw_proto, created_at
             )
             SELECT reveal_key_id, chat_id, message_id, sender_id, sender_name,
                    wire_sender, outgoing, timestamp, scheduled_at, raw_proto, created_at
             FROM incoming_scheduled_envelopes;
             DROP TABLE incoming_scheduled_envelopes;
             ALTER TABLE incoming_scheduled_envelopes_v50 RENAME TO incoming_scheduled_envelopes;",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS incoming_scheduled_envelopes_chat
             ON incoming_scheduled_envelopes (chat_id);
         CREATE INDEX IF NOT EXISTS incoming_scheduled_envelopes_reveal
             ON incoming_scheduled_envelopes (reveal_key_id);",
    )?;
    Ok(())
}

fn rebuild_pending_scheduled_reveals(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "pending_scheduled_reveals")?
        || !has_column(tx, "pending_scheduled_reveals", "chat_id")?
        || !has_column(tx, "pending_scheduled_reveals", "reveal_key_id")?
    {
        return Ok(());
    }
    if column_pk_pos(tx, "pending_scheduled_reveals", "chat_id")? == 0 {
        tx.execute_batch(
            "DROP TABLE IF EXISTS pending_scheduled_reveals_v50;
             CREATE TABLE pending_scheduled_reveals_v50 (
                 reveal_key_id TEXT NOT NULL,
                 chat_id       TEXT NOT NULL DEFAULT '',
                 reveal_key    BLOB NOT NULL,
                 scheduled_at  INTEGER,
                 created_at    INTEGER NOT NULL,
                 PRIMARY KEY (chat_id, reveal_key_id)
             );
             INSERT INTO pending_scheduled_reveals_v50 (
                 reveal_key_id, chat_id, reveal_key, scheduled_at, created_at
             )
             SELECT reveal_key_id, COALESCE(chat_id, ''), reveal_key, scheduled_at, created_at
             FROM pending_scheduled_reveals;
             DROP TABLE pending_scheduled_reveals;
             ALTER TABLE pending_scheduled_reveals_v50 RENAME TO pending_scheduled_reveals;",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS pending_scheduled_reveals_reveal
             ON pending_scheduled_reveals (reveal_key_id);",
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn migrate_v49_to_v50(tx: &Transaction<'_>) -> Result<()> {
    rebuild_incoming_scheduled_envelopes(tx)?;
    rebuild_pending_scheduled_reveals(tx)?;
    let _ = scrub_all_raw_proto_quotes_in_tx(tx, true)?;
    Ok(())
}
