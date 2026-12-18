use super::SqliteChatStore;
use rusqlite::{Connection, params};

use crate::domain::{ChatId, ChatLabel, ChatSummary};
use crate::storage::Result;

pub(super) fn set_chat_favorite(store: &SqliteChatStore, chat: &ChatId, favorite: bool) -> Result<bool> {
    store.update_chat_column("is_favorite", chat, favorite)
}

pub(super) fn replace_favorite_chats(store: &SqliteChatStore, chats: &[ChatId]) -> Result<()> {
    store.with_tx(|tx| {
        tx.execute("UPDATE chats SET is_favorite = 0", [])?;
        let mut stmt =
            tx.prepare_cached("UPDATE chats SET is_favorite = 1 WHERE id = ?1")?;
        for chat in chats {
            stmt.execute([&chat.0])?;
        }
        Ok(())
    })
}

pub(super) fn set_chat_locked(store: &SqliteChatStore, chat: &ChatId, locked: bool) -> Result<bool> {
    store.update_chat_column("is_locked", chat, locked)
}

pub(super) fn list_labels(store: &SqliteChatStore) -> Result<Vec<ChatLabel>> {
    let conn = store.conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, name, color, order_index FROM labels
         ORDER BY order_index ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(ChatLabel {
            id: row.get(0)?,
            name: row.get(1)?,
            color: row.get(2)?,
            order_index: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn upsert_label(store: &SqliteChatStore, label: &ChatLabel) -> Result<()> {
    store.conn()
        .prepare_cached(
            "INSERT OR REPLACE INTO labels (id, name, color, order_index)
             VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![label.id, label.name, label.color, label.order_index])?;
    Ok(())
}

pub(super) fn delete_label(store: &SqliteChatStore, label_id: &str) -> Result<()> {
    store.with_tx(|tx| {
        tx.execute("DELETE FROM chat_labels WHERE label_id = ?1", [label_id])?;
        tx.execute("DELETE FROM labels WHERE id = ?1", [label_id])?;
        Ok(())
    })
}

pub(super) fn set_chat_label(store: &SqliteChatStore, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()> {
    if labeled {
        store.conn()
            .prepare_cached(
                "INSERT OR IGNORE INTO chat_labels (chat_id, label_id) VALUES (?1, ?2)",
            )?
            .execute(params![&chat.0, label_id])?;
    } else {
        store.conn()
            .prepare_cached(
                "DELETE FROM chat_labels WHERE chat_id = ?1 AND label_id = ?2",
            )?
            .execute(params![&chat.0, label_id])?;
    }
    Ok(())
}

pub(super) fn replace_labels_snapshot(
    store: &SqliteChatStore,
    labels: &[ChatLabel],
    memberships: &[(ChatId, String)],
) -> Result<()> {
    store.with_tx(|tx| {
        tx.execute("DELETE FROM chat_labels", [])?;
        tx.execute("DELETE FROM labels", [])?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO labels (id, name, color, order_index)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for label in labels {
                stmt.execute(params![
                    label.id,
                    label.name,
                    label.color,
                    label.order_index
                ])?;
            }
        }
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO chat_labels (chat_id, label_id) VALUES (?1, ?2)",
            )?;
            for (chat, label_id) in memberships {
                stmt.execute(params![&chat.0, label_id])?;
            }
        }
        Ok(())
    })
}

pub(super) fn label_ids_for_chat(conn: &Connection, chat_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT label_id FROM chat_labels WHERE chat_id = ?1 ORDER BY label_id ASC",
    )?;
    let rows = stmt.query_map([chat_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn attach_label_ids(conn: &Connection, chats: &mut [ChatSummary]) -> Result<()> {
    if chats.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT label_id FROM chat_labels WHERE chat_id = ?1 ORDER BY label_id ASC",
    )?;
    for chat in chats {
        chat.label_ids = stmt
            .query_map([&chat.id.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn favorites_labels_and_locked_chat_filters_and_crud() {
        let store = store();
        let mut summary_a = chat("a", 60);
        summary_a.favorite = true;
        let mut summary_b = chat("b", 50);
        summary_b.locked = true;
        summary_b.favorite = true;
        let mut summary_c = chat("c", 40);
        summary_c.archived = true;
        let mut summary_d = chat("d", 30);
        summary_d.label_ids = vec!["work".into()];
        let mut summary_e = chat("e", 20);
        summary_e.kind = ChatKind::Group;
        let mut summary_f = chat("f", 10);
        summary_f.locked = true;
        summary_f.label_ids = vec!["work".into()];
        let mut summary_g = chat("g", 5);
        summary_g.archived = true;
        summary_g.label_ids = vec!["work".into()];
        for item in [
            &summary_a,
            &summary_b,
            &summary_c,
            &summary_d,
            &summary_e,
            &summary_f,
            &summary_g,
        ] {
            store.upsert_chat(item).unwrap();
        }
        let a = summary_a.id;
        let b = summary_b.id;
        let d = summary_d.id;
        let f = summary_f.id;
        let g = summary_g.id;
        store
            .upsert_label(&ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 2,
                order_index: 1,
            })
            .unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "family".into(),
                name: "Family".into(),
                color: 5,
                order_index: 0,
            })
            .unwrap();
        assert_eq!(
            store
                .list_labels()
                .unwrap()
                .iter()
                .map(|l| l.id.as_str())
                .collect::<Vec<_>>(),
            ["family", "work"]
        );
        store.set_chat_label(&d, "work", true).unwrap();
        store.set_chat_label(&f, "work", true).unwrap();
        store.set_chat_label(&g, "work", true).unwrap();

        let ids_for = |filter: ChatFilter| -> Vec<String> {
            store
                .list_chats(filter)
                .unwrap()
                .into_iter()
                .map(|chat| chat.id.0)
                .collect()
        };
        assert_eq!(
            ids_for(ChatFilter::All),
            ["a".to_owned(), "d".to_owned(), "e".to_owned()]
        );
        assert_eq!(ids_for(ChatFilter::Favorites), ["a".to_owned()]);
        assert_eq!(
            ids_for(ChatFilter::Locked),
            ["b".to_owned(), "f".to_owned()]
        );
        assert_eq!(
            ids_for(ChatFilter::Archived),
            ["c".to_owned(), "g".to_owned()]
        );
        assert_eq!(
            ids_for(ChatFilter::Label("work".into())),
            ["d".to_owned()]
        );
        assert_eq!(ids_for(ChatFilter::Groups), ["e".to_owned()]);
        assert_eq!(ids_for(ChatFilter::Unread), Vec::<String>::new());
        let saved = store.get_chat(&b).unwrap().unwrap();
        assert!(saved.locked && saved.favorite);
        let saved = store.get_chat(&g).unwrap().unwrap();
        assert_eq!(saved.label_ids, vec!["work".to_owned()]);

        store
            .replace_favorite_chats(&[ChatId::new("b"), ChatId::new("d")])
            .unwrap();
        assert!(!store.get_chat(&a).unwrap().unwrap().favorite);
        assert!(store.get_chat(&b).unwrap().unwrap().favorite);
        assert!(store.get_chat(&d).unwrap().unwrap().favorite);
        assert_eq!(ids_for(ChatFilter::Favorites), ["d".to_owned()]);

        store.set_chat_label(&d, "work", false).unwrap();
        assert!(store.get_chat(&d).unwrap().unwrap().label_ids.is_empty());
        store.delete_label("work").unwrap();
        assert!(store.list_labels().unwrap().iter().all(|l| l.id != "work"));
        assert!(store.get_chat(&f).unwrap().unwrap().label_ids.is_empty());
        assert!(store.get_chat(&g).unwrap().unwrap().label_ids.is_empty());

        store.set_chat_label(&d, "family", true).unwrap();
        assert_eq!(
            store.get_chat(&d).unwrap().unwrap().label_ids,
            vec!["family".to_owned()]
        );
        assert!(store.delete_chat(&d).unwrap());
        let left: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'd'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
}
