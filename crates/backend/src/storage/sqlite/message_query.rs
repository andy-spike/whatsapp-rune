use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::expiry::not_expired_sql;
use super::schema::MESSAGE_COLUMNS;
use super::sql::{from_json_opt, query_rows, sql_limit};
use crate::domain::{ChatId, MessageCursor, MessageId, MessageItem, MessageKind, Reaction, UserId};
use crate::storage::Result;

pub(super) fn message_from_row(row: &Row<'_>) -> Result<MessageItem> {
    let raw_kind: String = row.get(6)?;
    let mut kind: MessageKind = serde_json::from_str(&raw_kind).unwrap_or_else(|_| {
        tracing::warn!("falling back to unsupported kind for undecodable stored message");
        MessageKind::Unsupported
    });
    if let Some(media) = kind.media_mut() {
        media.local_path = row.get::<_, Option<String>>(12)?.map(Into::into);
        media.thumbnail_path = row.get::<_, Option<String>>(13)?.map(Into::into);
        media.status = from_json_opt(row.get(14)?)?.unwrap_or_default();
    }
    Ok(MessageItem {
        chat_id: ChatId(row.get(0)?),
        id: MessageId(row.get(1)?),
        timestamp: row.get(2)?,
        seq: row.get(22)?,
        sender_id: UserId(row.get(3)?),
        sender_name: row.get(4)?,
        outgoing: row.get(5)?,
        kind,
        reply_to: from_json_opt(row.get(7)?)?,
        reactions: Vec::new(),
        receipt: serde_json::from_str(&row.get::<_, String>(8)?)?,
        edited: row.get(9)?,
        deleted: row.get(10)?,
        starred: row.get(11)?,
        forwarded: row.get(15)?,
        mentions: from_json_opt(row.get(16)?)?.unwrap_or_default(),
        view_once: row.get(17)?,
        view_once_opened: row.get(18)?,
        kept: row.get(19)?,
        ephemeral_expiration: row.get(20)?,
        link_preview: from_json_opt(row.get(21)?)?,
        label_ids: Vec::new(),
        ephemeral_start: 0,
    })
}

