use rusqlite::{Connection, OptionalExtension, params};

use super::SqliteChatStore;
use crate::storage::{
    Result, StagedHistoryChunk, StagedHistoryKey, StagedHistoryMeta, StagedHistoryNotification,
    StorageError, sha256_hex,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StagingPayload {
    Empty,
    Staged(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StagingState {
    Missing,
    Row {
        notification: StagingPayload,
        compressed: StagingPayload,
        ingested: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StagingColumn {
    Notification,
    Chunk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StagingEvent {
    Stage { column: StagingColumn, hash: String },
    Ingest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StagingEffect {
    Insert,
    Update,
    MarkIngested,
    Unchanged,
}

fn stage_payload(
    payload: StagingPayload,
    hash: String,
    label: &str,
) -> Result<(StagingPayload, StagingEffect)> {
    match payload {
        StagingPayload::Staged(existing) if existing == hash => {
            Ok((StagingPayload::Staged(existing), StagingEffect::Unchanged))
        }
        StagingPayload::Staged(_) => Err(StorageError::Corrupt(format!(
            "conflicting history sync {label} for key"
        ))),
        StagingPayload::Empty => Ok((StagingPayload::Staged(hash), StagingEffect::Update)),
    }
}

pub(super) fn transition(
    state: StagingState,
    event: StagingEvent,
) -> Result<(StagingState, StagingEffect)> {
    match (state, event) {
        (StagingState::Missing, StagingEvent::Stage { column, hash }) => {
            let (notification, compressed) = match column {
                StagingColumn::Notification => {
                    (StagingPayload::Staged(hash), StagingPayload::Empty)
                }
                StagingColumn::Chunk => (StagingPayload::Empty, StagingPayload::Staged(hash)),
            };
            Ok((
                StagingState::Row {
                    notification,
                    compressed,
                    ingested: false,
                },
                StagingEffect::Insert,
            ))
        }
        (
            StagingState::Row {
                notification,
                compressed,
                ingested,
            },
            StagingEvent::Stage { column, hash },
        ) => match column {
            StagingColumn::Notification => {
                let (notification, effect) = stage_payload(notification, hash, "notification")?;
                Ok((
                    StagingState::Row {
                        notification,
                        compressed,
                        ingested,
                    },
                    effect,
                ))
            }
            StagingColumn::Chunk => {
                let (compressed, effect) = stage_payload(compressed, hash, "chunk")?;
                Ok((
                    StagingState::Row {
                        notification,
                        compressed,
                        ingested,
                    },
                    effect,
                ))
            }
        },
        (StagingState::Missing, StagingEvent::Ingest) => {
            Ok((StagingState::Missing, StagingEffect::Unchanged))
        }
        (
            StagingState::Row {
                notification,
                compressed,
                ingested,
            },
            StagingEvent::Ingest,
        ) => {
            if ingested {
                Ok((
                    StagingState::Row {
                        notification,
                        compressed,
                        ingested,
                    },
                    StagingEffect::Unchanged,
                ))
            } else {
                Ok((
                    StagingState::Row {
                        notification,
                        compressed,
                        ingested: true,
                    },
                    StagingEffect::MarkIngested,
                ))
            }
        }
    }
}

fn load_staging_state(conn: &Connection, key: &StagedHistoryKey) -> Result<StagingState> {
    let row: Option<(Option<String>, Option<String>, bool)> = conn
        .prepare_cached(
            "SELECT notification_hash, compressed_hash, ingested
             FROM history_sync_staging
             WHERE chat = ?1 AND sender = ?2 AND id = ?3",
        )?
        .query_row([&key.chat, &key.sender, &key.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    Ok(match row {
        None => StagingState::Missing,
        Some((notification, compressed, ingested)) => StagingState::Row {
            notification: notification.map_or(StagingPayload::Empty, StagingPayload::Staged),
            compressed: compressed.map_or(StagingPayload::Empty, StagingPayload::Staged),
            ingested,
        },
    })
}

pub(super) fn stage_history_notification(
    store: &SqliteChatStore,
    key: &StagedHistoryKey,
    meta: &StagedHistoryMeta,
    notification: &[u8],
    created_at: i64,
) -> Result<()> {
    let hash = sha256_hex(notification);
    store.with_tx(|tx| {
        let state = load_staging_state(tx, key)?;
        let (_, effect) = transition(
            state,
            StagingEvent::Stage {
                column: StagingColumn::Notification,
                hash: hash.clone(),
            },
        )?;
        match effect {
            StagingEffect::Insert => {
                tx.execute(
                    "INSERT INTO history_sync_staging
                         (chat, sender, id, sync_type, chunk_order, progress, session_id,
                          notification, notification_hash, ingested, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)",
                    params![
                        &key.chat,
                        &key.sender,
                        &key.id,
                        meta.sync_type,
                        meta.chunk_order,
                        meta.progress,
                        meta.session_id,
                        notification,
                        hash,
                        created_at,
                    ],
                )?;
            }
            StagingEffect::Update => {
                tx.execute(
                    "UPDATE history_sync_staging
                     SET notification = ?4, notification_hash = ?5
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                    params![&key.chat, &key.sender, &key.id, notification, hash],
                )?;
            }
            StagingEffect::Unchanged => {}
            StagingEffect::MarkIngested => {
                return Err(StorageError::Corrupt(
                    "invalid history sync staging action".into(),
                ));
            }
        }
        Ok(())
    })
}

pub(super) fn stage_history_chunk(
    store: &SqliteChatStore,
    key: &StagedHistoryKey,
    meta: &StagedHistoryMeta,
    compressed: &[u8],
    created_at: i64,
) -> Result<()> {
    let hash = sha256_hex(compressed);
    store.with_tx(|tx| {
        let state = load_staging_state(tx, key)?;
        let (_, effect) = transition(
            state,
            StagingEvent::Stage {
                column: StagingColumn::Chunk,
                hash: hash.clone(),
            },
        )?;
        match effect {
            StagingEffect::Insert => {
                tx.execute(
                    "INSERT INTO history_sync_staging
                         (chat, sender, id, sync_type, chunk_order, progress, session_id,
                          compressed, compressed_hash, ingested, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)",
                    params![
                        &key.chat,
                        &key.sender,
                        &key.id,
                        meta.sync_type,
                        meta.chunk_order,
                        meta.progress,
                        meta.session_id,
                        compressed,
                        hash,
                        created_at,
                    ],
                )?;
            }
            StagingEffect::Update => {
                tx.execute(
                    "UPDATE history_sync_staging
                     SET compressed = ?4, compressed_hash = ?5,
                         sync_type = COALESCE(?6, sync_type),
                         chunk_order = COALESCE(?7, chunk_order),
                         progress = COALESCE(?8, progress),
                         session_id = COALESCE(?9, session_id)
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                    params![
                        &key.chat,
                        &key.sender,
                        &key.id,
                        compressed,
                        hash,
                        meta.sync_type,
                        meta.chunk_order,
                        meta.progress,
                        meta.session_id,
                    ],
                )?;
            }
            StagingEffect::Unchanged => {}
            StagingEffect::MarkIngested => {
                return Err(StorageError::Corrupt(
                    "invalid history sync staging action".into(),
                ));
            }
        }
        Ok(())
    })
}

pub(super) fn mark_staged_history_ingested_by_hash(
    store: &SqliteChatStore,
    compressed_hash: &str,
) -> Result<usize> {
    let updated = store.conn().execute(
        "UPDATE history_sync_staging
         SET ingested = 1, notification = NULL, compressed = NULL
         WHERE compressed_hash = ?1 AND ingested = 0",
        [compressed_hash],
    )?;
    Ok(updated)
}

pub(super) fn mark_staged_history_ingested_by_key(
    store: &SqliteChatStore,
    key: &StagedHistoryKey,
) -> Result<bool> {
    store.with_tx(|tx| {
        let state = load_staging_state(tx, key)?;
        let (_, effect) = transition(state, StagingEvent::Ingest)?;
        match effect {
            StagingEffect::MarkIngested => {
                let updated = tx.execute(
                    "UPDATE history_sync_staging
                     SET ingested = 1, notification = NULL, compressed = NULL
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3 AND ingested = 0",
                    [&key.chat, &key.sender, &key.id],
                )?;
                Ok(updated > 0)
            }
            StagingEffect::Unchanged => Ok(false),
            _ => Err(StorageError::Corrupt(
                "invalid history sync staging action".into(),
            )),
        }
    })
}

pub(super) fn list_pending_staged_history_chunks(
    store: &SqliteChatStore,
) -> Result<Vec<StagedHistoryChunk>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT chat, sender, id, sync_type, chunk_order, progress, session_id, compressed
         FROM history_sync_staging
         WHERE ingested = 0 AND compressed IS NOT NULL
         ORDER BY created_at ASC, chunk_order ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(StagedHistoryChunk {
            key: StagedHistoryKey {
                chat: row.get(0)?,
                sender: row.get(1)?,
                id: row.get(2)?,
            },
            meta: StagedHistoryMeta {
                sync_type: row.get(3)?,
                chunk_order: row.get(4)?,
                progress: row.get(5)?,
                session_id: row.get(6)?,
            },
            compressed: row.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn list_pending_staged_history_notifications(
    store: &SqliteChatStore,
    created_before: i64,
) -> Result<Vec<StagedHistoryNotification>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT chat, sender, id, notification, created_at
         FROM history_sync_staging
         WHERE ingested = 0 AND compressed IS NULL AND notification IS NOT NULL
           AND created_at < ?1
         ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([created_before], |row| {
        Ok(StagedHistoryNotification {
            key: StagedHistoryKey {
                chat: row.get(0)?,
                sender: row.get(1)?,
                id: row.get(2)?,
            },
            notification: row.get(3)?,
            created_at: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests;
