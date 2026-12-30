use rusqlite::{OptionalExtension, params};

use super::SqliteChatStore;
use crate::domain::{ChatId, MessageId, ScheduledMessageItem, ScheduledState};
use crate::storage::Result;

fn state_text(state: ScheduledState) -> &'static str {
    match state {
        ScheduledState::Publishing => "publishing",
        ScheduledState::Scheduled => "scheduled",
        ScheduledState::Unconfirmed => "unconfirmed",
        ScheduledState::Rejected => "rejected",
    }
}

fn state_from_text(text: &str) -> ScheduledState {
    match text {
        "publishing" => ScheduledState::Publishing,
        "unconfirmed" => ScheduledState::Unconfirmed,
        "rejected" => ScheduledState::Rejected,
        _ => ScheduledState::Scheduled,
    }
}

impl SqliteChatStore {
    pub fn save_scheduled_message(&self, item: &ScheduledMessageItem) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT OR REPLACE INTO scheduled_messages
                     (id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state, ephemeral_expiration)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                &item.id.0,
                &item.chat_id.0,
                &item.preview,
                item.send_at,
                &item.reveal_key_id,
                &item.reveal_key,
                item.created_at,
                state_text(item.state),
                item.ephemeral_expiration,
            ])?;
        Ok(())
    }

    pub fn update_scheduled_state(&self, id: &MessageId, state: ScheduledState) -> Result<bool> {
        let changed = self
            .conn()
            .prepare_cached("UPDATE scheduled_messages SET state = ?2 WHERE id = ?1")?
            .execute(params![&id.0, state_text(state)])?;
        Ok(changed > 0)
    }

    pub fn mark_publishing_scheduled_unconfirmed(&self) -> Result<usize> {
        let changed = self
            .conn()
            .prepare_cached(
                "UPDATE scheduled_messages SET state = 'unconfirmed' WHERE state = 'publishing'",
            )?
            .execute([])?;
        Ok(changed)
    }

    pub fn delete_scheduled_message(&self, id: &MessageId) -> Result<bool> {
        let changed = self
            .conn()
            .prepare_cached("DELETE FROM scheduled_messages WHERE id = ?1")?
            .execute([&id.0])?;
        Ok(changed > 0)
    }

    pub fn delete_scheduled_by_reveal(&self, reveal_key_id: &str) -> Result<bool> {
        let changed = self
            .conn()
            .prepare_cached("DELETE FROM scheduled_messages WHERE reveal_key_id = ?1")?
            .execute([reveal_key_id])?;
        Ok(changed > 0)
    }
}

fn item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledMessageItem> {
    let state: String = row.get(7)?;
    Ok(ScheduledMessageItem {
        id: MessageId::new(row.get::<_, String>(0)?),
        chat_id: ChatId::new(row.get::<_, String>(1)?),
        preview: row.get(2)?,
        send_at: row.get(3)?,
        reveal_key_id: row.get(4)?,
        reveal_key: row.get(5)?,
        created_at: row.get(6)?,
        state: state_from_text(&state),
        ephemeral_expiration: row.get(8)?,
    })
}

impl SqliteChatStore {
    pub fn get_scheduled_message(&self, id: &MessageId) -> Result<Option<ScheduledMessageItem>> {
        let conn = self.read_conn();
        let item = conn
            .prepare_cached(
                "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state, ephemeral_expiration
                 FROM scheduled_messages WHERE id = ?1",
            )?
            .query_row([&id.0], item_from_row)
            .optional()?;
        Ok(item)
    }

    pub fn get_scheduled_by_reveal(&self, reveal_key_id: &str) -> Result<Option<ScheduledMessageItem>> {
        let conn = self.read_conn();
        let item = conn
            .prepare_cached(
                "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state, ephemeral_expiration
                 FROM scheduled_messages WHERE reveal_key_id = ?1
                 ORDER BY created_at DESC, id DESC LIMIT 1",
            )?
            .query_row([reveal_key_id], item_from_row)
            .optional()?;
        Ok(item)
    }

    pub fn list_scheduled_messages(&self, chat: Option<&ChatId>) -> Result<Vec<ScheduledMessageItem>> {
        let conn = self.read_conn();
        let items = match chat {
            Some(chat) => conn
                .prepare_cached(
                    "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state, ephemeral_expiration
                     FROM scheduled_messages WHERE chat_id = ?1
                     ORDER BY send_at ASC, id ASC",
                )?
                .query_map([&chat.0], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => conn
                .prepare_cached(
                    "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state, ephemeral_expiration
                     FROM scheduled_messages ORDER BY send_at ASC, id ASC",
                )?
                .query_map([], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    fn item(id: &str, chat: &str, send_at: i64, reveal: &str) -> ScheduledMessageItem {
        ScheduledMessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            preview: "later".into(),
            send_at,
            reveal_key_id: reveal.into(),
            reveal_key: vec![7; 32],
            created_at: 100,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 0,
        }
    }

    #[test]
    fn scheduled_message_round_trips_lists_and_deletes() {
        let store = store();
        let first = item("S1", "c1", 200, "rk1");
        let mut later = item("S2", "c2", 100, "rk2");
        later.state = ScheduledState::Publishing;
        store.save_scheduled_message(&first).unwrap();
        store.save_scheduled_message(&later).unwrap();
        assert_eq!(
            store.get_scheduled_message(&MessageId::new("S1")).unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            store.get_scheduled_by_reveal("rk1").unwrap(),
            Some(first.clone())
        );
        assert_eq!(store.get_scheduled_by_reveal("missing").unwrap(), None);
        assert_eq!(
            store
                .list_scheduled_messages(Some(&ChatId::new("c1")))
                .unwrap()
                .len(),
            1
        );
        let all = store.list_scheduled_messages(None).unwrap();
        assert_eq!(
            all.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            vec!["S2", "S1"]
        );
        assert_eq!(all[0].state, ScheduledState::Publishing);

        assert!(store
            .update_scheduled_state(&MessageId::new("S1"), ScheduledState::Unconfirmed)
            .unwrap());
        assert!(!store
            .update_scheduled_state(&MessageId::new("missing"), ScheduledState::Unconfirmed)
            .unwrap());
        assert_eq!(
            store
                .get_scheduled_message(&MessageId::new("S1"))
                .unwrap()
                .unwrap()
                .state,
            ScheduledState::Unconfirmed
        );
        assert_eq!(store.mark_publishing_scheduled_unconfirmed().unwrap(), 1);
        assert_eq!(
            store
                .get_scheduled_message(&MessageId::new("S2"))
                .unwrap()
                .unwrap()
                .state,
            ScheduledState::Unconfirmed
        );
        assert_eq!(store.mark_publishing_scheduled_unconfirmed().unwrap(), 0);

        assert!(store.delete_scheduled_by_reveal("rk2").unwrap());
        assert!(!store.delete_scheduled_by_reveal("rk2").unwrap());
        assert!(store.delete_scheduled_message(&MessageId::new("S1")).unwrap());
        assert!(store.list_scheduled_messages(None).unwrap().is_empty());

        store.save_scheduled_message(&first).unwrap();
        store.clear_account_data().unwrap();
        assert!(store.list_scheduled_messages(None).unwrap().is_empty());
    }
}
