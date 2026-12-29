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

fn add_column_if_missing(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<()> {
    if table_exists(tx, table)? && !has_column(tx, table, column)? {
        tx.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition};"
        ))?;
    }
    Ok(())
}

pub(super) fn migrate_v42_to_v43(tx: &Transaction<'_>) -> Result<()> {
    if table_exists(tx, "message_receipts")? {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS message_receipts_user ON message_receipts (user_id);",
        )?;
    }
    if table_exists(tx, "message_reactions")? {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS message_reactions_sender ON message_reactions (sender_id);",
        )?;
    }
    if table_exists(tx, "messages")? {
        tx.execute_batch("CREATE INDEX IF NOT EXISTS messages_sender ON messages (sender_id);")?;
    }
    add_column_if_missing(tx, "offline_queue", "message_range_json", "TEXT")?;
    add_column_if_missing(tx, "pending_read_receipts", "message_range_json", "TEXT")?;
    if table_exists(tx, "messages_fts")? {
        tx.execute_batch(
            "INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 1);
             INSERT INTO messages_fts(messages_fts) VALUES('rebuild');",
        )?;
    }
    Ok(())
}
