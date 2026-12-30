use super::SqliteChatStore;
use rusqlite::params;

use crate::domain::QuickReply;
use crate::storage::Result;

impl SqliteChatStore {
    pub fn list_quick_replies(&self) -> Result<Vec<QuickReply>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT id, shortcut, message, keywords_json, count FROM quick_replies
             ORDER BY shortcut COLLATE NOCASE ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i32>(4)?,
            ))
        })?;
        let mut replies = Vec::new();
        for row in rows {
            let (id, shortcut, message, keywords_json, count) = row?;
            let keywords = serde_json::from_str(&keywords_json).unwrap_or_default();
            replies.push(QuickReply {
                id,
                shortcut,
                message,
                keywords,
                count,
            });
        }
        Ok(replies)
    }

    pub fn upsert_quick_reply(&self, reply: &QuickReply) -> Result<()> {
        let keywords_json = serde_json::to_string(&reply.keywords)?;
        self.conn()
            .prepare_cached(
                "INSERT OR REPLACE INTO quick_replies (id, shortcut, message, keywords_json, count)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![
                reply.id,
                reply.shortcut,
                reply.message,
                keywords_json,
                reply.count
            ])?;
        Ok(())
    }

    pub fn delete_quick_reply(&self, id: &str) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM quick_replies WHERE id = ?1")?
            .execute([id])?;
        Ok(())
    }
}
