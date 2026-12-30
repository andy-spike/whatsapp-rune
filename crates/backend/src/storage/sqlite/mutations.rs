use super::SqliteChatStore;
use rusqlite::{OptionalExtension, params};

use super::sql::to_json;
use crate::domain::{ChatId, MessageId, UserId};
use crate::storage::{PendingMutation, PendingMutationKind, Result};

pub(super) fn save_pending_mutation(
    store: &SqliteChatStore,
    mutation: &PendingMutation,
) -> Result<()> {
    let kind_json = to_json(&mutation.kind)?;
    let created_at = store.query_now();
    store.with_tx(|tx| {
        let latest: Option<String> = tx
            .prepare_cached(
                "SELECT kind_json FROM pending_mutations
                 WHERE chat_id = ?1 AND target_id = ?2 AND author_id = ?3
                   AND from_me = ?4
                 ORDER BY timestamp DESC, seq DESC
                 LIMIT 1",
            )?
            .query_row(
                params![
                    mutation.chat_id.0,
                    mutation.target_id.0,
                    mutation.author_id.0,
                    mutation.from_me,
                ],
                |row| row.get(0),
            )
            .optional()?;
        if latest.as_deref() != Some(kind_json.as_str()) {
            tx.execute(
                "INSERT INTO pending_mutations
                     (chat_id, target_id, author_id, from_me, timestamp, kind_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    mutation.chat_id.0,
                    mutation.target_id.0,
                    mutation.author_id.0,
                    mutation.from_me,
                    mutation.timestamp,
                    &kind_json,
                    created_at,
                ],
            )?;
        }
        Ok(())
    })
}

pub(super) fn list_pending_mutations(
    store: &SqliteChatStore,
    chat: &ChatId,
    target: &MessageId,
) -> Result<Vec<(i64, PendingMutation)>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT seq, author_id, from_me, timestamp, kind_json FROM pending_mutations
         WHERE chat_id = ?1 AND target_id = ?2
         ORDER BY timestamp ASC, seq ASC",
    )?;
    let rows = stmt.query_map([&chat.0, &target.0], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let mut mutations = Vec::new();
    for row in rows {
        let (seq, author_id, from_me, timestamp, kind_json) = row?;
        mutations.push((
            seq,
            PendingMutation {
                chat_id: chat.clone(),
                target_id: target.clone(),
                author_id: UserId::new(author_id),
                from_me,
                timestamp,
                kind: serde_json::from_str::<PendingMutationKind>(&kind_json)?,
            },
        ));
    }
    Ok(mutations)
}

pub(super) fn delete_pending_mutations_by_seq(
    store: &SqliteChatStore,
    seqs: &[i64],
) -> Result<usize> {
    if seqs.is_empty() {
        return Ok(0);
    }
    store.with_tx(|tx| {
        let mut deleted = 0usize;
        for chunk in seqs.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!("DELETE FROM pending_mutations WHERE seq IN ({placeholders})");
            deleted += tx.execute(&sql, rusqlite::params_from_iter(chunk.iter()))?;
        }
        Ok(deleted)
    })
}

