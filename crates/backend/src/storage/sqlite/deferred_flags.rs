use rusqlite::{OptionalExtension, Transaction, params};

use super::SqliteChatStore;
use super::sql::to_json;
use crate::domain::ChatId;
use crate::storage::{Result, StoredChatFlags};

impl SqliteChatStore {
    pub fn save_deferred_chat_flags(&self, chat: &ChatId, flags: &StoredChatFlags) -> Result<()> {
        if flags.is_empty() {
            return Ok(());
        }
        self.with_tx(|tx| {
            let existing: Option<String> = tx
                .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
                .query_row([&chat.0], |row| row.get(0))
                .optional()?;
            let merged = match existing {
                Some(json) => {
                    let mut current: StoredChatFlags = serde_json::from_str(&json)?;
                    current.merge_with(*flags);
                    current
                }
                None => *flags,
            };
            tx.execute(
                "INSERT INTO deferred_chat_flags (chat_id, flags_json) VALUES (?1, ?2)
                 ON CONFLICT (chat_id) DO UPDATE SET flags_json = excluded.flags_json",
                params![&chat.0, to_json(&merged)?],
            )?;
            Ok(())
        })
    }

    pub fn take_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> {
        self.with_tx(|tx| {
            let existing: Option<String> = tx
                .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
                .query_row([&chat.0], |row| row.get(0))
                .optional()?;
            let Some(json) = existing else {
                return Ok(None);
            };
            tx.execute(
                "DELETE FROM deferred_chat_flags WHERE chat_id = ?1",
                [&chat.0],
            )?;
            Ok(Some(serde_json::from_str(&json)?))
        })
    }

    pub fn get_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> {
        let existing: Option<String> = self
            .read_conn()
            .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
            .query_row([&chat.0], |row| row.get(0))
            .optional()?;
        existing
            .map(|json| serde_json::from_str(&json).map_err(Into::into))
            .transpose()
    }

    pub fn upsert_chat_clearing_deferred(&self, chat: &crate::domain::ChatSummary) -> Result<()> {
        self.with_tx(|tx| {
            super::chats::write_chat(tx, chat)?;
            tx.prepare_cached("DELETE FROM deferred_chat_flags WHERE chat_id = ?1")?
                .execute([&chat.id.0])?;
            Ok(())
        })
    }

    pub fn delete_deferred_chat_flags(&self, chat: &ChatId) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM deferred_chat_flags WHERE chat_id = ?1")?
            .execute([&chat.0])?;
        Ok(())
    }
}

pub(super) fn clear_deferred_favorites_in_tx(tx: &Transaction<'_>) -> Result<()> {
    let rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT chat_id, flags_json FROM deferred_chat_flags
             WHERE flags_json LIKE '%\"favorite\"%'",
        )?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let mut update = tx
        .prepare_cached("UPDATE deferred_chat_flags SET flags_json = ?2 WHERE chat_id = ?1")?;
    let mut delete = tx.prepare_cached("DELETE FROM deferred_chat_flags WHERE chat_id = ?1")?;
    for (chat_id, json) in rows {
        let mut flags: StoredChatFlags = serde_json::from_str(&json)?;
        if flags.favorite.take().is_none() {
            continue;
        }
        if flags.is_empty() {
            delete.execute([chat_id])?;
        } else {
            update.execute(params![chat_id, to_json(&flags)?])?;
        }
    }
    Ok(())
}

pub(super) fn merge_deferred_chat_flags(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
) -> Result<()> {
    let from_json: Option<String> = tx
        .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
        .query_row([&from.0], |row| row.get(0))
        .optional()?;
    let Some(from_json) = from_json else {
        return Ok(());
    };
    let from_flags: StoredChatFlags = serde_json::from_str(&from_json)?;
    let into_json: Option<String> = tx
        .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
        .query_row([&into.0], |row| row.get(0))
        .optional()?;
    let mut merged = from_flags;
    if let Some(into_json) = into_json {
        let into_flags: StoredChatFlags = serde_json::from_str(&into_json)?;
        merged.merge_with(into_flags);
    }
    if !merged.is_empty() {
        tx.execute(
            "INSERT INTO deferred_chat_flags (chat_id, flags_json) VALUES (?1, ?2)
             ON CONFLICT (chat_id) DO UPDATE SET flags_json = excluded.flags_json",
            params![&into.0, to_json(&merged)?],
        )?;
    }
    tx.execute(
        "DELETE FROM deferred_chat_flags WHERE chat_id = ?1",
        [&from.0],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::storage::StoredChatFlags;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn get_deferred_is_non_destructive_and_upsert_chat_clearing_deferred_is_atomic() {
        let store = store();
        let cid = c();
        let flags = StoredChatFlags {
            pinned: Some(true),
            archived: Some(true),
            ..Default::default()
        };
        store.save_deferred_chat_flags(&cid, &flags).unwrap();
        assert_eq!(store.get_deferred_chat_flags(&cid).unwrap(), Some(flags));
        assert_eq!(store.get_deferred_chat_flags(&cid).unwrap(), Some(flags));
        let summary = chat("c", 10);
        store.upsert_chat_clearing_deferred(&summary).unwrap();
        assert_eq!(store.get_deferred_chat_flags(&cid).unwrap(), None);
        assert!(store.get_chat(&cid).unwrap().is_some());
    }
}
