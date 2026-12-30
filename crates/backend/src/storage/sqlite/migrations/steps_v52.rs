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

pub(in crate::storage::sqlite) fn migrate_v51_to_v52(tx: &Transaction<'_>) -> Result<()> {
    for table in ["scheduled_messages", "incoming_scheduled_envelopes"] {
        if table_exists(tx, table)? && !has_column(tx, table, "ephemeral_expiration")? {
            tx.execute(
                &format!(
                    "ALTER TABLE {table} ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0"
                ),
                [],
            )?;
        }
    }
    Ok(())
}
