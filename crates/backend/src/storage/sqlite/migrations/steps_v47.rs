use rusqlite::Transaction;

use crate::storage::Result;

pub(super) fn migrate_v46_to_v47(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS deleted_message_tombstones (
             chat_id    TEXT NOT NULL,
             message_id TEXT NOT NULL,
             deleted_at INTEGER NOT NULL,
             PRIMARY KEY (chat_id, message_id)
         );",
    )?;
    Ok(())
}
