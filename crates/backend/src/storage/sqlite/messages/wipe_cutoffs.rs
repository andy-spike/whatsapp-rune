use rusqlite::{OptionalExtension, Transaction, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField, RECURSION_LIMIT};

use super::super::SqliteChatStore;
use super::super::sql::to_json;
use crate::domain::{AppSettings, ChatId, MessageId, MessageKind, QuotedMessage};
use crate::storage::{Result, WipeFlags};

pub(in crate::storage::sqlite) fn get_wipe_state(store: &SqliteChatStore) -> Result<(bool, bool)> {
    let flags = get_wipe_flags(store)?;
    Ok((flags.wipe_media, flags.wipe_session))
}

pub(in crate::storage::sqlite) fn begin_logout_wipe(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 1, 1, 1)
         ON CONFLICT (id) DO UPDATE SET wipe_db = 1, wipe_session = 1, wipe_pending = 1",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn get_wipe_flags(store: &SqliteChatStore) -> Result<WipeFlags> {
    Ok(store
        .read_conn()
        .query_row(
            "SELECT wipe_db, wipe_session, wipe_pending FROM account_meta WHERE id = 1",
            [],
            |row| {
                Ok(WipeFlags {
                    wipe_db: row.get::<_, bool>(0)?,
                    wipe_session: row.get::<_, bool>(1)?,
                    wipe_media: row.get::<_, bool>(2)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(in crate::storage::sqlite) fn clear_wipe_session(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_session) VALUES (1, 0)
         ON CONFLICT (id) DO UPDATE SET wipe_session = 0",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn clear_wipe_media(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_pending) VALUES (1, 0)
         ON CONFLICT (id) DO UPDATE SET wipe_pending = 0",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn set_wipe_pending(
    store: &SqliteChatStore,
    pending: bool,
) -> Result<()> {
    if pending {
        super::super::pending_queues::set_wipe_pending(store, true)?;
    } else {
        store.conn().execute(
            "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 0, 0, 0)
             ON CONFLICT (id) DO UPDATE SET wipe_db = 0, wipe_session = 0, wipe_pending = 0",
            [],
        )?;
    }
    Ok(())
}

pub(in crate::storage::sqlite) fn view_once_stub_preview(kind_json: &str) -> &'static str {
    match serde_json::from_str::<MessageKind>(kind_json) {
        Ok(MessageKind::Image { .. }) => "Photo",
        Ok(MessageKind::Video { .. }) => "Video",
        Ok(MessageKind::Audio { .. }) => "Voice message",
        _ => "View once message",
    }
}

fn has_draft_reply_json(tx: &Transaction<'_>) -> Result<bool> {
    let has_table: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'drafts')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(false);
    }
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name = 'reply_json')",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) enum RawQuoteScrub {
    Unchanged,
    Scrubbed(Vec<u8>),
    Undecodable,
}

