use rusqlite::{Transaction, params};

use crate::domain::{
    CallDirection, CallOutcome, ChatId, MediaPreview, MessageId, MessageItem, MessageKind,
    ReceiptState, UserId, last_sender_of,
};
use crate::storage::Result;

pub(super) fn migrate_v10_to_v11(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_starred
             ON messages (starred, timestamp DESC)
             WHERE starred = 1;",
    )?;
    Ok(())
}

pub(super) fn migrate_v11_to_v12(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_secrets (
             chat_id    TEXT NOT NULL,
             message_id TEXT NOT NULL,
             secret     BLOB NOT NULL,
             PRIMARY KEY (chat_id, message_id)
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v11_to_v12_chat_and_message_meta(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_chat_column("ephemeral_expiration")? {
        tx.execute_batch(
            "ALTER TABLE chats ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_chat_column("pinned_message_id")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN pinned_message_id TEXT;")?;
    }
    if !has_chat_column("pinned_until")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN pinned_until INTEGER;")?;
    }
    let has_message_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_message_column("view_once")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN view_once INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !has_message_column("view_once_opened")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN view_once_opened INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_message_column("kept")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN kept INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !has_message_column("ephemeral_expiration")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN ephemeral_expiration INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_message_column("link_preview_json")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN link_preview_json TEXT;")?;
    }
    Ok(())
}

