use rusqlite::{OptionalExtension, params};

use super::SqliteChatStore;
use super::sql::to_json;
use crate::domain::{ChatId, ChatTheme, ChatThemeEntry};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn set_chat_theme(&self, chat: &ChatId, theme: &ChatTheme) -> Result<bool> {
        if theme.is_empty() {
            return Ok(false);
        }
        let existing: Option<i64> = self
            .conn()
            .prepare_cached("SELECT updated_ms FROM chat_themes WHERE chat_id = ?1")?
            .query_row([&chat.0], |row| row.get(0))
            .optional()?;
        if existing.is_some_and(|updated| theme.timestamp_ms < updated) {
            return Ok(false);
        }
        self.conn()
            .prepare_cached(
                "INSERT INTO chat_themes (chat_id, theme_json, updated_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     theme_json = excluded.theme_json,
                     updated_ms = excluded.updated_ms",
            )?
            .execute(params![&chat.0, to_json(theme)?, theme.timestamp_ms])?;
        Ok(true)
    }

    pub fn clear_chat_theme(&self, chat: &ChatId, timestamp_ms: i64) -> Result<bool> {
        let existing: Option<i64> = self
            .conn()
            .prepare_cached("SELECT updated_ms FROM chat_themes WHERE chat_id = ?1")?
            .query_row([&chat.0], |row| row.get(0))
            .optional()?;
        let Some(existing) = existing else {
            return Ok(false);
        };
        if timestamp_ms < existing {
            return Ok(false);
        }
        let changed = self
            .conn()
            .prepare_cached("DELETE FROM chat_themes WHERE chat_id = ?1")?
            .execute([&chat.0])?;
        Ok(changed > 0)
    }

    pub fn get_chat_theme(&self, chat: &ChatId) -> Result<Option<ChatTheme>> {
        let conn = self.read_conn();
        let stored: Option<String> = conn
            .prepare_cached("SELECT theme_json FROM chat_themes WHERE chat_id = ?1")?
            .query_row([&chat.0], |row| row.get(0))
            .optional()?;
        stored
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(Into::into)
    }

    pub fn list_chat_themes(&self) -> Result<Vec<ChatThemeEntry>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT chat_id, theme_json FROM chat_themes ORDER BY updated_ms DESC, chat_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (chat_id, json) = row?;
            let theme: ChatTheme = serde_json::from_str(&json)?;
            if !theme.is_empty() {
                out.push(ChatThemeEntry {
                    chat_id: ChatId::new(chat_id),
                    theme,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn chat_theme_orders_by_timestamp_and_clears() {
        let store = store();
        let chat = ChatId::new("c");
        let newer = ChatTheme {
            color_scheme_id: Some("Emerald".into()),
            background_light_argb: Some(0xFFE6F6EC),
            background_dark_argb: Some(0xFF0F2A1C),
            doodle_enabled: false,
            stock_image_id: None,
            timestamp_ms: 200,
        };
        assert!(store.set_chat_theme(&chat, &newer).unwrap());
        let older = ChatTheme {
            timestamp_ms: 100,
            color_scheme_id: Some("Old".into()),
            ..newer.clone()
        };
        assert!(!store.set_chat_theme(&chat, &older).unwrap());
        assert_eq!(store.get_chat_theme(&chat).unwrap(), Some(newer.clone()));
        assert!(!store.clear_chat_theme(&chat, 150).unwrap());
        assert_eq!(store.list_chat_themes().unwrap().len(), 1);
        assert!(store.clear_chat_theme(&chat, 200).unwrap());
        assert!(store.get_chat_theme(&chat).unwrap().is_none());
        let empty = ChatTheme {
            color_scheme_id: None,
            background_light_argb: None,
            background_dark_argb: None,
            doodle_enabled: false,
            stock_image_id: None,
            timestamp_ms: 300,
        };
        assert!(!store.set_chat_theme(&chat, &empty).unwrap());
    }
}
