use rusqlite::{OptionalExtension, params};

use super::super::SqliteChatStore;
use super::super::sql::{from_json_opt, to_json};
use crate::domain::{ChatId, MessageId};
use crate::storage::{OfflineActionKind, OfflineMessageRange, OfflineQueueItem, Result};

pub(in crate::storage::sqlite) fn enqueue_offline_action(
    store: &SqliteChatStore,
    chat: &ChatId,
    kind: &OfflineActionKind,
    created_at: i64,
) -> Result<i64> {
    enqueue_offline_action_with_range(store, chat, kind, None, created_at)
}

pub(in crate::storage::sqlite) fn enqueue_offline_action_with_range(
    store: &SqliteChatStore,
    chat: &ChatId,
    kind: &OfflineActionKind,
    message_range: Option<&OfflineMessageRange>,
    created_at: i64,
) -> Result<i64> {
    let kind_json = to_json(kind)?;
    let range_json = message_range.map(to_json).transpose()?;
    store.with_tx(|tx| {
        match kind {
            OfflineActionKind::SendMessage {
                message_id,
                handed_to_socket,
            } => {
                let existing: Option<i64> = tx
                    .prepare_cached(
                        "SELECT id FROM offline_queue
                         WHERE chat_id = ?1
                           AND json_extract(kind_json, '$.SendMessage.message_id') = ?2
                         ORDER BY id ASC LIMIT 1",
                    )?
                    .query_row([&chat.0, &message_id.0], |row| row.get(0))
                    .optional()?;
                if let Some(id) = existing {
                    if *handed_to_socket {
                        tx.prepare_cached(
                            "UPDATE offline_queue SET kind_json = ?2 WHERE id = ?1",
                        )?
                        .execute(params![id, &kind_json])?;
                    }
                    return Ok(id);
                }
            }
            OfflineActionKind::DeleteChat => {
                let existing: Option<i64> = tx
                    .prepare_cached(
                        "SELECT id FROM offline_queue
                         WHERE chat_id = ?1 AND kind_json = '\"DeleteChat\"'
                         ORDER BY id ASC LIMIT 1",
                    )?
                    .query_row([&chat.0], |row| row.get(0))
                    .optional()?;
                if let Some(id) = existing {
                    if let Some(range_json) = &range_json {
                        tx.prepare_cached(
                            "UPDATE offline_queue SET message_range_json = ?2 WHERE id = ?1",
                        )?
                        .execute(params![id, range_json])?;
                    }
                    return Ok(id);
                }
            }
            OfflineActionKind::SetStarred { message_id, .. } => {
                tx.prepare_cached(
                    "DELETE FROM offline_queue
                     WHERE chat_id = ?1
                       AND json_extract(kind_json, '$.SetStarred.message_id') = ?2",
                )?
                .execute([&chat.0, &message_id.0])?;
            }
            OfflineActionKind::DeleteMessageForMe { .. }
            | OfflineActionKind::ClearChat { .. }
            | OfflineActionKind::CancelScheduled { .. }
            | OfflineActionKind::MarkPlayed { .. } => {}
        }
        tx.prepare_cached(
            "INSERT INTO offline_queue
                 (chat_id, kind_json, attempts, created_at, last_error, message_range_json)
             VALUES (?1, ?2, 0, ?3, NULL, ?4)",
        )?
        .execute(params![&chat.0, &kind_json, created_at, range_json])?;
        Ok(tx.last_insert_rowid())
    })
}

pub(in crate::storage::sqlite) fn list_offline_actions(
    store: &SqliteChatStore,
) -> Result<Vec<OfflineQueueItem>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, chat_id, kind_json, attempts, created_at, last_error, message_range_json
         FROM offline_queue ORDER BY id ASC",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let kind_json: String = row.get(2)?;
        out.push(OfflineQueueItem {
            id: row.get(0)?,
            chat_id: ChatId::new(row.get::<_, String>(1)?),
            kind: serde_json::from_str(&kind_json)?,
            message_range: from_json_opt(row.get(6)?)?,
            attempts: row.get(3)?,
            created_at: row.get(4)?,
            last_error: row.get(5)?,
        });
    }
    Ok(out)
}

