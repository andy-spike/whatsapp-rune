use rusqlite::Transaction;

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

pub(in crate::storage::sqlite) fn migrate_v50_to_v51(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS expired_message_tombstones (
             chat_id    TEXT NOT NULL,
             message_id TEXT NOT NULL,
             expired_at INTEGER NOT NULL,
             PRIMARY KEY (chat_id, message_id)
         );
         CREATE INDEX IF NOT EXISTS expired_message_tombstones_at
             ON expired_message_tombstones (expired_at);",
    )?;
    if table_exists(tx, "community_comments")? {
        if !has_column(tx, "community_comments", "ephemeral_expiration")? {
            tx.execute(
                "ALTER TABLE community_comments ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !has_column(tx, "community_comments", "ephemeral_start")? {
            tx.execute(
                "ALTER TABLE community_comments ADD COLUMN ephemeral_start INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS community_comments_expiry
                 ON community_comments (ephemeral_expiration, ephemeral_start, timestamp)
                 WHERE ephemeral_expiration > 0;",
        )?;
    }
    Ok(())
}
