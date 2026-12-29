use rusqlite::{Connection, OptionalExtension, params};

use super::schema::{MARK_END, MARK_START};
use super::sql::{path_text, to_json};
use crate::domain::{
    ChatId, MediaStatus, MessageId, MessageItem, MessageKind, Reaction, ReceiptState,
};
use crate::storage::Result;

pub(super) struct MediaColumns {
    pub(super) local_path: Option<std::path::PathBuf>,
    pub(super) thumbnail_path: Option<std::path::PathBuf>,
    pub(super) status: Option<MediaStatus>,
}

pub(super) fn take_media_columns(kind: &mut MessageKind) -> MediaColumns {
    let Some(media) = kind.media_mut() else {
        return MediaColumns {
            local_path: None,
            thumbnail_path: None,
            status: None,
        };
    };
    MediaColumns {
        local_path: media.local_path.take(),
        thumbnail_path: media.thumbnail_path.take(),
        status: Some(std::mem::take(&mut media.status)),
    }
}

pub(super) fn merge_with_existing(
    conn: &Connection,
    message: &MessageItem,
    media: &MediaColumns,
) -> Result<(ReceiptState, Option<String>, Option<i64>)> {
    let stored: Option<(String, Option<String>, Option<String>, i64)> = conn
        .prepare_cached(
            "SELECT receipt, media_local_path, media_status_json, seq FROM messages
             WHERE chat_id = ?1 AND id = ?2",
        )?
        .query_row([&message.chat_id.0, &message.id.0], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;

    let mut receipt = message.receipt;
    let mut status_json = media.status.as_ref().map(to_json).transpose()?;
    let mut existing_seq = None;
    if let Some((old_receipt, old_path, old_status, old_seq)) = stored {
        existing_seq = Some(old_seq);
        receipt = serde_json::from_str::<ReceiptState>(&old_receipt)?.advance(receipt);
        let old_parsed = old_status
            .as_deref()
            .and_then(|status| serde_json::from_str::<MediaStatus>(status).ok());
        let old_was_downloading = matches!(old_parsed, Some(MediaStatus::Downloading(_)));
        let old_was_deleted = old_parsed.is_some_and(MediaStatus::is_deleted);
        let preserve_old_status = media.status.is_none()
            || (media.local_path.is_none()
                && media.status == Some(MediaStatus::NotDownloaded)
                && old_status.is_some()
                && (old_path.is_some() || old_was_deleted || old_was_downloading));
        if preserve_old_status && old_status.is_some() {
            status_json = old_status;
        }
    }
    Ok((receipt, status_json, existing_seq))
}

pub(super) fn next_message_seq(conn: &Connection) -> Result<i64> {
    let seq: i64 = conn.query_row(
        "INSERT INTO message_seq (id, value) VALUES (1, 1)
         ON CONFLICT(id) DO UPDATE SET value = value + 1
         RETURNING value",
        [],
        |row| row.get(0),
    )?;
    Ok(seq)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteMode {
    Merge,
    Replace,
}

const MERGE_UPSERT: &str = "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name,
         outgoing, kind_json, reply_json, receipt, edited, deleted, starred, media_local_path,
         media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once,
         view_once_opened, kept, ephemeral_expiration, link_preview_json, ephemeral_start, seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
     ON CONFLICT (chat_id, id) DO UPDATE SET
         timestamp = CASE
             WHEN messages.timestamp <= 0 THEN excluded.timestamp
             WHEN excluded.timestamp <= 0 THEN messages.timestamp
             WHEN messages.outgoing = 1 AND messages.kind_json != '\"Unavailable\"' THEN excluded.timestamp
             WHEN excluded.timestamp < messages.timestamp THEN excluded.timestamp
             ELSE messages.timestamp END,
         sender_id = excluded.sender_id,
         sender_name = excluded.sender_name,
         outgoing = excluded.outgoing,
         kind_json = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.kind_json
             WHEN excluded.kind_json = '\"Unavailable\"' THEN messages.kind_json
             WHEN messages.edited = 1 AND excluded.edited = 0 THEN messages.kind_json
             ELSE excluded.kind_json END,
         reply_json = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.reply_json
             ELSE COALESCE(excluded.reply_json, messages.reply_json) END,
         receipt = excluded.receipt,
         edited = MAX(messages.edited, excluded.edited),
         deleted = MAX(messages.deleted, excluded.deleted),
         starred = MAX(messages.starred, excluded.starred),
         media_local_path = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.media_local_path
             ELSE COALESCE(excluded.media_local_path, messages.media_local_path) END,
         media_thumbnail_path = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.media_thumbnail_path
             ELSE COALESCE(excluded.media_thumbnail_path, messages.media_thumbnail_path) END,
         media_status_json = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.media_status_json
             ELSE COALESCE(excluded.media_status_json, messages.media_status_json) END,
         forwarded = MAX(forwarded, excluded.forwarded),
         mentions_json = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.mentions_json
             ELSE COALESCE(excluded.mentions_json, messages.mentions_json) END,
         view_once = MAX(messages.view_once, excluded.view_once),
         view_once_opened = MAX(messages.view_once_opened, excluded.view_once_opened),
         kept = MAX(messages.kept, excluded.kept),
         ephemeral_expiration = MAX(messages.ephemeral_expiration, excluded.ephemeral_expiration),
         link_preview_json = CASE
             WHEN messages.deleted = 1 OR messages.view_once_opened = 1 THEN messages.link_preview_json
             ELSE COALESCE(excluded.link_preview_json, messages.link_preview_json) END,
         ephemeral_start = CASE
             WHEN excluded.ephemeral_start > 0 THEN excluded.ephemeral_start
             ELSE messages.ephemeral_start END
     RETURNING row_id, kind_json, deleted, view_once";

const REPLACE_UPSERT: &str = "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name,
         outgoing, kind_json, reply_json, receipt, edited, deleted, starred, media_local_path,
         media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once,
         view_once_opened, kept, ephemeral_expiration, link_preview_json, ephemeral_start, seq)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
     ON CONFLICT (chat_id, id) DO UPDATE SET
         timestamp = excluded.timestamp,
         sender_id = excluded.sender_id,
         sender_name = excluded.sender_name,
         outgoing = excluded.outgoing,
         kind_json = excluded.kind_json,
         reply_json = excluded.reply_json,
         receipt = excluded.receipt,
         edited = excluded.edited,
         deleted = excluded.deleted,
         starred = excluded.starred,
         media_local_path = COALESCE(excluded.media_local_path, media_local_path),
         media_thumbnail_path = COALESCE(excluded.media_thumbnail_path, media_thumbnail_path),
         media_status_json = COALESCE(excluded.media_status_json, messages.media_status_json),
         forwarded = MAX(forwarded, excluded.forwarded),
         mentions_json = excluded.mentions_json,
         view_once = excluded.view_once,
         view_once_opened = excluded.view_once_opened,
         kept = excluded.kept,
         ephemeral_expiration = excluded.ephemeral_expiration,
         link_preview_json = excluded.link_preview_json,
         ephemeral_start = excluded.ephemeral_start
     RETURNING row_id, kind_json, deleted, view_once";

pub(super) fn write_message(conn: &Connection, message: &MessageItem) -> Result<()> {
    write_message_as(conn, message, WriteMode::Merge)
}

pub(super) fn write_message_as(
    conn: &Connection,
    message: &MessageItem,
    mode: WriteMode,
) -> Result<()> {
    let mut kind = message.kind.clone();
    let media = take_media_columns(&mut kind);
    let (receipt, status_json, existing_seq) = merge_with_existing(conn, message, &media)?;
    let seq = match existing_seq {
        Some(seq) => seq,
        None => next_message_seq(conn)?,
    };
    let sql = match mode {
        WriteMode::Merge => MERGE_UPSERT,
        WriteMode::Replace => REPLACE_UPSERT,
    };

    let kind_json = to_json(&kind)?;
    let (row_id, stored_kind, stored_deleted, stored_view_once): (i64, String, bool, bool) =
        conn.prepare_cached(sql)?.query_row(
            params![
                message.chat_id.0,
                message.id.0,
                message.timestamp,
                message.sender_id.0,
                message.sender_name,
                message.outgoing,
                &kind_json,
                message.reply_to.as_ref().map(to_json).transpose()?,
                to_json(&receipt)?,
                message.edited,
                message.deleted,
                message.starred,
                path_text(media.local_path.as_deref())?,
                path_text(media.thumbnail_path.as_deref())?,
                status_json,
                message.forwarded,
                (!message.mentions.is_empty())
                    .then(|| to_json(&message.mentions))
                    .transpose()?,
                message.view_once,
                message.view_once_opened,
                message.kept,
                message.ephemeral_expiration,
                message.link_preview.as_ref().map(to_json).transpose()?,
                message.ephemeral_start,
                seq,
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;

    if mode == WriteMode::Replace {
        conn.prepare_cached(
            "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
        )?
        .execute([&message.chat_id.0, &message.id.0])?;
    }
    for reaction in &message.reactions {
        if reaction.emoji.is_empty() {
            conn.prepare_cached(
                "DELETE FROM message_reactions
                 WHERE chat_id = ?1 AND message_id = ?2 AND sender_id = ?3",
            )?
            .execute([&message.chat_id.0, &message.id.0, &reaction.sender_id.0])?;
        } else {
            write_reaction(conn, &message.chat_id, &message.id, reaction)?;
        }
    }

    if stored_kind == kind_json {
        reindex(
            conn,
            row_id,
            &message.chat_id,
            &message.id,
            &kind,
            stored_deleted,
            stored_view_once,
        )
    } else {
        let indexed_kind: MessageKind = serde_json::from_str(&stored_kind)?;
        reindex(
            conn,
            row_id,
            &message.chat_id,
            &message.id,
            &indexed_kind,
            stored_deleted,
            stored_view_once,
        )
    }
}

pub(super) fn write_reaction(
    conn: &Connection,
    chat: &ChatId,
    id: &MessageId,
    reaction: &Reaction,
) -> Result<()> {
    write_reaction_at(conn, chat, id, reaction, 0)
}

pub(super) fn write_reaction_at(
    conn: &Connection,
    chat: &ChatId,
    id: &MessageId,
    reaction: &Reaction,
    timestamp: i64,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO message_reactions
             (chat_id, message_id, sender_id, emoji, sender_name, timestamp)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (chat_id, message_id, sender_id)
         DO UPDATE SET
             emoji = excluded.emoji,
             sender_name = excluded.sender_name,
             timestamp = CASE
                 WHEN excluded.timestamp > 0 THEN excluded.timestamp
                 ELSE message_reactions.timestamp
             END",
    )?
    .execute(params![
        chat.0,
        id.0,
        reaction.sender_id.0,
        reaction.emoji,
        reaction.sender_name,
        timestamp,
    ])?;
    Ok(())
}

pub(super) fn reindex(
    conn: &Connection,
    row_id: i64,
    chat: &ChatId,
    id: &MessageId,
    kind: &MessageKind,
    deleted: bool,
    view_once: bool,
) -> Result<()> {
    conn.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?
        .execute([row_id])?;
    if let Some(text) = kind.searchable_text().filter(|_| !deleted && !view_once) {
        conn.prepare_cached(
            "INSERT INTO messages_fts (rowid, chat_id, message_id, body) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![
            row_id,
            chat.0,
            id.0,
            text.replace([MARK_START, MARK_END], " ")
        ])?;
    }
    Ok(())
}

pub(super) fn apply_body_edit(kind: &mut MessageKind, body: &str) -> bool {
    match kind {
        MessageKind::Text(text) => {
            body.clone_into(text);
            true
        }
        MessageKind::Image { caption, .. }
        | MessageKind::Video { caption, .. }
        | MessageKind::Document { caption, .. } => {
            *caption = (!body.is_empty()).then(|| body.to_owned());
            true
        }
        MessageKind::Audio { .. }
        | MessageKind::Sticker { .. }
        | MessageKind::Poll { .. }
        | MessageKind::Event { .. }
        | MessageKind::Location { .. }
        | MessageKind::ContactCard { .. }
        | MessageKind::GroupInvite { .. }
        | MessageKind::System(_)
        | MessageKind::Unavailable
        | MessageKind::Unsupported
        | MessageKind::Call { .. }
        | MessageKind::Interactive { .. }
        | MessageKind::Product(_)
        | MessageKind::Order(_) => false,
    }
}