fn clear_quoted_message(msg: &mut wa::Message, depth: u32) -> bool {
    if depth >= RECURSION_LIMIT {
        return false;
    }
    let mut changed = false;
    macro_rules! clear_ctx {
        ($($field:ident),+ $(,)?) => {
            $(
                if let Some(inner) = msg.$field.as_option_mut()
                    && let Some(ctx) = inner.context_info.as_option_mut()
                    && ctx.quoted_message.is_set()
                {
                    ctx.quoted_message = MessageField::none();
                    changed = true;
                }
            )+
        };
    }
    clear_ctx!(
        extended_text_message,
        image_message,
        video_message,
        ptv_message,
        audio_message,
        document_message,
        sticker_message,
        location_message,
        live_location_message,
        contact_message,
        contacts_array_message,
        buttons_message,
        buttons_response_message,
        list_message,
        list_response_message,
        template_message,
        template_button_reply_message,
        interactive_message,
        interactive_response_message,
        poll_creation_message,
        poll_creation_message_v2,
        poll_creation_message_v3,
        product_message,
        order_message,
        group_invite_message,
        event_message,
        sticker_pack_message,
        newsletter_admin_invite_message,
        poll_creation_message_v5,
        poll_creation_message_v6,
        call,
        request_phone_number_message,
        message_history_bundle,
        album_message,
        poll_result_snapshot_message,
        rich_response_message,
        message_history_notice,
        newsletter_follower_invite_message_v2,
        poll_result_snapshot_message_v3,
        event_invite_message,
        split_payment_message,
        music_message,
        instant_image_message,
        request_location_message,
        instant_video_message,
        payment_details_message,
    );
    macro_rules! recurse_wrapper {
        ($($wrapper:ident),+ $(,)?) => {
            $(
                if let Some(wrapper) = msg.$wrapper.as_option_mut()
                    && let Some(inner) = wrapper.message.as_option_mut()
                {
                    changed |= clear_quoted_message(inner, depth + 1);
                }
            )+
        };
    }
    recurse_wrapper!(
        ephemeral_message,
        view_once_message,
        view_once_message_v2,
        view_once_message_v2_extension,
        device_sent_message,
        document_with_caption_message,
        edited_message,
        group_mentioned_message,
        bot_invoke_message,
        lottie_sticker_message,
        event_cover_image,
        status_mention_message,
        poll_creation_option_image_message,
        associated_child_message,
        group_status_mention_message,
        poll_creation_message_v4,
        status_add_yours,
        group_status_message,
        limit_sharing_message,
        bot_task_message,
        question_message,
        group_status_message_v2,
        bot_forwarded_message,
        question_reply_message,
        newsletter_admin_profile_message,
        newsletter_admin_profile_message_v2,
        spoiler_message,
        newsletter_admin_profile_status_message,
        bot_platform_registration_success_message,
        newsletter_scheduled_message,
        acp2_setting_message,
        audio_sticker_message,
        bot_group_participant_message,
        comment_message,
    );
    if let Some(payment) = msg.send_payment_message.as_option_mut()
        && let Some(note) = payment.note_message.as_option_mut()
    {
        changed |= clear_quoted_message(note, depth + 1);
    }
    if let Some(payment) = msg.request_payment_message.as_option_mut()
        && let Some(note) = payment.note_message.as_option_mut()
    {
        changed |= clear_quoted_message(note, depth + 1);
    }
    if let Some(proto) = msg.protocol_message.as_option_mut()
        && let Some(inner) = proto.edited_message.as_option_mut()
    {
        changed |= clear_quoted_message(inner, depth + 1);
    }
    changed
}

pub(crate) fn scrub_quoted_message_from_raw_proto(raw: &[u8]) -> RawQuoteScrub {
    let Ok(mut msg) = <wa::Message as ProtoMessage>::decode_from_slice(raw) else {
        return RawQuoteScrub::Undecodable;
    };
    if clear_quoted_message(&mut msg, 0) {
        RawQuoteScrub::Scrubbed(msg.encode_to_vec())
    } else {
        RawQuoteScrub::Unchanged
    }
}

pub(crate) fn strip_quoted_message_from_raw_proto(raw: &[u8]) -> Option<Vec<u8>> {
    match scrub_quoted_message_from_raw_proto(raw) {
        RawQuoteScrub::Scrubbed(bytes) => Some(bytes),
        RawQuoteScrub::Unchanged | RawQuoteScrub::Undecodable => None,
    }
}

