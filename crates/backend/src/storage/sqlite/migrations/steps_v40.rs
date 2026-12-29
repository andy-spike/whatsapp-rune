use rusqlite::Transaction;

use crate::storage::Result;

pub(super) fn migrate_v39_to_v40_durable_app_state(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorite_chats (
             chat_id TEXT PRIMARY KEY NOT NULL
         );
         CREATE TABLE IF NOT EXISTS deferred_chat_flags (
             chat_id    TEXT PRIMARY KEY NOT NULL,
             flags_json TEXT NOT NULL
         );
         INSERT OR IGNORE INTO favorite_chats (chat_id)
         SELECT id FROM chats WHERE is_favorite = 1;",
    )?;
    Ok(())
}
