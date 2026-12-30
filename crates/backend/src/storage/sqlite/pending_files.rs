use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};

use super::SqliteChatStore;
use super::expiry::{expiry_deadline_sql, expiry_start_sql, path_referenced};
use crate::domain::{ChatId, LinkPreview, MessageId, MessageKind};
use crate::storage::{PendingDeleteFile, PendingFileDelete, Result};

pub(super) fn sticker_sound_path(kind_json: &str, local_path: &str) -> Option<PathBuf> {
    if !kind_json.starts_with("{\"Sticker\"") {
        return None;
    }
    let mut kind: MessageKind = serde_json::from_str(kind_json).ok()?;
    if let Some(media) = kind.media_mut() {
        media.local_path = Some(PathBuf::from(local_path));
    }
    kind.sound_path()
}

pub(super) fn collect_message_delete_files(
    kind_json: &str,
    local_path: Option<&str>,
    thumbnail_path: Option<&str>,
    link_preview_json: Option<&str>,
) -> Vec<PendingDeleteFile> {
    let mut files = Vec::new();
    if let Some(local) = local_path {
        let local_buf = PathBuf::from(local);
        if let Some(sound) = sticker_sound_path(kind_json, local) {
            files.push(PendingDeleteFile {
                path: sound,
                owner: Some(local_buf.clone()),
            });
        }
        files.push(PendingDeleteFile {
            path: local_buf,
            owner: None,
        });
    }
    if let Some(thumb) = thumbnail_path {
        files.push(PendingDeleteFile {
            path: PathBuf::from(thumb),
            owner: None,
        });
    }
    if let Some(link_json) = link_preview_json
        && let Ok(preview) = serde_json::from_str::<LinkPreview>(link_json)
        && let Some(thumb) = preview.thumbnail_path
    {
        files.push(PendingDeleteFile {
            path: thumb,
            owner: None,
        });
    }
    if kind_json.starts_with("{\"Order\"")
        && let Ok(MessageKind::Order(card)) = serde_json::from_str::<MessageKind>(kind_json)
        && let Some(thumb) = card.thumbnail_path
    {
        files.push(PendingDeleteFile {
            path: thumb,
            owner: None,
        });
    }
    files
}

pub(super) fn queue_unreferenced_files(
    tx: &Transaction<'_>,
    files: &[PendingDeleteFile],
    now: i64,
) -> Result<()> {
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
            "INSERT OR IGNORE INTO pending_file_deletes (path, queued_at) VALUES (?1, ?2)",
            params![text, now],
        )?;
    }
    Ok(())
}

impl SqliteChatStore {
    pub fn delete_expired_message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        files: &[PendingDeleteFile],
        now: i64,
    ) -> Result<bool> {
        self.delete_expired_message_collecting_quotes(chat, id, files, now)
            .map(|(deleted, _)| deleted)
    }

    pub fn delete_expired_message_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
        files: &[PendingDeleteFile],
        now: i64,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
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
        self.with_tx(|tx| {
            let row_id: Option<i64> = tx
                .prepare_cached(&delete_sql)?
                .query_row(params![chat.0, id.0, now], |row| row.get(0))
                .optional()?;
            let Some(row_id) = row_id else {
                return Ok((false, Vec::new()));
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
            tx.execute(
                "DELETE FROM community_comments WHERE chat_id = ?1 AND parent_message_id = ?2",
                [&chat.0, &id.0],
            )?;
            tx.execute(
                "INSERT INTO expired_message_tombstones (chat_id, message_id, expired_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (chat_id, message_id) DO UPDATE SET
                     expired_at = MAX(expired_message_tombstones.expired_at, excluded.expired_at)",
                params![&chat.0, &id.0, now],
            )?;
            super::expiry::prune_expired_message_tombstones(tx, now)?;
            let redacted = super::messages::wipe_cutoffs::redact_replies_and_drafts_in_tx(
                tx,
                &chat.0,
                &id.0,
                "Disappearing message",
            )?;
            queue_unreferenced_files(tx, files, now)?;
            Ok((true, redacted))
        })
    }

    pub fn pending_file_deletes(&self) -> Result<Vec<PendingFileDelete>> {
        let conn = self.read_conn();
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

    pub fn remove_pending_file_delete(&self, path: &Path) -> Result<bool> {
        let Some(text) = path.to_str() else {
            return Ok(false);
        };
        let changed = self
            .conn()
            .prepare_cached("DELETE FROM pending_file_deletes WHERE path = ?1")?
            .execute([text])?;
        Ok(changed > 0)
    }
}
