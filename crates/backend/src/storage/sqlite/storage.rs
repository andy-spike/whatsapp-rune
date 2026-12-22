use std::collections::HashSet;
use std::path::PathBuf;

use rusqlite::params;

use super::SqliteChatStore;
use super::expiry::{not_expired_sql, path_referenced};
use super::sql::to_json;
use crate::domain::{ChatId, ClearedMedia, MediaReference, MediaStatus, MessageId};
use crate::storage::Result;

pub(super) fn media_references(
    store: &SqliteChatStore,
    chat: Option<&ChatId>,
    now: i64,
) -> Result<Vec<MediaReference>> {
    let conn = store.read_conn();
    let filter = not_expired_sql("m.", now);
    let base = format!(
        "SELECT m.chat_id, m.id, m.media_local_path, m.media_thumbnail_path,
                CASE WHEN m.raw_proto IS NULL THEN 1 ELSE 0 END
         FROM messages m
         WHERE m.deleted = 0 AND m.view_once = 0
           AND (m.media_local_path IS NOT NULL OR m.media_thumbnail_path IS NOT NULL)
           AND {filter}"
    );
    fn mapper(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaReference> {
        let local: Option<String> = row.get(2)?;
        let thumbnail: Option<String> = row.get(3)?;
        Ok(MediaReference {
            chat_id: ChatId(row.get(0)?),
            message_id: MessageId(row.get(1)?),
            local_path: local.map(PathBuf::from),
            thumbnail_path: thumbnail.map(PathBuf::from),
            irreplaceable: row.get::<_, i64>(4)? != 0,
        })
    }
    if let Some(chat) = chat {
        let sql = format!("{base} AND m.chat_id = ?1 ORDER BY m.timestamp, m.seq, m.id");
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![chat.0], mapper)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    } else {
        let sql = format!(
            "{base}
             AND NOT EXISTS (
                 SELECT 1 FROM chats c WHERE c.id = m.chat_id AND c.is_locked = 1
             )
             ORDER BY m.chat_id, m.timestamp, m.seq, m.id"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], mapper)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

pub(super) fn clear_media_for_paths(
    store: &SqliteChatStore,
    chat: &ChatId,
    paths: &[PathBuf],
    now: i64,
) -> Result<ClearedMedia> {
    let allowed: HashSet<PathBuf> = paths.iter().cloned().collect();
    store.with_tx(|tx| {
        let mut updated: Vec<MessageId> = Vec::new();
        let mut to_queue: Vec<PathBuf> = Vec::new();
        for path in paths {
            let Some(text) = path.to_str() else {
                continue;
            };
            let rows: Vec<(String, Option<String>, Option<String>, bool)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT id, media_local_path, media_thumbnail_path, raw_proto IS NULL
                     FROM messages
                     WHERE chat_id = ?1 AND (media_local_path = ?2 OR media_thumbnail_path = ?2)",
                )?;
                let mapped = stmt.query_map(params![chat.0, text], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get::<_, i64>(3)? != 0,
                    ))
                })?;
                mapped.collect::<rusqlite::Result<_>>()?
            };
            for (id, local, thumbnail, raw_missing) in rows {
                if local.as_deref() == Some(text) {
                    let status = if raw_missing {
                        MediaStatus::DeletedPermanently
                    } else {
                        MediaStatus::Deleted
                    };
                    let status_json = to_json(&status)?;
                    tx.execute(
                        "UPDATE messages
                         SET media_local_path = NULL, media_thumbnail_path = NULL,
                             media_status_json = ?3
                         WHERE chat_id = ?1 AND id = ?2",
                        params![chat.0, id, status_json],
                    )?;
                    if let Some(thumbnail) = thumbnail {
                        let thumbnail = PathBuf::from(thumbnail);
                        if allowed.contains(&thumbnail) {
                            to_queue.push(thumbnail);
                        }
                    }
                    updated.push(MessageId(id));
                } else if thumbnail.as_deref() == Some(text) {
                    tx.execute(
                        "UPDATE messages SET media_thumbnail_path = NULL
                         WHERE chat_id = ?1 AND id = ?2",
                        params![chat.0, id],
                    )?;
                }
            }
            to_queue.push(path.clone());
        }
        updated.sort();
        updated.dedup();
        to_queue.sort();
        to_queue.dedup();
        let mut queued_paths = Vec::new();
        for path in to_queue {
            if path_referenced(tx, &path, None)? {
                continue;
            }
            let Some(text) = path.to_str() else {
                continue;
            };
            tx.execute(
                "INSERT INTO pending_file_deletes (path, queued_at) VALUES (?1, ?2)
                 ON CONFLICT(path) DO NOTHING",
                params![text, now],
            )?;
            queued_paths.push(path);
        }
        Ok(ClearedMedia {
            messages: updated,
            queued_paths,
        })
    })
}
