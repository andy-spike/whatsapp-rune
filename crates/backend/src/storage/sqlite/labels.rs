use super::SqliteChatStore;
use rusqlite::{Connection, params};

use crate::domain::{ChatId, ChatLabel, ChatSummary, MessageId};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool> {
        self.with_tx(|tx| {
            if favorite {
                tx.prepare_cached("INSERT OR IGNORE INTO favorite_chats (chat_id) VALUES (?1)")?
                    .execute([&chat.0])?;
            } else {
                tx.prepare_cached("DELETE FROM favorite_chats WHERE chat_id = ?1")?
                    .execute([&chat.0])?;
            }
            let changed = tx
                .prepare_cached("UPDATE chats SET is_favorite = ?2 WHERE id = ?1")?
                .execute(params![&chat.0, favorite])?;
            Ok(changed > 0)
        })
    }

    pub fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM favorite_chats", [])?;
            tx.execute("UPDATE chats SET is_favorite = 0", [])?;
            super::deferred_flags::clear_deferred_favorites_in_tx(tx)?;
            let mut insert_fav =
                tx.prepare_cached("INSERT OR IGNORE INTO favorite_chats (chat_id) VALUES (?1)")?;
            let mut update_chat =
                tx.prepare_cached("UPDATE chats SET is_favorite = 1 WHERE id = ?1")?;
            for chat in chats {
                insert_fav.execute([&chat.0])?;
                update_chat.execute([&chat.0])?;
            }
            Ok(())
        })
    }

    pub fn list_favorite_chat_ids(&self) -> Result<Vec<ChatId>> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT chat_id FROM favorite_chats ORDER BY chat_id ASC")?;
        let rows = stmt.query_map([], |row| Ok(ChatId::new(row.get::<_, String>(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_chat_locked(&self, chat: &ChatId, locked: bool) -> Result<bool> {
        self.update_chat_column("is_locked", chat, locked)
    }

    pub fn list_labels(&self) -> Result<Vec<ChatLabel>> {
        let conn = self.read_conn();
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

    pub fn upsert_label(&self, label: &ChatLabel) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT OR REPLACE INTO labels (id, name, color, order_index)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                label.id,
                label.name,
                label.color,
                label.order_index
            ])?;
        Ok(())
    }

    pub fn delete_label(&self, label_id: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM message_labels WHERE label_id = ?1", [label_id])?;
            tx.execute("DELETE FROM chat_labels WHERE label_id = ?1", [label_id])?;
            tx.execute("DELETE FROM labels WHERE id = ?1", [label_id])?;
            Ok(())
        })
    }

    pub fn set_chat_label(&self, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()> {
        if labeled {
            self.conn()
                .prepare_cached(
                    "INSERT OR IGNORE INTO chat_labels (chat_id, label_id) VALUES (?1, ?2)",
                )?
                .execute(params![&chat.0, label_id])?;
        } else {
            self.conn()
                .prepare_cached("DELETE FROM chat_labels WHERE chat_id = ?1 AND label_id = ?2")?
                .execute(params![&chat.0, label_id])?;
        }
        Ok(())
    }

    pub fn set_message_label(
        &self,
        chat: &ChatId,
        id: &MessageId,
        label_id: &str,
        labeled: bool,
    ) -> Result<bool> {
        let changed = if labeled {
            self.conn()
                .prepare_cached(
                    "INSERT OR IGNORE INTO message_labels (chat_id, message_id, label_id)
                     VALUES (?1, ?2, ?3)",
                )?
                .execute(params![&chat.0, &id.0, label_id])?
        } else {
            self.conn()
                .prepare_cached(
                    "DELETE FROM message_labels
                     WHERE chat_id = ?1 AND message_id = ?2 AND label_id = ?3",
                )?
                .execute(params![&chat.0, &id.0, label_id])?
        };
        Ok(changed > 0)
    }

    pub fn replace_labels_snapshot(
        &self,
        labels: &[ChatLabel],
        memberships: &[(ChatId, String)],
    ) -> Result<()> {
        self.with_tx(|tx| {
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
            tx.execute(
                "DELETE FROM message_labels WHERE label_id NOT IN (SELECT id FROM labels)",
                [],
            )?;
            Ok(())
        })
    }
}

