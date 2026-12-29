use rusqlite::{Transaction, params};

use super::super::message_state::strip_view_once_caption;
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

pub(super) fn migrate_v43_to_v44(tx: &Transaction<'_>) -> Result<()> {
    if table_exists(tx, "account_meta")? && !has_column(tx, "account_meta", "wipe_pending")? {
        tx.execute_batch(
            "ALTER TABLE account_meta ADD COLUMN wipe_pending INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    let has_messages = table_exists(tx, "messages")?;
    let has_view_once = has_messages && has_column(tx, "messages", "view_once")?;
    if has_view_once && table_exists(tx, "messages_fts")? {
        tx.execute_batch(
            "DELETE FROM messages_fts WHERE rowid IN (SELECT row_id FROM messages WHERE view_once = 1);",
        )?;
    }
    if has_view_once && has_column(tx, "messages", "view_once_opened")? {
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT row_id, kind_json FROM messages WHERE view_once = 1 AND view_once_opened = 1",
            )?;
            let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        let mut update = tx.prepare("UPDATE messages SET kind_json = ?2 WHERE row_id = ?1")?;
        for (row_id, kind_json) in rows {
            if let Some(stripped) = strip_view_once_caption(&kind_json) {
                update.execute(params![row_id, stripped])?;
            }
        }
    }
    Ok(())
}
