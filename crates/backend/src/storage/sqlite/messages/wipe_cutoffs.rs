use rusqlite::{OptionalExtension, Transaction, params};

use super::super::SqliteChatStore;
use super::super::sql::to_json;
use crate::domain::{AppSettings, ChatId};
use crate::storage::Result;

pub(in crate::storage::sqlite) fn get_wipe_state(store: &SqliteChatStore) -> Result<(bool, bool)> {
    Ok(store
        .read_conn()
        .query_row(
            "SELECT wipe_pending, wipe_session FROM account_meta WHERE id = 1",
            [],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?
        .unwrap_or((false, false)))
}

pub(in crate::storage::sqlite) fn set_wipe_pending(
    store: &SqliteChatStore,
    pending: bool,
) -> Result<()> {
    if pending {
        super::super::pending_queues::set_wipe_pending(store, true)?;
    } else {
        store.conn().execute(
            "INSERT INTO account_meta (id, wipe_pending, wipe_session) VALUES (1, 0, 0)
             ON CONFLICT (id) DO UPDATE SET wipe_pending = 0, wipe_session = 0",
            [],
        )?;
    }
    Ok(())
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