pub(super) fn migrate_v13_to_v14_message_receipts(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_receipts (
             chat_id      TEXT NOT NULL,
             message_id   TEXT NOT NULL,
             user_id      TEXT NOT NULL,
             delivered_at INTEGER,
             read_at      INTEGER,
             played_at    INTEGER,
             PRIMARY KEY (chat_id, message_id, user_id),
             FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v14_to_v15_favorites_labels_lock(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_chat_column("is_favorite")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !has_chat_column("is_locked")? {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN is_locked INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS labels (
             id          TEXT PRIMARY KEY NOT NULL,
             name        TEXT NOT NULL,
             color       INTEGER NOT NULL DEFAULT 0,
             order_index INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS chat_labels (
             chat_id  TEXT NOT NULL,
             label_id TEXT NOT NULL,
             PRIMARY KEY (chat_id, label_id)
         );
         CREATE INDEX IF NOT EXISTS chat_labels_by_label ON chat_labels (label_id);",
    )?;
    Ok(())
}

pub(super) fn migrate_v15_to_v16_status_tables(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS status_items (
             id           TEXT PRIMARY KEY NOT NULL,
             author_id    TEXT NOT NULL,
             author_name  TEXT NOT NULL,
             wire_author  TEXT,
             outgoing     INTEGER NOT NULL DEFAULT 0,
             timestamp    INTEGER NOT NULL,
             content_json TEXT NOT NULL,
             viewed       INTEGER NOT NULL DEFAULT 0,
             raw_proto    BLOB
         );
         CREATE INDEX IF NOT EXISTS status_items_author_ts
             ON status_items (author_id, timestamp);
         CREATE TABLE IF NOT EXISTS status_mutes (
             user_id TEXT PRIMARY KEY NOT NULL,
             muted   INTEGER NOT NULL DEFAULT 1
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v16_to_v17_call_logs(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS call_logs (
             call_id           TEXT PRIMARY KEY NOT NULL,
             peer_id           TEXT NOT NULL,
             peer_name         TEXT NOT NULL,
             chat_id           TEXT,
             direction         TEXT NOT NULL,
             is_video          INTEGER NOT NULL DEFAULT 0,
             is_group          INTEGER NOT NULL DEFAULT 0,
             outcome           TEXT NOT NULL,
             started_at        INTEGER NOT NULL,
             duration_secs     INTEGER,
             participants_json TEXT NOT NULL DEFAULT '[]'
         );
         CREATE INDEX IF NOT EXISTS call_logs_started_at
             ON call_logs (started_at DESC);",
    )?;
    Ok(())
}

pub(super) fn migrate_v18_to_v19_media_sha256_index(tx: &Transaction<'_>) -> Result<()> {
    let has_message_column = |name: &str| -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !has_message_column("media_sha256")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN media_sha256 BLOB;")?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_media_sha256
             ON messages (media_sha256, timestamp DESC)
             WHERE media_sha256 IS NOT NULL;
         UPDATE messages SET media_status_json = '\"NotDownloaded\"'
             WHERE media_local_path IS NULL
               AND media_status_json LIKE '{\"Failed\":%';",
    )?;
    Ok(())
}

pub(super) fn migrate_v19_to_v20(tx: &Transaction<'_>) -> Result<()> {
    let has_chat_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_mentions_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_chat_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_mentions_json TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_mentions_json = (
             SELECT CASE WHEN m.deleted THEN NULL ELSE m.mentions_json END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v20_to_v21(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_downloading
             ON messages (chat_id, id)
             WHERE media_status_json LIKE '{\"Downloading\":%';
         CREATE INDEX IF NOT EXISTS messages_pending_outgoing
             ON messages (chat_id, id)
             WHERE outgoing = 1 AND receipt = '\"Pending\"';
         CREATE INDEX IF NOT EXISTS messages_unindexed_media_raw
             ON messages (row_id)
             WHERE raw_proto IS NOT NULL
               AND media_status_json IS NOT NULL
               AND media_sha256 IS NULL;",
    )?;
    Ok(())
}

pub(super) fn migrate_v21_to_v22(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_active_ts
             ON messages (timestamp DESC, id DESC)
             WHERE deleted = 0;",
    )?;
    Ok(())
}

pub(super) fn migrate_v22_to_v23(tx: &Transaction<'_>) -> Result<()> {
    let rows = {
        let mut stmt = tx.prepare(
            "SELECT c.call_id, COALESCE(NULLIF(c.chat_id, ''), c.peer_id), c.peer_id, c.peer_name,
                    c.direction, c.is_video, c.is_group, c.outcome, c.started_at, c.duration_secs
             FROM call_logs c
             JOIN chats ch ON ch.id = COALESCE(NULLIF(c.chat_id, ''), c.peer_id)
             WHERE c.outcome != 'ongoing'
             ORDER BY c.started_at ASC, c.call_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, i64>(6)? != 0,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, Option<i64>>(9)?,
            ));
        }
        out
    };
    for (
        call_id,
        chat_id,
        peer_id,
        peer_name,
        direction,
        is_video,
        is_group,
        outcome,
        started_at,
        duration_secs,
    ) in rows
    {
        let outgoing = CallDirection::parse(&direction) == Some(CallDirection::Outgoing);
        let duration_secs = duration_secs.and_then(|value| u32::try_from(value).ok());
        let message = MessageItem {
            id: MessageId::new(format!("call:{call_id}")),
            chat_id: ChatId::new(chat_id),
            sender_id: UserId::new(if outgoing { String::new() } else { peer_id }),
            sender_name: if outgoing {
                "You".to_owned()
            } else {
                peer_name
            },
            outgoing,
            timestamp: started_at,
            seq: 0,
            kind: MessageKind::Call {
                call_id: Some(call_id),
                is_video,
                is_group,
                outcome: CallOutcome::parse(&outcome).unwrap_or(CallOutcome::Missed),
                duration_secs,
            },
            reply_to: None,
            reactions: Vec::new(),
            receipt: if outgoing {
                ReceiptState::Sent
            } else {
                ReceiptState::Read
            },
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            ephemeral_start: 0,
            link_preview: None,
            label_ids: Vec::new(),
        };
        let kind_json = serde_json::to_string(&message.kind)?;
        let receipt_json = serde_json::to_string(&message.receipt)?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO messages
                 (chat_id, id, timestamp, sender_id, sender_name, outgoing, kind_json, reply_json,
                  receipt, edited, deleted, starred, forwarded, mentions_json, view_once,
                  view_once_opened, kept, ephemeral_expiration, link_preview_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, 0, 0, 0, 0, NULL, 0, 0, 0, 0, NULL)",
            rusqlite::params![
                message.chat_id.0,
                message.id.0,
                message.timestamp,
                message.sender_id.0,
                message.sender_name,
                message.outgoing,
                kind_json,
                receipt_json,
            ],
        )?;
        if inserted == 0 {
            continue;
        }
        let preview = message.kind.preview();
        let last_sender = last_sender_of(&message);
        let last_media = MediaPreview::of(&message).map(MediaPreview::as_str);
        let last_receipt = message
            .outgoing
            .then(|| serde_json::to_string(&message.receipt))
            .transpose()?;
        tx.execute(
            "UPDATE chats
             SET last_message_preview = ?2,
                 last_message_ts = ?3,
                 last_message_outgoing = ?4,
                 last_receipt = ?5,
                 last_sender = ?6,
                 last_media = ?7,
                 last_mentions_json = NULL
             WHERE id = ?1 AND last_message_ts < ?3",
            rusqlite::params![
                message.chat_id.0,
                preview,
                message.timestamp,
                message.outgoing,
                last_receipt,
                last_sender,
                last_media,
            ],
        )?;
    }
    Ok(())
}