pub(super) fn attach_message_labels(
    conn: &Connection,
    messages: &mut [crate::domain::MessageItem],
) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    if messages.len() == 1 {
        let message = &mut messages[0];
        let mut stmt = conn.prepare_cached(
            "SELECT label_id FROM message_labels
             WHERE chat_id = ?1 AND message_id = ?2 ORDER BY label_id ASC",
        )?;
        message.label_ids = stmt
            .query_map([&message.chat_id.0, &message.id.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        return Ok(());
    }
    let mut by_chat: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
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
                "SELECT message_id, label_id FROM message_labels
                 WHERE chat_id = ? AND message_id IN ({placeholders}) ORDER BY label_id ASC"
            );
            let mut lookup: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::with_capacity(chunk.len());
            for &index in chunk {
                lookup.insert(messages[index].id.0.as_str(), index);
            }
            let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            params_vec.push(&chat_id);
            for &index in chunk {
                params_vec.push(&messages[index].id.0);
            }
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (message_id, label_id) = row?;
                if let Some(&index) = lookup.get(message_id.as_str()) {
                    messages[index].label_ids.push(label_id);
                }
            }
        }
    }
    Ok(())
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
            &summary_a, &summary_b, &summary_c, &summary_d, &summary_e, &summary_f, &summary_g,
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
        assert_eq!(ids_for(ChatFilter::Label("work".into())), ["d".to_owned()]);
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
        assert!(store.delete_chat(&d).unwrap().0);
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

    #[test]
    fn message_labels_attach_to_messages_and_are_removed_with_the_message() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("m1", 5, "hello");
        item.chat_id = ChatId::new("c");
        store.upsert_message(&item).unwrap();
        assert!(store
            .set_message_label(&ChatId::new("c"), &MessageId::new("m1"), "work", true)
            .unwrap());
        assert!(!store
            .set_message_label(&ChatId::new("c"), &MessageId::new("m1"), "work", true)
            .unwrap());
        let saved = store
            .get_message(&ChatId::new("c"), &MessageId::new("m1"))
            .unwrap()
            .unwrap();
        assert_eq!(saved.label_ids, vec!["work".to_owned()]);
        let listed = store
            .list_messages(&ChatId::new("c"), None, 10)
            .unwrap();
        assert_eq!(listed[0].label_ids, vec!["work".to_owned()]);
        assert!(store.delete_message(&ChatId::new("c"), &MessageId::new("m1")).unwrap().0);
        let left: i64 = store
            .conn()
            .query_row("SELECT COUNT(*) FROM message_labels", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn durable_favorites_and_label_orphan_cleanup_and_merge() {
        use crate::storage::StoredChatFlags;
        let store = store();
        let unfetched = ChatId::new("unfetched@s.whatsapp.net");
        let ana = ChatId::new("ana@s.whatsapp.net");
        store.upsert_chat(&chat("ana@s.whatsapp.net", 10)).unwrap();

        store
            .save_deferred_chat_flags(
                &unfetched,
                &StoredChatFlags {
                    pinned: Some(true),
                    favorite: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .replace_favorite_chats(&[unfetched.clone(), ana.clone()])
            .unwrap();
        assert_eq!(
            store.list_favorite_chat_ids().unwrap(),
            vec![ana.clone(), unfetched.clone()]
        );
        assert_eq!(
            store.take_deferred_chat_flags(&unfetched).unwrap(),
            Some(StoredChatFlags {
                pinned: Some(true),
                ..Default::default()
            })
        );
        assert!(!store.set_chat_favorite(&ChatId::new("ghost@s.whatsapp.net"), true).unwrap());
        assert!(store
            .list_favorite_chat_ids()
            .unwrap()
            .contains(&ChatId::new("ghost@s.whatsapp.net")));
        assert!(!store.set_chat_favorite(&ChatId::new("ghost@s.whatsapp.net"), false).unwrap());
        assert!(!store
            .list_favorite_chat_ids()
            .unwrap()
            .contains(&ChatId::new("ghost@s.whatsapp.net")));

        let lid = ChatId::new("100@lid");
        let pn = ChatId::new("200@s.whatsapp.net");
        store.upsert_chat(&chat("100@lid", 5)).unwrap();
        store.upsert_chat(&chat("200@s.whatsapp.net", 6)).unwrap();
        store.set_chat_favorite(&lid, true).unwrap();
        store
            .save_deferred_chat_flags(
                &lid,
                &StoredChatFlags {
                    archived: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save_deferred_chat_flags(
                &pn,
                &StoredChatFlags {
                    pinned: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        let (merged, _) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
        assert!(merged.pinned);
        assert!(merged.archived);
        let favs = store.list_favorite_chat_ids().unwrap();
        assert!(!favs.contains(&lid));
        assert!(favs.contains(&pn));
        assert_eq!(store.take_deferred_chat_flags(&pn).unwrap(), None);
        assert_eq!(store.take_deferred_chat_flags(&lid).unwrap(), None);

        store
            .upsert_label(&ChatLabel {
                id: "keep".into(),
                name: "Keep".into(),
                color: 1,
                order_index: 0,
            })
            .unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "drop".into(),
                name: "Drop".into(),
                color: 2,
                order_index: 1,
            })
            .unwrap();
        store
            .upsert_label(&ChatLabel {
                id: "snap_drop".into(),
                name: "SnapDrop".into(),
                color: 3,
                order_index: 2,
            })
            .unwrap();
        let mut msg = text("m1", 10, "hi");
        msg.chat_id = ana.clone();
        store.upsert_message(&msg).unwrap();
        for label in ["keep", "drop", "snap_drop"] {
            store
                .set_message_label(&ana, &MessageId::new("m1"), label, true)
                .unwrap();
        }
        store.delete_label("drop").unwrap();
        let after_delete = store.get_message(&ana, &MessageId::new("m1")).unwrap().unwrap();
        assert_eq!(after_delete.label_ids, vec!["keep".to_owned(), "snap_drop".to_owned()]);
        store
            .replace_labels_snapshot(
                &[ChatLabel {
                    id: "keep".into(),
                    name: "Keep".into(),
                    color: 1,
                    order_index: 0,
                }],
                &[],
            )
            .unwrap();
        let after_snapshot = store.get_message(&ana, &MessageId::new("m1")).unwrap().unwrap();
        assert_eq!(after_snapshot.label_ids, vec!["keep".to_owned()]);
    }
}