pub(in crate::storage::sqlite) fn delete_offline_action(
    store: &SqliteChatStore,
    id: i64,
) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM offline_queue WHERE id = ?1")?
        .execute([id])?;
    Ok(changed > 0)
}

pub(in crate::storage::sqlite) fn record_offline_action_attempt(
    store: &SqliteChatStore,
    id: i64,
    error: &str,
) -> Result<u32> {
    Ok(store
        .conn()
        .prepare_cached(
            "UPDATE offline_queue SET attempts = attempts + 1, last_error = ?2
             WHERE id = ?1 RETURNING attempts",
        )?
        .query_row(params![id, error], |row| row.get::<_, u32>(0))
        .optional()?
        .unwrap_or(0))
}

pub(in crate::storage::sqlite) fn delete_offline_send_for_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    message_id: &MessageId,
) -> Result<usize> {
    let deleted = store
        .conn()
        .prepare_cached(
            "DELETE FROM offline_queue
             WHERE chat_id = ?1
               AND json_extract(kind_json, '$.SendMessage.message_id') = ?2",
        )?
        .execute([&chat.0, &message_id.0])?;
    Ok(deleted)
}

pub(in crate::storage::sqlite) fn has_queued_offline_send(
    store: &SqliteChatStore,
    chat: &ChatId,
    message_id: &MessageId,
) -> Result<bool> {
    let exists: bool = store
        .read_conn()
        .prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM offline_queue
                 WHERE chat_id = ?1
                   AND json_extract(kind_json, '$.SendMessage.message_id') = ?2
             )",
        )?
        .query_row([&chat.0, &message_id.0], |row| row.get(0))?;
    Ok(exists)
}