pub(super) fn repair_stale_unread_after_outgoing(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "UPDATE messages SET receipt = '\"Read\"'
         WHERE outgoing = 0
           AND receipt != '\"Read\"'
           AND EXISTS (
               SELECT 1 FROM chats c
               WHERE c.id = messages.chat_id
                 AND c.unread_count > 0
                 AND c.last_message_outgoing = 1
                 AND messages.timestamp <= c.last_message_ts
                 AND NOT EXISTS (
                     SELECT 1 FROM messages m
                     WHERE m.chat_id = c.id
                       AND m.outgoing = 0
                       AND m.deleted = 0
                       AND m.timestamp > c.last_message_ts
                 )
           );
         UPDATE chats SET unread_count = 0
         WHERE unread_count > 0
           AND last_message_outgoing = 1
           AND NOT EXISTS (
               SELECT 1 FROM messages m
               WHERE m.chat_id = chats.id
                 AND m.outgoing = 0
                 AND m.deleted = 0
                 AND m.timestamp > chats.last_message_ts
           );",
    )?;
    Ok(())
}

pub(super) fn migrate_v23_to_v24_chat_notify(tx: &Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'notify_for_json')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch(
            "ALTER TABLE chats ADD COLUMN notify_for_json TEXT NOT NULL DEFAULT '\"All\"';",
        )?;
    }
    Ok(())
}

pub(super) fn migrate_v24_to_v25_pinned_messages(tx: &Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'pinned_messages_json')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN pinned_messages_json TEXT;")?;
    }
    let rows: Vec<(String, String, Option<i64>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, pinned_message_id, pinned_until FROM chats
             WHERE pinned_message_id IS NOT NULL
               AND (pinned_messages_json IS NULL OR pinned_messages_json = '[]')",
        )?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    for (chat_id, message_id, pinned_until) in rows {
        let pins = vec![crate::domain::ChatPin {
            message_id: crate::domain::MessageId::new(message_id),
            pinned_at: 0,
            pinned_until,
        }];
        let json = serde_json::to_string(&pins)?;
        tx.execute(
            "UPDATE chats SET pinned_messages_json = ?2 WHERE id = ?1",
            rusqlite::params![chat_id, json],
        )?;
    }
    Ok(())
}

pub(super) fn migrate_v25_to_v26_ephemeral_start(tx: &Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'ephemeral_start')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN ephemeral_start INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

pub(super) fn migrate_v26_to_v27_expiry_index(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_expiry_due
             ON messages (((CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration))
             WHERE ephemeral_expiration > 0 AND kept = 0;
         CREATE INDEX IF NOT EXISTS messages_media_local_path
             ON messages (media_local_path)
             WHERE media_local_path IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messages_media_thumbnail_path
             ON messages (media_thumbnail_path)
             WHERE media_thumbnail_path IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messages_link_preview_thumbnail
             ON messages (json_extract(link_preview_json, '$.thumbnail_path'))
             WHERE link_preview_json IS NOT NULL;",
    )?;
    Ok(())
}

