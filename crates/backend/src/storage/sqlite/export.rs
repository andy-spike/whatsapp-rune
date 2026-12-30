use rusqlite::params;

use super::SqliteChatStore;
use super::expiry::not_expired_sql;
use super::message_query::message_from_row;
use super::schema::MESSAGE_COLUMNS;
use crate::domain::{ChatId, MessageItem};
use crate::storage::Result;

const EXPORT_EXCLUDED_SQL: &str = "(view_once = 1 OR ephemeral_expiration > 0)";

fn export_filter_sql(now: i64) -> String {
    let filter = not_expired_sql("", now);
    format!("view_once = 0 AND ephemeral_expiration = 0 AND {filter}")
}

const EXPORT_PAGE_SIZE: i64 = 200;

impl SqliteChatStore {
    pub fn stream_export_messages(
        &self,
        chat: &ChatId,
        now: i64,
        visitor: &mut dyn FnMut(MessageItem) -> Result<bool>,
    ) -> Result<()> {
        let filter = export_filter_sql(now);
        let mut after: Option<(i64, i64, String)> = None;
        loop {
            let page: Vec<MessageItem> = {
                let conn = self.read_conn();
                let mut page = Vec::new();
                match &after {
                    Some((timestamp, seq, id)) => {
                        let sql = format!(
                            "SELECT {MESSAGE_COLUMNS} FROM messages
                             WHERE chat_id = ?1 AND {filter}
                               AND (timestamp, seq, id) > (?2, ?3, ?4)
                             ORDER BY timestamp ASC, seq ASC, id ASC LIMIT ?5"
                        );
                        let mut stmt = conn.prepare_cached(&sql)?;
                        let mut rows = stmt.query(params![
                            chat.0,
                            timestamp,
                            seq,
                            id,
                            EXPORT_PAGE_SIZE
                        ])?;
                        while let Some(row) = rows.next()? {
                            page.push(message_from_row(row)?);
                        }
                    }
                    None => {
                        let sql = format!(
                            "SELECT {MESSAGE_COLUMNS} FROM messages
                             WHERE chat_id = ?1 AND {filter}
                             ORDER BY timestamp ASC, seq ASC, id ASC LIMIT ?2"
                        );
                        let mut stmt = conn.prepare_cached(&sql)?;
                        let mut rows = stmt.query(params![chat.0, EXPORT_PAGE_SIZE])?;
                        while let Some(row) = rows.next()? {
                            page.push(message_from_row(row)?);
                        }
                    }
                }
                super::message_query::hide_expired_quotes(&conn, &mut page, now)?;
                page
            };
            if page.is_empty() {
                break;
            }
            let fetched = page.len();
            let next_after = page
                .last()
                .map(|message| (message.timestamp, message.seq, message.id.0.clone()));
            for message in page {
                if !visitor(message)? {
                    return Ok(());
                }
            }
            after = next_after;
            if fetched < EXPORT_PAGE_SIZE as usize {
                break;
            }
        }
        Ok(())
    }

    pub fn count_export_messages(&self, chat: &ChatId, now: i64) -> Result<u64> {
        let filter = export_filter_sql(now);
        let sql = format!("SELECT COUNT(*) FROM messages WHERE chat_id = ?1 AND {filter}");
        let count: i64 = self
            .read_conn()
            .query_row(&sql, params![chat.0], |row| row.get(0))?;
        Ok(count.max(0) as u64)
    }

    pub fn count_export_excluded(&self, chat: &ChatId) -> Result<u64> {
        let sql = format!("SELECT COUNT(*) FROM messages WHERE chat_id = ?1 AND {EXPORT_EXCLUDED_SQL}");
        let count: i64 = self
            .read_conn()
            .query_row(&sql, params![chat.0], |row| row.get(0))?;
        Ok(count.max(0) as u64)
    }
}
