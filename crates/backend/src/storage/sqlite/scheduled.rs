use rusqlite::{OptionalExtension, params};

use super::SqliteChatStore;
use crate::domain::{ChatId, MessageId, ScheduledMessageItem};
use crate::storage::Result;

pub(super) fn save_scheduled_message(
    store: &SqliteChatStore,
    item: &ScheduledMessageItem,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT OR REPLACE INTO scheduled_messages
                 (id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?
        .execute(params![
            &item.id.0,
            &item.chat_id.0,
            &item.preview,
            item.send_at,
            &item.reveal_key_id,
            &item.reveal_key,
            item.created_at,
        ])?;
    Ok(())
}

pub(super) fn delete_scheduled_message(store: &SqliteChatStore, id: &MessageId) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM scheduled_messages WHERE id = ?1")?
        .execute([&id.0])?;
    Ok(changed > 0)
}

pub(super) fn delete_scheduled_by_reveal(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM scheduled_messages WHERE reveal_key_id = ?1")?
        .execute([reveal_key_id])?;
    Ok(changed > 0)
}

fn item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledMessageItem> {
    Ok(ScheduledMessageItem {
        id: MessageId::new(row.get::<_, String>(0)?),
        chat_id: ChatId::new(row.get::<_, String>(1)?),
        preview: row.get(2)?,
        send_at: row.get(3)?,
        reveal_key_id: row.get(4)?,
        reveal_key: row.get(5)?,
        created_at: row.get(6)?,
    })
}

pub(super) fn get_scheduled_message(
    store: &SqliteChatStore,
    id: &MessageId,
) -> Result<Option<ScheduledMessageItem>> {
    let conn = store.read_conn();
    let item = conn
        .prepare_cached(
            "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at
             FROM scheduled_messages WHERE id = ?1",
        )?
        .query_row([&id.0], item_from_row)
        .optional()?;
    Ok(item)
}

pub(super) fn list_scheduled_messages(
    store: &SqliteChatStore,
    chat: Option<&ChatId>,
) -> Result<Vec<ScheduledMessageItem>> {
    let conn = store.read_conn();
    let items = match chat {
        Some(chat) => conn
            .prepare_cached(
                "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at
                 FROM scheduled_messages WHERE chat_id = ?1
                 ORDER BY send_at ASC, id ASC",
            )?
            .query_map([&chat.0], item_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        None => conn
            .prepare_cached(
                "SELECT id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at
                 FROM scheduled_messages ORDER BY send_at ASC, id ASC",
            )?
            .query_map([], item_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    Ok(items)
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn scheduled_message_round_trips_lists_and_deletes() {
        let store = store();
        let chat = ChatId::new("c1");
        let other = ChatId::new("c2");
        let item = ScheduledMessageItem {
            id: MessageId::new("S1"),
            chat_id: chat.clone(),
            preview: "later".into(),
            send_at: 200,
            reveal_key_id: "rk1".into(),
            reveal_key: vec![7; 32],
            created_at: 100,
        };
        let later = ScheduledMessageItem {
            id: MessageId::new("S2"),
            chat_id: other.clone(),
            preview: "even later".into(),
            send_at: 100,
            reveal_key_id: "rk2".into(),
            reveal_key: vec![8; 32],
            created_at: 100,
        };
        store.save_scheduled_message(&item).unwrap();
        store.save_scheduled_message(&later).unwrap();
        assert_eq!(
            store.get_scheduled_message(&MessageId::new("S1")).unwrap(),
            Some(item.clone())
        );
        assert_eq!(
            store
                .list_scheduled_messages(Some(&chat))
                .unwrap()
                .len(),
            1
        );
        let all = store.list_scheduled_messages(None).unwrap();
        assert_eq!(
            all.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            vec!["S2", "S1"]
        );
        assert!(store.delete_scheduled_by_reveal("rk2").unwrap());
        assert!(!store.delete_scheduled_by_reveal("rk2").unwrap());
        assert!(store.delete_scheduled_message(&MessageId::new("S1")).unwrap());
        assert!(store.list_scheduled_messages(None).unwrap().is_empty());
    }
}