pub(in crate::storage::sqlite) fn queued_offline_send_state(
    store: &SqliteChatStore,
    chat: &ChatId,
    message_id: &MessageId,
) -> Result<Option<bool>> {
    let kind_json: Option<String> = store
        .read_conn()
        .prepare_cached(
            "SELECT kind_json FROM offline_queue
             WHERE chat_id = ?1
               AND json_extract(kind_json, '$.SendMessage.message_id') = ?2
             ORDER BY id ASC LIMIT 1",
        )?
        .query_row([&chat.0, &message_id.0], |row| row.get(0))
        .optional()?;
    let Some(kind_json) = kind_json else {
        return Ok(None);
    };
    match serde_json::from_str::<OfflineActionKind>(&kind_json)? {
        OfflineActionKind::SendMessage {
            handed_to_socket, ..
        } => Ok(Some(handed_to_socket)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::OfflineActionKind;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn offline_queue_crud_dedup_fifo_and_attempts() {
        let store = store();
        let c1 = ChatId::new("c1");
        let c2 = ChatId::new("c2");
        let send1 = OfflineActionKind::SendMessage {
            message_id: MessageId::new("m1"),
            handed_to_socket: false,
        };
        let id1 = store.enqueue_offline_action(&c1, &send1, 100).unwrap();
        let id1_dup = store.enqueue_offline_action(&c1, &send1, 105).unwrap();
        assert_eq!(id1, id1_dup);
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("m1"))
                .unwrap(),
            Some(false)
        );
        assert_eq!(
            store
                .queued_offline_send_state(&c2, &MessageId::new("m1"))
                .unwrap(),
            None
        );

        let send1_handed = OfflineActionKind::SendMessage {
            message_id: MessageId::new("m1"),
            handed_to_socket: true,
        };
        let id1_upgraded = store
            .enqueue_offline_action(&c1, &send1_handed, 106)
            .unwrap();
        assert_eq!(id1, id1_upgraded);
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("m1"))
                .unwrap(),
            Some(true)
        );
        let id1_no_downgrade = store.enqueue_offline_action(&c1, &send1, 107).unwrap();
        assert_eq!(id1, id1_no_downgrade);
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("m1"))
                .unwrap(),
            Some(true)
        );

        let id_star_old = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::SetStarred {
                    message_id: MessageId::new("m1"),
                    starred: true,
                    from_me: true,
                    wire_sender: None,
                },
                101,
            )
            .unwrap();
        let id_del_chat = store
            .enqueue_offline_action(&c2, &OfflineActionKind::DeleteChat, 102)
            .unwrap();
        let id_del_chat_dup = store
            .enqueue_offline_action(&c2, &OfflineActionKind::DeleteChat, 110)
            .unwrap();
        assert_eq!(id_del_chat, id_del_chat_dup);

        let id_star_new = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::SetStarred {
                    message_id: MessageId::new("m1"),
                    starred: false,
                    from_me: true,
                    wire_sender: Some("1@lid".into()),
                },
                111,
            )
            .unwrap();
        assert_ne!(id_star_old, id_star_new);

        let id_cancel = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::CancelScheduled {
                    message_id: MessageId::new("s1"),
                    reveal_key_id: "rk-1".into(),
                },
                112,
            )
            .unwrap();

        let id_del_msg = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::DeleteMessageForMe {
                    message_id: MessageId::new("m2"),
                    timestamp: 99,
                    from_me: false,
                    wire_sender: Some("2@lid".into()),
                },
                113,
            )
            .unwrap();

        let id_clear = store
            .enqueue_offline_action(
                &c2,
                &OfflineActionKind::ClearChat {
                    delete_starred: true,
                },
                114,
            )
            .unwrap();

        let items = store.list_offline_actions().unwrap();
        assert_eq!(
            items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![id1, id_del_chat, id_star_new, id_cancel, id_del_msg, id_clear]
        );
        assert_eq!(
            items[2].kind,
            OfflineActionKind::SetStarred {
                message_id: MessageId::new("m1"),
                starred: false,
                from_me: true,
                wire_sender: Some("1@lid".into()),
            }
        );

        assert!(store.has_queued_offline_send(&c1, &MessageId::new("m1")).unwrap());
        assert!(!store.has_queued_offline_send(&c2, &MessageId::new("m1")).unwrap());

        assert_eq!(store.record_offline_action_attempt(id1, "timeout").unwrap(), 1);
        assert_eq!(store.record_offline_action_attempt(id1, "offline").unwrap(), 2);
        assert_eq!(store.record_offline_action_attempt(99999, "missing").unwrap(), 0);
        let refreshed = store.list_offline_actions().unwrap();
        assert_eq!(refreshed[0].attempts, 2);
        assert_eq!(refreshed[0].last_error.as_deref(), Some("offline"));

        assert_eq!(
            store
                .delete_offline_send_for_message(&c1, &MessageId::new("m1"))
                .unwrap(),
            1
        );
        assert!(!store.has_queued_offline_send(&c1, &MessageId::new("m1")).unwrap());
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("m1"))
                .unwrap(),
            None
        );
        assert!(store.delete_offline_action(id_del_chat).unwrap());
        assert!(!store.delete_offline_action(id_del_chat).unwrap());
    }

    #[test]
    fn legacy_send_message_json_without_handed_to_socket_defaults_false() {
        let store = store();
        let c1 = ChatId::new("c1");
        store
            .conn()
            .execute(
                "INSERT INTO offline_queue (chat_id, kind_json, attempts, created_at)
                 VALUES (?1, ?2, 0, 10)",
                [c1.as_str(), r#"{"SendMessage":{"message_id":"legacy"}}"#],
            )
            .unwrap();
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("legacy"))
                .unwrap(),
            Some(false)
        );
        store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::SendMessage {
                    message_id: MessageId::new("legacy"),
                    handed_to_socket: true,
                },
                11,
            )
            .unwrap();
        assert_eq!(
            store
                .queued_offline_send_state(&c1, &MessageId::new("legacy"))
                .unwrap(),
            Some(true)
        );
    }

    #[test]
    fn merge_chat_migrates_offline_queue_rows() {
        let store = store();
        let lid = ChatId::new("100@lid");
        let pn = ChatId::new("15550001111@s.whatsapp.net");
        store.upsert_chat(&chat("100@lid", 10)).unwrap();
        store
            .upsert_chat(&chat("15550001111@s.whatsapp.net", 5))
            .unwrap();
        store
            .enqueue_offline_action(
                &lid,
                &OfflineActionKind::SendMessage {
                    message_id: MessageId::new("m-lid"),
                    handed_to_socket: false,
                },
                50,
            )
            .unwrap();
        store
            .enqueue_offline_action(&lid, &OfflineActionKind::DeleteChat, 51)
            .unwrap();
        let _ = store.merge_chat_atomic(&lid, &pn).unwrap();
        let items = store.list_offline_actions().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.chat_id == pn));
    }
}
