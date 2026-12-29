use rusqlite::{OptionalExtension, Transaction, params};

use super::super::sql::to_json;
use crate::storage::Result;

pub(super) fn migrate_v2_to_v3(tx: &Transaction<'_>) -> Result<()> {
    let has_forwarded: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'forwarded')",
        [],
        |row| row.get(0),
    )?;
    if !has_forwarded {
        tx.execute(
            "ALTER TABLE messages ADD COLUMN forwarded INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}

pub(super) fn migrate_v1_to_v2(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "DELETE FROM chats
         WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id)
           AND pinned = 0 AND archived = 0 AND muted_until IS NULL AND unread_count = 0;
         UPDATE chats
         SET last_message_ts = 0, last_message_preview = '', last_message_outgoing = 0, last_receipt = NULL
         WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id);
         UPDATE messages
         SET media_status_json = '\"NotDownloaded\"'
         WHERE media_status_json LIKE '{\"Downloading\":%';",
    )?;

    let mut min_reply_ts: std::collections::HashMap<(String, String), i64> =
        std::collections::HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT chat_id, timestamp, reply_json FROM messages WHERE reply_json IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let chat_id: String = row.get(0)?;
            let ts: i64 = row.get(1)?;
            let reply_json: String = row.get(2)?;
            if let Ok(quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json) {
                let key = (chat_id, quote.message_id.0);
                min_reply_ts
                    .entry(key)
                    .and_modify(|cur| *cur = (*cur).min(ts))
                    .or_insert(ts);
            }
        }
    }
    for ((chat_id, msg_id), reply_ts) in min_reply_ts {
        let clamped = reply_ts.saturating_sub(1).max(1);
        tx.execute(
            "UPDATE messages SET timestamp = ?3 WHERE chat_id = ?1 AND id = ?2 AND timestamp > ?3",
            params![chat_id, msg_id, clamped],
        )?;
    }

    let chat_ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM chats WHERE EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = chats.id)",
        )?;
        let mut rows = stmt.query([])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            ids.push(row.get(0)?);
        }
        ids
    };
    let latest_sql = "SELECT id, timestamp, outgoing, kind_json, receipt, deleted
         FROM messages WHERE chat_id = ?1 ORDER BY timestamp DESC, id DESC LIMIT 1";
    for chat_id in chat_ids {
        let newest: Option<(String, i64, bool, String, String, bool)> = tx
            .query_row(latest_sql, [&chat_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .optional()?;
        if let Some((_id, timestamp, outgoing, kind_json, receipt_json, deleted)) = newest {
            let preview = if deleted {
                "This message was deleted".to_owned()
            } else {
                serde_json::from_str::<crate::domain::MessageKind>(&kind_json)?.preview()
            };
            let receipt_value = if outgoing {
                let receipt: crate::domain::ReceiptState = serde_json::from_str(&receipt_json)?;
                Some(to_json(&receipt)?)
            } else {
                None
            };
            tx.execute(
                "UPDATE chats
                 SET last_message_ts = ?2,
                     last_message_preview = ?3,
                     last_message_outgoing = ?4,
                     last_receipt = ?5
                 WHERE id = ?1",
                params![chat_id, timestamp, preview, outgoing, receipt_value],
            )?;
        }
    }
    Ok(())
}

pub(super) fn migrate_v3_to_v4(tx: &Transaction<'_>) -> Result<()> {
    let has_wire_sender: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'wire_sender')",
        [],
        |row| row.get(0),
    )?;
    if !has_wire_sender {
        tx.execute("ALTER TABLE messages ADD COLUMN wire_sender TEXT", [])?;
    }
    tx.execute(
        "CREATE TABLE IF NOT EXISTS lid_pn_map (lid TEXT PRIMARY KEY NOT NULL, pn TEXT NOT NULL)",
        [],
    )?;
    Ok(())
}

pub(super) fn migrate_v4_to_v5(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_mutations (
             seq        INTEGER PRIMARY KEY AUTOINCREMENT,
             chat_id    TEXT NOT NULL,
             target_id  TEXT NOT NULL,
             author_id  TEXT NOT NULL,
             from_me    INTEGER NOT NULL,
             timestamp  INTEGER NOT NULL,
             kind_json  TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS pending_mutations_target
             ON pending_mutations (chat_id, target_id, seq);",
    )?;
    Ok(())
}

pub(super) fn migrate_v5_to_v6(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_sync_staging (
             chat              TEXT NOT NULL,
             sender            TEXT NOT NULL,
             id                TEXT NOT NULL,
             sync_type         INTEGER,
             chunk_order       INTEGER,
             progress          INTEGER,
             session_id        TEXT,
             notification      BLOB,
             notification_hash TEXT,
             compressed        BLOB,
             compressed_hash   TEXT,
             ingested          INTEGER NOT NULL DEFAULT 0,
             created_at        INTEGER NOT NULL,
             PRIMARY KEY (chat, sender, id)
         );
         CREATE INDEX IF NOT EXISTS history_sync_staging_pending
             ON history_sync_staging (ingested, created_at);
         CREATE INDEX IF NOT EXISTS history_sync_staging_hash
             ON history_sync_staging (compressed_hash);",
    )?;
    Ok(())
}

pub(super) fn migrate_v6_to_v7(tx: &Transaction<'_>) -> Result<()> {
    let has_raw_proto: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'raw_proto')",
        [],
        |row| row.get(0),
    )?;
    if !has_raw_proto {
        tx.execute("ALTER TABLE messages ADD COLUMN raw_proto BLOB", [])?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_irreplaceable_media
             ON messages (media_local_path)
             WHERE media_local_path IS NOT NULL AND raw_proto IS NULL;
         CREATE INDEX IF NOT EXISTS messages_replies
             ON messages (chat_id)
             WHERE reply_json IS NOT NULL;",
    )?;
    Ok(())
}

pub(super) fn migrate_v7_to_v8(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_sender')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_sender TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_sender = (
             SELECT CASE
                 WHEN m.outgoing = 0 AND m.kind_json NOT LIKE '{\"System\"%' AND m.sender_name <> ''
                 THEN m.sender_name
             END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v8_to_v9(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chats') WHERE name = 'last_media')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE chats ADD COLUMN last_media TEXT;")?;
    }
    tx.execute_batch(
        "UPDATE chats SET last_media = (
             SELECT CASE
                 WHEN m.deleted THEN NULL
                 WHEN m.kind_json LIKE '{\"Image\"%' THEN 'photo'
                 WHEN m.kind_json LIKE '{\"Video\"%' THEN 'video'
                 WHEN m.kind_json LIKE '{\"Audio\"%'
                     THEN CASE WHEN json_extract(m.kind_json, '$.Audio.ptt') THEN 'voice' ELSE 'audio' END
                 WHEN m.kind_json LIKE '{\"Document\"%' THEN 'document'
                 WHEN m.kind_json LIKE '{\"Sticker\"%' THEN 'sticker'
             END
             FROM messages m
             WHERE m.chat_id = chats.id
             ORDER BY m.timestamp DESC, m.id DESC
             LIMIT 1
         );",
    )?;
    Ok(())
}

pub(super) fn migrate_v9_to_v10(tx: &Transaction<'_>) -> Result<()> {
    let has_column: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'mentions_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_column {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN mentions_json TEXT;")?;
    }
    Ok(())
}