pub(super) fn query_messages(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<MessageItem>> {
    query_messages_timeline(conn, sql, params)
}

pub(super) fn query_messages_timeline(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<MessageItem>> {
    let mut messages = query_rows(conn, sql, params, message_from_row)?;
    hydrate_ephemeral_start(conn, &mut messages)?;
    attach_reactions(conn, &mut messages)?;
    super::labels::attach_message_labels(conn, &mut messages)?;
    Ok(messages)
}

pub(super) fn hydrate_ephemeral_start(
    conn: &Connection,
    messages: &mut [MessageItem],
) -> Result<()> {
    let mut stmt = None;
    for message in messages
        .iter_mut()
        .filter(|message| message.ephemeral_expiration > 0)
    {
        if stmt.is_none() {
            stmt = Some(conn.prepare_cached(
                "SELECT ephemeral_start FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?);
        }
        let start: Option<i64> = stmt
            .as_mut()
            .expect("prepared above")
            .query_row([&message.chat_id.0, &message.id.0], |row| row.get(0))
            .optional()?;
        message.ephemeral_start = start.unwrap_or(0);
    }
    Ok(())
}

pub(super) fn attach_reactions(conn: &Connection, messages: &mut [MessageItem]) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    if messages.len() == 1 {
        let message = &mut messages[0];
        let mut stmt = conn.prepare_cached(
            "SELECT emoji, sender_id, sender_name FROM message_reactions
             WHERE chat_id = ?1 AND message_id = ?2 AND emoji != '' ORDER BY rowid",
        )?;
        message.reactions = stmt
            .query_map([&message.chat_id.0, &message.id.0], |row| {
                Ok(Reaction {
                    emoji: row.get(0)?,
                    sender_id: UserId(row.get(1)?),
                    sender_name: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        return Ok(());
    }
    let mut by_chat: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        by_chat
            .entry(message.chat_id.0.clone())
            .or_default()
            .push(index);
    }
    for (chat_id, indices) in by_chat {
        for chunk in indices.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT message_id, emoji, sender_id, sender_name FROM message_reactions
                 WHERE chat_id = ? AND message_id IN ({placeholders}) AND emoji != '' ORDER BY rowid"
            );
            let mut lookup: HashMap<&str, usize> = HashMap::with_capacity(chunk.len());
            for &index in chunk {
                lookup.insert(messages[index].id.0.as_str(), index);
            }
            let mut collected: Vec<(usize, Reaction)> = Vec::new();
            {
                let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
                params_vec.push(&chat_id);
                for &index in chunk {
                    params_vec.push(&messages[index].id.0);
                }
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(rusqlite::params_from_iter(params_vec))?;
                while let Some(row) = rows.next()? {
                    let message_id: String = row.get(0)?;
                    if let Some(&index) = lookup.get(message_id.as_str()) {
                        collected.push((
                            index,
                            Reaction {
                                emoji: row.get(1)?,
                                sender_id: UserId(row.get(2)?),
                                sender_name: row.get(3)?,
                            },
                        ));
                    }
                }
            }
            drop(lookup);
            for (index, reaction) in collected {
                messages[index].reactions.push(reaction);
            }
        }
    }
    Ok(())
}

pub(super) fn update_message_timestamp_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    timestamp: i64,
) -> Result<bool> {
    let mut clamped = timestamp;
    {
        let mut stmt = tx.prepare_cached(
            "SELECT timestamp, reply_json FROM messages
             WHERE chat_id = ?1 AND reply_json IS NOT NULL AND instr(reply_json, ?2) > 0",
        )?;
        let mut rows = stmt.query([&chat.0, &id.0])?;
        while let Some(row) = rows.next()? {
            let reply_ts: i64 = row.get(0)?;
            let reply_json: String = row.get(1)?;
            if let Ok(quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
                && quote.message_id == *id
            {
                clamped = clamped.min(reply_ts.saturating_sub(1).max(1));
            }
        }
    }
    let updated = tx.execute(
        "UPDATE messages SET timestamp = ?3 WHERE chat_id = ?1 AND id = ?2",
        params![&chat.0, &id.0, clamped],
    )?;
    Ok(updated > 0)
}

pub(super) fn mark_deleted_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
) -> Result<bool> {
    let row_id: Option<i64> = tx
        .prepare_cached(
            "UPDATE messages SET deleted = 1 WHERE chat_id = ?1 AND id = ?2 RETURNING row_id",
        )?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?;
    if let Some(row_id) = row_id {
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
    }
    Ok(row_id.is_some())
}

pub(super) fn read_message(
    conn: &Connection,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<MessageItem>> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 AND id = ?2");
    Ok(query_messages(conn, &sql, [&chat.0, &id.0])?.pop())
}

const DISAPPEARING_QUOTE_STUB: &str = "Disappearing message";

fn is_redacted_disappearing_quote(quote: &crate::domain::QuotedMessage) -> bool {
    quote.preview == DISAPPEARING_QUOTE_STUB && quote.thumbnail_path.is_none()
}

pub(super) fn is_quote_target_expired(
    conn: &Connection,
    target_chat: &ChatId,
    target_id: &MessageId,
    now: i64,
) -> Result<bool> {
    super::expiry::is_message_expired_conn(conn, target_chat, target_id, now)
}

pub(super) fn hide_expired_quotes(
    conn: &Connection,
    messages: &mut [MessageItem],
    now: i64,
) -> Result<()> {
    for message in messages.iter_mut() {
        let Some(quote) = message.reply_to.as_ref() else {
            continue;
        };
        if is_redacted_disappearing_quote(quote) {
            continue;
        }
        let target_chat = quote.remote_jid.as_ref().unwrap_or(&message.chat_id);
        if is_quote_target_expired(conn, target_chat, &quote.message_id, now)? {
            message.reply_to = None;
        }
    }
    Ok(())
}

pub(super) fn hide_expired_draft_quote(
    conn: &Connection,
    chat_id: &ChatId,
    draft: &mut crate::domain::ChatDraft,
    now: i64,
) -> Result<()> {
    let Some(quote) = draft.reply.as_ref() else {
        return Ok(());
    };
    if is_redacted_disappearing_quote(quote) {
        return Ok(());
    }
    let target_chat = quote.remote_jid.as_ref().unwrap_or(chat_id);
    if is_quote_target_expired(conn, target_chat, &quote.message_id, now)? {
        draft.reply = None;
    }
    Ok(())
}

pub(super) fn read_message_at(
    conn: &Connection,
    now: i64,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<MessageItem>> {
    let filter = not_expired_sql("", now);
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages
         WHERE chat_id = ?1 AND id = ?2 AND {filter}"
    );
    let mut messages = query_messages(conn, &sql, [&chat.0, &id.0])?;
    hide_expired_quotes(conn, &mut messages, now)?;
    Ok(messages.pop())
}

pub(super) fn older_than(
    conn: &Connection,
    now: i64,
    chat: &ChatId,
    before: Option<&MessageCursor>,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    let filter = not_expired_sql("", now);
    let mut page = match before {
        Some(cursor) => query_messages_timeline(
            conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE chat_id = ?1 AND (timestamp, seq, id) < (?2, ?3, ?4) AND {filter}
                 ORDER BY timestamp DESC, seq DESC, id DESC LIMIT ?5"
            ),
            params![
                chat.0,
                cursor.timestamp,
                cursor.seq,
                cursor.id.0,
                sql_limit(limit)
            ],
        )?,
        None => query_messages_timeline(
            conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 AND {filter}
                 ORDER BY timestamp DESC, seq DESC, id DESC LIMIT ?2"
            ),
            params![chat.0, sql_limit(limit)],
        )?,
    };
    hide_expired_quotes(conn, &mut page, now)?;
    page.reverse();
    Ok(page)
}
