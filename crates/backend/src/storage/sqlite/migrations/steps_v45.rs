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

pub(super) fn migrate_v44_to_v45(tx: &Transaction<'_>) -> Result<()> {
    if table_exists(tx, "account_meta")? && !has_column(tx, "account_meta", "wipe_session")? {
        tx.execute_batch(
            "ALTER TABLE account_meta ADD COLUMN wipe_session INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_history_cutoffs (
             chat_id        TEXT PRIMARY KEY NOT NULL,
             cleared_before INTEGER NOT NULL DEFAULT 0,
             deleted_at     INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    Ok(())
}