pub(super) fn migrate_v27_to_v28_pending_file_deletes(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_file_deletes (
             path      TEXT PRIMARY KEY NOT NULL,
             queued_at INTEGER NOT NULL
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v28_to_v29_chat_extras_index(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS chats_extras
             ON chats (id)
             WHERE notify_for_json != '\"All\"' OR pinned_messages_json IS NOT NULL;",
    )?;
    Ok(())
}

pub(super) fn migrate_v29_to_v30_status_viewers(tx: &Transaction<'_>) -> Result<()> {
    let has_audience = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('status_items') WHERE name = 'audience_json')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !has_audience {
        tx.execute_batch("ALTER TABLE status_items ADD COLUMN audience_json TEXT;")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS status_viewers (
             status_id  TEXT NOT NULL,
             viewer_id  TEXT NOT NULL,
             viewed_at  INTEGER,
             reaction   TEXT,
             reacted_at INTEGER,
             PRIMARY KEY (status_id, viewer_id)
         );
         CREATE INDEX IF NOT EXISTS status_viewers_by_status
             ON status_viewers (status_id);",
    )?;
    Ok(())
}

pub(super) fn migrate_v30_to_v31_quick_replies(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS quick_replies (
             id            TEXT PRIMARY KEY NOT NULL,
             shortcut      TEXT NOT NULL,
             message       TEXT NOT NULL,
             keywords_json TEXT NOT NULL DEFAULT '[]',
             count         INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v31_to_v32_drafts(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS drafts (
             chat_id       TEXT PRIMARY KEY NOT NULL,
             text          TEXT NOT NULL DEFAULT '',
             reply_json    TEXT,
             mentions_json TEXT,
             updated_at    INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v32_to_v33_message_labels(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_labels (
             chat_id    TEXT NOT NULL,
             message_id TEXT NOT NULL,
             label_id   TEXT NOT NULL,
             PRIMARY KEY (chat_id, message_id, label_id),
             FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS message_labels_by_label ON message_labels (label_id);",
    )?;
    Ok(())
}

pub(super) fn migrate_v33_to_v34_chat_themes(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_themes (
             chat_id      TEXT PRIMARY KEY NOT NULL,
             theme_json   TEXT NOT NULL,
             updated_ms   INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v34_to_v35_scheduled_messages(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS scheduled_messages (
             id            TEXT PRIMARY KEY NOT NULL,
             chat_id       TEXT NOT NULL,
             preview       TEXT NOT NULL,
             send_at       INTEGER NOT NULL,
             reveal_key_id TEXT NOT NULL,
             reveal_key    BLOB NOT NULL,
             created_at    INTEGER NOT NULL,
             state         TEXT NOT NULL DEFAULT 'scheduled'
         );
         CREATE INDEX IF NOT EXISTS scheduled_messages_chat
             ON scheduled_messages (chat_id, send_at);
         CREATE INDEX IF NOT EXISTS scheduled_messages_reveal
             ON scheduled_messages (reveal_key_id);",
    )?;
    Ok(())
}

pub(super) fn migrate_v35_to_v36_scheduled_state(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('scheduled_messages') WHERE name = 'state')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch(
            "ALTER TABLE scheduled_messages ADD COLUMN state TEXT NOT NULL DEFAULT 'scheduled';",
        )?;
    }
    Ok(())
}

pub(super) fn migrate_v36_to_v37_global_media_indexes(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_global_media_ts
             ON messages (timestamp DESC, id DESC, chat_id DESC)
             WHERE deleted = 0 AND view_once = 0
               AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
                    OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
                    OR kind_json LIKE '%http%');
         CREATE INDEX IF NOT EXISTS messages_global_media_size
             ON messages ((COALESCE(CAST(json_extract(kind_json, '$.Image.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Video.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Document.media.size_bytes') AS INTEGER), 0)) DESC, timestamp DESC, id DESC, chat_id DESC)
             WHERE deleted = 0 AND view_once = 0
               AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
                    OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
                    OR kind_json LIKE '%http%');",
    )?;
    Ok(())
}

