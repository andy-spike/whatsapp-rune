use rusqlite::Transaction;

use super::super::messages::wipe_cutoffs::{
    redact_replies_to_view_once_in_tx, view_once_stub_preview,
};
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

pub(super) fn migrate_v45_to_v46(tx: &Transaction<'_>) -> Result<()> {
    if table_exists(tx, "account_meta")? && !has_column(tx, "account_meta", "wipe_db")? {
        tx.execute_batch(
            "ALTER TABLE account_meta ADD COLUMN wipe_db INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !table_exists(tx, "messages")? {
        return Ok(());
    }
    let has_view_once = has_column(tx, "messages", "view_once")?;
    if !has_view_once {
        return Ok(());
    }
    if has_column(tx, "messages", "media_sha256")? {
        tx.execute_batch("UPDATE messages SET media_sha256 = NULL WHERE view_once = 1;")?;
    }
    if has_column(tx, "messages", "reply_json")? && has_column(tx, "messages", "kind_json")? {
        let targets: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT m.chat_id, m.id, m.kind_json
                 FROM messages m
                 WHERE m.view_once = 1
                   AND EXISTS (
                       SELECT 1 FROM messages r
                       WHERE r.chat_id = m.chat_id
                         AND r.reply_json IS NOT NULL
                         AND json_extract(r.reply_json, '$.message_id') = m.id
                   )",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        for (chat_id, msg_id, kind_json) in targets {
            let stub = view_once_stub_preview(&kind_json);
            redact_replies_to_view_once_in_tx(tx, &chat_id, &msg_id, stub)?;
        }
    }
    Ok(())
}
