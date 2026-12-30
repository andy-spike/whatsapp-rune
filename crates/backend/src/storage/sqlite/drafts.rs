use rusqlite::{Connection, OptionalExtension, params};

use super::SqliteChatStore;
use super::sql::to_json;
use crate::domain::{ChatDraft, ChatId, DraftEntry};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn save_draft(&self, chat: &ChatId, draft: &ChatDraft) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO drafts (chat_id, text, reply_json, mentions_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     text = excluded.text,
                     reply_json = excluded.reply_json,
                     mentions_json = excluded.mentions_json,
                     updated_at = excluded.updated_at",
            )?
            .execute(params![
                &chat.0,
                &draft.text,
                draft.reply.as_ref().map(to_json).transpose()?,
                (!draft.mentions.is_empty())
                    .then(|| to_json(&draft.mentions))
                    .transpose()?,
                draft.updated_at,
            ])?;
        Ok(())
    }

    pub fn delete_draft(&self, chat: &ChatId) -> Result<bool> {
        let changed = self
            .conn()
            .prepare_cached("DELETE FROM drafts WHERE chat_id = ?1")?
            .execute([&chat.0])?;
        Ok(changed > 0)
    }

    pub fn get_draft(&self, chat: &ChatId) -> Result<Option<ChatDraft>> {
        let conn = self.read_conn();
        let now = self.query_now();
        let stored: Option<(String, Option<String>, Option<String>, i64)> = conn
            .prepare_cached(
                "SELECT text, reply_json, mentions_json, updated_at FROM drafts WHERE chat_id = ?1",
            )?
            .query_row([&chat.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let Some((text, reply_json, mentions_json, updated_at)) = stored else {
            return Ok(None);
        };
        let mut draft = ChatDraft {
            text,
            reply: reply_json.as_deref().map(serde_json::from_str).transpose()?,
            mentions: mentions_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            updated_at,
        };
        super::message_query::hide_expired_draft_quote(&conn, chat, &mut draft, now)?;
        Ok(Some(draft))
    }

    pub fn list_drafts(&self) -> Result<Vec<DraftEntry>> {
        let conn = self.read_conn();
        let now = self.query_now();
        let mut stmt = conn.prepare_cached(
            "SELECT chat_id, text, reply_json, mentions_json, updated_at
             FROM drafts ORDER BY updated_at DESC, chat_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (chat_id, text, reply_json, mentions_json, updated_at) = row?;
            let chat_id = ChatId::new(chat_id);
            let mut draft = ChatDraft {
                text,
                reply: reply_json.as_deref().map(serde_json::from_str).transpose()?,
                mentions: mentions_json
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?
                    .unwrap_or_default(),
                updated_at,
            };
            super::message_query::hide_expired_draft_quote(&conn, &chat_id, &mut draft, now)?;
            if !draft.is_empty() {
                out.push(DraftEntry { chat_id, draft });
            }
        }
        Ok(out)
    }
}

pub(super) fn merge_drafts(
    conn: &Connection,
    from: &ChatId,
    into: &ChatId,
) -> Result<()> {
    let read = |chat: &ChatId| -> Result<Option<ChatDraft>> {
        let stored: Option<(String, Option<String>, Option<String>, i64)> = conn
            .prepare_cached(
                "SELECT text, reply_json, mentions_json, updated_at FROM drafts WHERE chat_id = ?1",
            )?
            .query_row([&chat.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let Some((text, reply_json, mentions_json, updated_at)) = stored else {
            return Ok(None);
        };
        Ok(Some(ChatDraft {
            text,
            reply: reply_json.as_deref().map(serde_json::from_str).transpose()?,
            mentions: mentions_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            updated_at,
        }))
    };
    let Some(source) = read(from)? else {
        return Ok(());
    };
    let mut draft = match read(into)? {
        Some(mut target) => {
            if !source.text.is_empty() {
                if target.text.is_empty() {
                    target.text = source.text;
                } else {
                    target.text = format!("{}\n{}", target.text, source.text);
                }
            }
            if target.reply.is_none() {
                target.reply = source.reply;
            }
            for mention in source.mentions {
                if !target
                    .mentions
                    .iter()
                    .any(|existing| existing.token == mention.token)
                {
                    target.mentions.push(mention);
                }
            }
            target.updated_at = target.updated_at.max(source.updated_at);
            target
        }
        None => source,
    };
    draft.updated_at = draft.updated_at.max(0);
    conn.prepare_cached(
        "INSERT INTO drafts (chat_id, text, reply_json, mentions_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (chat_id) DO UPDATE SET
             text = excluded.text,
             reply_json = excluded.reply_json,
             mentions_json = excluded.mentions_json,
             updated_at = excluded.updated_at",
    )?
    .execute(params![
        &into.0,
        &draft.text,
        draft.reply.as_ref().map(to_json).transpose()?,
        (!draft.mentions.is_empty())
            .then(|| to_json(&draft.mentions))
            .transpose()?,
        draft.updated_at,
    ])?;
    conn.prepare_cached("DELETE FROM drafts WHERE chat_id = ?1")?
        .execute([&from.0])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn draft_round_trips_and_old_rows_deserialize_with_defaults() {
        let store = store();
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let draft = ChatDraft {
            text: "hello @Ada".into(),
            reply: Some(QuotedMessage {
                message_id: MessageId::new("m1"),
                sender_name: "Ada".into(),
                preview: "Hi".into(),
                thumbnail_path: None,
                remote_jid: None,
                from_me: false,
            }),
            mentions: vec![DraftMention {
                label: "Ada".into(),
                token: "15550002222".into(),
                mention: Mention {
                    token: "15550002222".into(),
                    user: Some(UserId::new("15550002222@s.whatsapp.net")),
                    wire: Some("15550002222@s.whatsapp.net".into()),
                },
            }],
            updated_at: 100,
        };
        store.save_draft(&chat, &draft).unwrap();
        assert_eq!(store.get_draft(&chat).unwrap(), Some(draft.clone()));
        let listed = store.list_drafts().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].chat_id, chat);
        assert_eq!(listed[0].draft, draft);

        store
            .conn()
            .execute(
                "INSERT INTO drafts (chat_id, text, reply_json, mentions_json, updated_at)
                 VALUES ('old', 'legacy', NULL, NULL, 5)",
                [],
            )
            .unwrap();
        assert_eq!(
            store.get_draft(&ChatId::new("old")).unwrap().unwrap().text,
            "legacy"
        );

        let mut empty = draft.clone();
        empty.text.clear();
        empty.reply = None;
        empty.mentions.clear();
        store.save_draft(&ChatId::new("empty"), &empty).unwrap();
        assert!(
            store
                .list_drafts()
                .unwrap()
                .iter()
                .all(|entry| entry.chat_id != ChatId::new("empty"))
        );
        assert!(store.delete_draft(&chat).unwrap());
        assert!(!store.delete_draft(&chat).unwrap());
        assert!(store.get_draft(&chat).unwrap().is_none());
    }
}
