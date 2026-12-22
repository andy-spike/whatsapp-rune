use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::SqliteChatStore;
use super::expiry::{expiry_deadline_sql, expiry_start_sql, path_referenced};
use crate::domain::{ChatId, MessageId};
use crate::storage::{PendingDeleteFile, PendingFileDelete, Result};

pub(super) fn delete_expired_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    files: &[PendingDeleteFile],
    now: i64,
) -> Result<bool> {
    let start = expiry_start_sql("");
    let deadline = expiry_deadline_sql("");
    let system = "{\"System\"%";
    let call = "{\"Call\"%";
    let delete_sql = format!(
        "DELETE FROM messages
         WHERE chat_id = ?1 AND id = ?2 AND ephemeral_expiration > 0 AND kept = 0
           AND {start} > 0 AND {deadline} <= ?3
           AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}'
         RETURNING row_id"
    );
    store.with_tx(|tx| {
        let row_id: Option<i64> = tx
            .prepare_cached(&delete_sql)?
            .query_row(params![chat.0, id.0, now], |row| row.get(0))
            .optional()?;
        let Some(row_id) = row_id else {
            return Ok(false);
        };
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
        tx.execute(
            "DELETE FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_receipts WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_labels WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        for file in files {
            if path_referenced(tx, &file.path, None)? {
                continue;
            }
            if let Some(owner) = &file.owner
                && path_referenced(tx, owner, None)?
            {
                continue;
            }
            let Some(text) = file.path.to_str() else {
                continue;
            };
            tx.execute(
                "INSERT INTO pending_file_deletes (path, queued_at) VALUES (?1, ?2)
                 ON CONFLICT(path) DO NOTHING",
                params![text, now],
            )?;
        }
        Ok(true)
    })
}

pub(super) fn pending_file_deletes(store: &SqliteChatStore) -> Result<Vec<PendingFileDelete>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT path, queued_at FROM pending_file_deletes ORDER BY queued_at, path",
    )?;
    let rows = stmt.query_map([], |row| {
        let path: String = row.get(0)?;
        Ok(PendingFileDelete {
            path: PathBuf::from(path),
            queued_at: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn remove_pending_file_delete(store: &SqliteChatStore, path: &Path) -> Result<bool> {
    let Some(text) = path.to_str() else {
        return Ok(false);
    };
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM pending_file_deletes WHERE path = ?1")?
        .execute([text])?;
    Ok(changed > 0)
}
