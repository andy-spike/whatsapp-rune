use rusqlite::Transaction;

use crate::storage::Result;

pub(super) fn migrate_v41_to_v42(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS offline_queue (
             id         INTEGER PRIMARY KEY AUTOINCREMENT,
             chat_id    TEXT NOT NULL,
             kind_json  TEXT NOT NULL,
             attempts   INTEGER NOT NULL DEFAULT 0,
             created_at INTEGER NOT NULL,
             last_error TEXT
         );
         CREATE INDEX IF NOT EXISTS offline_queue_chat ON offline_queue (chat_id, id);",
    )?;
    Ok(())
}