pub(super) fn migrate_v37_to_v38_message_seq(tx: &Transaction<'_>) -> Result<()> {
    let has_seq: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'seq')",
        [],
        |row| row.get(0),
    )?;
    if !has_seq {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN seq INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.execute("UPDATE messages SET seq = row_id", [])?;
    let rows: Vec<(i64, String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT row_id, chat_id, timestamp FROM messages ORDER BY row_id ASC",
        )?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let mut updates: Vec<(i64, i64)> = Vec::new();
    let is_boundary = |left: &(i64, String, i64), right: &(i64, String, i64)| {
        right.0 != left.0.saturating_add(1)
            || right.1 != left.1
            || right.2 < left.2
    };
    let mut start = 0usize;
    for end in 1..=rows.len() {
        let boundary = end == rows.len() || is_boundary(&rows[end - 1], &rows[end]);
        if !boundary {
            continue;
        }
        let run = &rows[start..end];
        if run.len() >= 5 {
            let mut group = 0usize;
            while group < run.len() {
                let mut next = group + 1;
                while next < run.len() && run[next].2 == run[group].2 {
                    next += 1;
                }
                if next - group >= 2 {
                    for offset in 0..(next - group) {
                        let row_id = run[group + offset].0;
                        let seq = run[next - 1 - offset].0;
                        if seq != row_id {
                            updates.push((row_id, seq));
                        }
                    }
                }
                group = next;
            }
        }
        start = end;
    }
    if !updates.is_empty() {
        let mut stmt = tx.prepare_cached("UPDATE messages SET seq = ?2 WHERE row_id = ?1")?;
        for (row_id, seq) in updates {
            stmt.execute(params![row_id, seq])?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_seq (
             id    INTEGER PRIMARY KEY CHECK (id = 1),
             value INTEGER NOT NULL
         );",
    )?;
    tx.execute(
        "INSERT INTO message_seq (id, value)
         SELECT 1, COALESCE(MAX(seq), 0) FROM messages
         WHERE true
         ON CONFLICT(id) DO UPDATE SET value = MAX(value, excluded.value)",
        [],
    )?;
    tx.execute_batch(
        "DROP INDEX IF EXISTS messages_page;
         DROP INDEX IF EXISTS messages_active_ts;
         DROP INDEX IF EXISTS messages_starred;
         DROP INDEX IF EXISTS messages_global_media_ts;
         DROP INDEX IF EXISTS messages_global_media_size;
         CREATE INDEX IF NOT EXISTS messages_page
             ON messages (chat_id, timestamp, seq, id);
         CREATE INDEX IF NOT EXISTS messages_active_ts
             ON messages (timestamp DESC, seq DESC, id DESC)
             WHERE deleted = 0;
         CREATE INDEX IF NOT EXISTS messages_starred
             ON messages (starred, timestamp DESC, seq DESC, id DESC)
             WHERE starred = 1;
         CREATE INDEX IF NOT EXISTS messages_global_media_ts
             ON messages (timestamp DESC, seq DESC, id DESC, chat_id DESC)
             WHERE deleted = 0 AND view_once = 0
               AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
                    OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
                    OR kind_json LIKE '%http%');
         CREATE INDEX IF NOT EXISTS messages_global_media_size
             ON messages ((COALESCE(CAST(json_extract(kind_json, '$.Image.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Video.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Document.media.size_bytes') AS INTEGER), 0)) DESC, timestamp DESC, seq DESC, id DESC, chat_id DESC)
             WHERE deleted = 0 AND view_once = 0
               AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
                    OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
                    OR kind_json LIKE '%http%');",
    )?;
    Ok(())
}

pub(super) fn migrate_v38_to_v39_account_meta(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS account_meta (
             id  INTEGER PRIMARY KEY CHECK (id = 1),
             pn  TEXT,
             lid TEXT
         );",
    )?;
    Ok(())
}