fn conn_has_table(conn: &rusqlite::Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn conn_has_column(conn: &rusqlite::Connection, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(conn.query_row(&sql, [column], |row| row.get(0))?)
}

pub(in crate::storage::sqlite) fn scrub_all_raw_proto_quotes_in_tx(
    conn: &rusqlite::Connection,
    skip_pending_outgoing: bool,
) -> Result<usize> {
    if !conn_has_table(conn, "messages")? || !conn_has_column(conn, "messages", "raw_proto")? {
        return Ok(0);
    }
    let select_sql = if skip_pending_outgoing && conn_has_column(conn, "messages", "outgoing")? {
        if conn_has_column(conn, "messages", "receipt")? {
            "SELECT rowid, raw_proto FROM messages
             WHERE raw_proto IS NOT NULL
               AND (outgoing = 0 OR COALESCE(receipt, '') != '\"Pending\"')"
        } else {
            "SELECT rowid, raw_proto FROM messages
             WHERE raw_proto IS NOT NULL AND outgoing = 0"
        }
    } else {
        "SELECT rowid, raw_proto FROM messages WHERE raw_proto IS NOT NULL"
    };
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = conn.prepare(select_sql)?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let mut update = conn.prepare("UPDATE messages SET raw_proto = ?2 WHERE rowid = ?1")?;
    let mut scrubbed_count = 0usize;
    for (row_id, raw_proto) in rows {
        match scrub_quoted_message_from_raw_proto(&raw_proto) {
            RawQuoteScrub::Unchanged => {}
            RawQuoteScrub::Scrubbed(bytes) => {
                update.execute(params![row_id, bytes])?;
                scrubbed_count += 1;
            }
            RawQuoteScrub::Undecodable => {
                update.execute(params![row_id, Option::<Vec<u8>>::None])?;
                scrubbed_count += 1;
            }
        }
    }
    Ok(scrubbed_count)
}

type ReplyRedactRow = (i64, String, String, String, Option<Vec<u8>>);

fn apply_message_quote_redactions_in_tx(
    tx: &Transaction<'_>,
    rows: Vec<ReplyRedactRow>,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let mut redacted = Vec::new();
    if rows.is_empty() {
        return Ok(redacted);
    }
    let mut update_reply =
        tx.prepare_cached("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1")?;
    let mut update_raw =
        tx.prepare_cached("UPDATE messages SET raw_proto = ?2 WHERE row_id = ?1")?;
    for (row_id, row_chat_id, row_msg_id, reply_json, raw_proto) in rows {
        if let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json)
            && (quote.preview != stub_preview || quote.thumbnail_path.is_some())
        {
            quote.preview = stub_preview.to_owned();
            quote.thumbnail_path = None;
            update_reply.execute(params![row_id, serde_json::to_string(&quote)?])?;
            redacted.push((ChatId::new(row_chat_id), MessageId::new(row_msg_id)));
        }
        if let Some(bytes) = raw_proto {
            match scrub_quoted_message_from_raw_proto(&bytes) {
                RawQuoteScrub::Unchanged => {}
                RawQuoteScrub::Scrubbed(scrubbed) => {
                    update_raw.execute(params![row_id, scrubbed])?;
                }
                RawQuoteScrub::Undecodable => {
                    update_raw.execute(params![row_id, Option::<Vec<u8>>::None])?;
                }
            }
        }
    }
    Ok(redacted)
}

fn apply_draft_quote_redactions_in_tx(
    tx: &Transaction<'_>,
    draft_rows: Vec<(String, String)>,
    stub_preview: &str,
) -> Result<()> {
    if draft_rows.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")?;
    for (draft_chat_id, reply_json) in draft_rows {
        let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json) else {
            continue;
        };
        if quote.preview == stub_preview && quote.thumbnail_path.is_none() {
            continue;
        }
        quote.preview = stub_preview.to_owned();
        quote.thumbnail_path = None;
        stmt.execute(params![draft_chat_id, serde_json::to_string(&quote)?])?;
    }
    Ok(())
}