pub(super) fn take_pending_mutations(
    store: &SqliteChatStore,
    chat: &ChatId,
    target: &MessageId,
) -> Result<Vec<PendingMutation>> {
    store.with_tx(|tx| {
        let mutations = {
            let mut stmt = tx.prepare_cached(
                "SELECT author_id, from_me, timestamp, kind_json FROM pending_mutations
                 WHERE chat_id = ?1 AND target_id = ?2
                 ORDER BY timestamp ASC, seq ASC",
            )?;
            let rows = stmt.query_map([&chat.0, &target.0], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            let mut mutations = Vec::new();
            for row in rows {
                let (author_id, from_me, timestamp, kind_json) = row?;
                mutations.push(PendingMutation {
                    chat_id: chat.clone(),
                    target_id: target.clone(),
                    author_id: UserId::new(author_id),
                    from_me,
                    timestamp,
                    kind: serde_json::from_str::<PendingMutationKind>(&kind_json)?,
                });
            }
            mutations
        };
        tx.execute(
            "DELETE FROM pending_mutations WHERE chat_id = ?1 AND target_id = ?2",
            [&chat.0, &target.0],
        )?;
        Ok(mutations)
    })
}

pub(super) fn prune_pending_mutations_before(
    store: &SqliteChatStore,
    cutoff_ts: i64,
) -> Result<usize> {
    let deleted = store.conn().execute(
        "DELETE FROM pending_mutations
         WHERE (CASE WHEN created_at > 0 THEN created_at ELSE timestamp END) > 0
           AND (CASE WHEN created_at > 0 THEN created_at ELSE timestamp END) < ?1",
        [cutoff_ts],
    )?;
    Ok(deleted)
}

pub(super) fn list_pending_mutation_targets_for_existing_messages(
    store: &SqliteChatStore,
) -> Result<Vec<(ChatId, MessageId)>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT pm.chat_id, pm.target_id
         FROM pending_mutations pm
         JOIN messages m ON m.chat_id = pm.chat_id AND m.id = pm.target_id
         WHERE m.kind_json != '\"Unavailable\"'
         ORDER BY pm.chat_id, pm.target_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            ChatId::new(row.get::<_, String>(0)?),
            MessageId::new(row.get::<_, String>(1)?),
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
impl SqliteChatStore {
    pub(crate) fn pending_mutation_count(&self) -> usize {
        self.read_conn()
            .query_row("SELECT COUNT(*) FROM pending_mutations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn pending_mutations_round_trip_dedupe_merge_delete_and_prune() {
        let store = store();
        let cid = c();
        let target = m("m1");
        let author = UserId::new("u");
        let edit = PendingMutation {
            chat_id: cid.clone(),
            target_id: target.clone(),
            author_id: author.clone(),
            from_me: false,
            timestamp: 200,
            kind: PendingMutationKind::Edit {
                body: "edited".into(),
            },
        };
        let react = PendingMutation {
            chat_id: cid.clone(),
            target_id: target.clone(),
            author_id: author.clone(),
            from_me: false,
            timestamp: 100,
            kind: PendingMutationKind::React {
                emoji: "👍".into()
            },
        };
        store.save_pending_mutation(&edit).unwrap();
        let mut duplicate = edit.clone();
        duplicate.timestamp = 300;
        store.save_pending_mutation(&duplicate).unwrap();
        store.save_pending_mutation(&react).unwrap();
        assert_eq!(
            store.take_pending_mutations(&cid, &target).unwrap(),
            vec![react, edit]
        );
        assert!(
            store
                .take_pending_mutations(&cid, &target)
                .unwrap()
                .is_empty()
        );

        let from = ChatId::new("111@lid");
        let into = ChatId::new("111@s.whatsapp.net");
        store.upsert_chat(&chat(&into.0, 1)).unwrap();
        let mut source_chat = chat(&from.0, 1);
        source_chat.id = from.clone();
        store.upsert_chat(&source_chat).unwrap();
        let moving = PendingMutation {
            chat_id: from.clone(),
            target_id: m("mv"),
            author_id: UserId::new(from.as_str()),
            from_me: false,
            timestamp: 10,
            kind: PendingMutationKind::Revoke { admin: false },
        };
        store.save_pending_mutation(&moving).unwrap();
        store.merge_chat_atomic(&from, &into).unwrap().unwrap();
        let mut merged = moving;
        merged.chat_id = into.clone();
        merged.author_id = UserId::new(into.as_str());
        assert_eq!(
            store.take_pending_mutations(&into, &m("mv")).unwrap(),
            vec![merged]
        );
        assert!(
            store
                .take_pending_mutations(&from, &m("mv"))
                .unwrap()
                .is_empty()
        );

        let doomed = ChatId::new("doomed");
        store.upsert_chat(&chat("doomed", 1)).unwrap();
        store
            .save_pending_mutation(&PendingMutation {
                chat_id: doomed.clone(),
                target_id: m("gone"),
                author_id: UserId::new("x"),
                from_me: false,
                timestamp: 10,
                kind: PendingMutationKind::React {
                    emoji: "❤️".into()
                },
            })
            .unwrap();
        assert!(store.delete_chat(&doomed).unwrap());
        assert!(
            store
                .take_pending_mutations(&doomed, &m("gone"))
                .unwrap()
                .is_empty()
        );

        for (target_id, timestamp) in [("old0", 0), ("old", 50), ("new", 150)] {
            store
                .save_pending_mutation(&PendingMutation {
                    chat_id: cid.clone(),
                    target_id: m(target_id),
                    author_id: UserId::new("u"),
                    from_me: true,
                    timestamp,
                    kind: PendingMutationKind::Edit {
                        body: target_id.to_owned(),
                    },
                })
                .unwrap();
        }
        store
            .conn()
            .execute("UPDATE pending_mutations SET created_at = 0", [])
            .unwrap();
        assert_eq!(store.prune_pending_mutations_before(100).unwrap(), 1);
        assert!(
            store
                .take_pending_mutations(&cid, &m("old"))
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .take_pending_mutations(&cid, &m("old0"))
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .take_pending_mutations(&cid, &m("new"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pending_mutations_preserve_repeated_reaction_after_removal() {
        let store = store();
        let cid = c();
        let target = m("rx1");
        let author = UserId::new("u");
        let react = |timestamp: i64, emoji: &str| PendingMutation {
            chat_id: cid.clone(),
            target_id: target.clone(),
            author_id: author.clone(),
            from_me: false,
            timestamp,
            kind: PendingMutationKind::React {
                emoji: emoji.into(),
            },
        };
        let add_first = react(100, "👍");
        let add_dup = react(110, "👍");
        let remove = react(200, "");
        let remove_dup = react(210, "");
        let re_add = react(300, "👍");
        let re_add_dup = react(310, "👍");
        for mutation in [
            &add_first,
            &add_dup,
            &remove,
            &remove_dup,
            &re_add,
            &re_add_dup,
        ] {
            store.save_pending_mutation(mutation).unwrap();
        }
        assert_eq!(
            store.take_pending_mutations(&cid, &target).unwrap(),
            vec![add_first, remove, re_add]
        );
    }

    #[test]
    fn pending_mutations_prune_by_arrival_time_and_list_existing_targets() {
        let store = store();
        let cid = c();
        store.set_test_now(5_000_000);
        let old_msg_recent_arrival = PendingMutation {
            chat_id: cid.clone(),
            target_id: m("recent"),
            author_id: UserId::new("u"),
            from_me: false,
            timestamp: 100,
            kind: PendingMutationKind::Edit {
                body: "keep".into(),
            },
        };
        store.save_pending_mutation(&old_msg_recent_arrival).unwrap();
        assert_eq!(store.prune_pending_mutations_before(4_000_000).unwrap(), 0);
        assert_eq!(
            store.take_pending_mutations(&cid, &m("recent")).unwrap(),
            vec![old_msg_recent_arrival]
        );

        store.upsert_message(&text("real", 10, "hi")).unwrap();
        let mut unavailable = text("ph", 11, "");
        unavailable.kind = crate::domain::MessageKind::Unavailable;
        store.upsert_message(&unavailable).unwrap();
        for target_id in ["real", "real", "ph", "missing"] {
            store
                .save_pending_mutation(&PendingMutation {
                    chat_id: cid.clone(),
                    target_id: m(target_id),
                    author_id: UserId::new(if target_id == "real" { "u1" } else { "u2" }),
                    from_me: false,
                    timestamp: 10,
                    kind: PendingMutationKind::React {
                        emoji: target_id.to_owned(),
                    },
                })
                .unwrap();
        }
        assert_eq!(
            store
                .list_pending_mutation_targets_for_existing_messages()
                .unwrap(),
            vec![(cid.clone(), m("real"))]
        );
        let listed = store.list_pending_mutations(&cid, &m("real")).unwrap();
        assert_eq!(listed.len(), 1);
        let seq = listed[0].0;
        assert_eq!(store.delete_pending_mutations_by_seq(&[]).unwrap(), 0);
        assert_eq!(store.delete_pending_mutations_by_seq(&[seq]).unwrap(), 1);
        assert!(store.list_pending_mutations(&cid, &m("real")).unwrap().is_empty());
    }
}
