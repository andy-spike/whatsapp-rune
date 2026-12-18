use super::SqliteChatStore;
use rusqlite::params;

use super::sql::to_json;
use crate::domain::{ChatId, MessageId, UserId};
use crate::storage::{PendingMutation, PendingMutationKind, Result};

pub(super) fn save_pending_mutation(
    store: &SqliteChatStore,
    mutation: &PendingMutation,
) -> Result<()> {
    let kind_json = to_json(&mutation.kind)?;
    store.with_tx(|tx| {
        let exists = tx
            .prepare_cached(
                "SELECT 1 FROM pending_mutations
                 WHERE chat_id = ?1 AND target_id = ?2 AND author_id = ?3
                   AND from_me = ?4 AND kind_json = ?5",
            )?
            .exists(params![
                mutation.chat_id.0,
                mutation.target_id.0,
                mutation.author_id.0,
                mutation.from_me,
                &kind_json,
            ])?;
        if !exists {
            tx.execute(
                "INSERT INTO pending_mutations
                     (chat_id, target_id, author_id, from_me, timestamp, kind_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    mutation.chat_id.0,
                    mutation.target_id.0,
                    mutation.author_id.0,
                    mutation.from_me,
                    mutation.timestamp,
                    &kind_json,
                ],
            )?;
        }
        Ok(())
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
        "DELETE FROM pending_mutations WHERE timestamp > 0 AND timestamp < ?1",
        [cutoff_ts],
    )?;
    Ok(deleted)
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
}