pub(in crate::storage::sqlite) fn redact_replies_and_drafts_in_tx(
    tx: &Transaction<'_>,
    chat_id: &str,
    target_id: &str,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let has_raw_proto: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'raw_proto')",
        [],
        |row| row.get(0),
    )?;
    let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
    let select_sql = format!(
        "SELECT row_id, chat_id, id, reply_json, {raw_col} FROM messages
         WHERE reply_json IS NOT NULL
           AND json_extract(reply_json, '$.message_id') = ?2
           AND (
               (chat_id = ?1 AND json_extract(reply_json, '$.remote_jid') IS NULL)
               OR json_extract(reply_json, '$.remote_jid') = ?1
           )"
    );
    let rows: Vec<ReplyRedactRow> = {
        let mut stmt = tx.prepare_cached(&select_sql)?;
        let mapped = stmt.query_map([chat_id, target_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let redacted = apply_message_quote_redactions_in_tx(tx, rows, stub_preview)?;
    if has_draft_reply_json(tx)? {
        let draft_rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT chat_id, reply_json FROM drafts
                 WHERE reply_json IS NOT NULL
                   AND json_extract(reply_json, '$.message_id') = ?2
                   AND (
                       (chat_id = ?1 AND json_extract(reply_json, '$.remote_jid') IS NULL)
                       OR json_extract(reply_json, '$.remote_jid') = ?1
                   )",
            )?;
            let mapped = stmt.query_map([chat_id, target_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        apply_draft_quote_redactions_in_tx(tx, draft_rows, stub_preview)?;
    }
    Ok(redacted)
}

pub(in crate::storage::sqlite) fn redact_cross_chat_replies_for_chat_in_tx(
    tx: &Transaction<'_>,
    deleted_chat_id: &str,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let has_raw_proto: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'raw_proto')",
        [],
        |row| row.get(0),
    )?;
    let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
    let select_sql = format!(
        "SELECT row_id, chat_id, id, reply_json, {raw_col} FROM messages
         WHERE reply_json IS NOT NULL
           AND json_extract(reply_json, '$.remote_jid') = ?1
           AND chat_id != ?1"
    );
    let rows: Vec<ReplyRedactRow> = {
        let mut stmt = tx.prepare_cached(&select_sql)?;
        let mapped = stmt.query_map([deleted_chat_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let redacted = apply_message_quote_redactions_in_tx(tx, rows, stub_preview)?;
    if has_draft_reply_json(tx)? {
        let draft_rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT chat_id, reply_json FROM drafts
                 WHERE reply_json IS NOT NULL
                   AND json_extract(reply_json, '$.remote_jid') = ?1",
            )?;
            let mapped = stmt.query_map([deleted_chat_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        apply_draft_quote_redactions_in_tx(tx, draft_rows, stub_preview)?;
    }
    Ok(redacted)
}

pub(in crate::storage::sqlite) fn redact_replies_to_view_once_in_tx(
    tx: &Transaction<'_>,
    chat_id: &str,
    target_id: &str,
    stub_preview: &str,
) -> Result<usize> {
    Ok(redact_replies_and_drafts_in_tx(tx, chat_id, target_id, stub_preview)?.len())
}

pub(in crate::storage::sqlite) fn sanitize_settings_in_tx(tx: &Transaction<'_>) -> Result<()> {
    let raw: Option<String> = tx
        .query_row("SELECT json FROM settings WHERE id = 1", [], |row| row.get(0))
        .optional()?;
    let mut settings = raw
        .as_deref()
        .and_then(|json| serde_json::from_str::<AppSettings>(json).ok())
        .unwrap_or_default();
    settings.reset_account_scoped();
    tx.execute(
        "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
        [to_json(&settings)?],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn get_chat_history_cutoff(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<Option<(i64, i64)>> {
    Ok(store
        .read_conn()
        .prepare_cached(
            "SELECT cleared_before, deleted_at FROM chat_history_cutoffs WHERE chat_id = ?1",
        )?
        .query_row([&chat.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(in crate::storage::sqlite) fn set_chat_cleared_before(
    store: &SqliteChatStore,
    chat: &ChatId,
    ts: i64,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
             VALUES (?1, ?2, 0)
             ON CONFLICT (chat_id) DO UPDATE SET
                 cleared_before = MAX(chat_history_cutoffs.cleared_before, excluded.cleared_before)",
        )?
        .execute(params![&chat.0, ts])?;
    Ok(())
}

pub(in crate::storage::sqlite) fn set_chat_deleted_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    ts: i64,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
             VALUES (?1, 0, ?2)
             ON CONFLICT (chat_id) DO UPDATE SET
                 deleted_at = MAX(chat_history_cutoffs.deleted_at, excluded.deleted_at)",
        )?
        .execute(params![&chat.0, ts])?;
    Ok(())
}

pub(in crate::storage::sqlite) fn is_message_deleted_tombstone(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<bool> {
    Ok(store
        .read_conn()
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM deleted_message_tombstones WHERE chat_id = ?1 AND message_id = ?2)",
        )?
        .query_row([&chat.0, &id.0], |row| row.get(0))?)
}

pub(in crate::storage::sqlite) fn strip_raw_message_quote(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<bool> {
    store.with_tx(|tx| {
        let raw: Option<Vec<u8>> = tx
            .prepare_cached(
                "SELECT raw_proto FROM messages
                 WHERE chat_id = ?1 AND id = ?2 AND raw_proto IS NOT NULL",
            )?
            .query_row([&chat.0, &id.0], |row| row.get(0))
            .optional()?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        match scrub_quoted_message_from_raw_proto(&raw) {
            RawQuoteScrub::Unchanged => Ok(false),
            RawQuoteScrub::Scrubbed(bytes) => {
                tx.prepare_cached("UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2")?
                    .execute(params![&chat.0, &id.0, bytes])?;
                Ok(true)
            }
            RawQuoteScrub::Undecodable => {
                tx.prepare_cached("UPDATE messages SET raw_proto = NULL WHERE chat_id = ?1 AND id = ?2")?
                    .execute(params![&chat.0, &id.0])?;
                Ok(true)
            }
        }
    })
}

pub(in crate::storage::sqlite) fn list_deleted_tombstones(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<std::collections::HashSet<MessageId>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT message_id FROM deleted_message_tombstones WHERE chat_id = ?1",
    )?;
    let rows = stmt.query_map([&chat.0], |row| Ok(MessageId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
