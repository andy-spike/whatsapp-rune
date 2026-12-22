use rusqlite::params;

use super::SqliteChatStore;
use super::expiry::not_expired_sql;
use super::message_query::message_from_row;
use super::schema::MESSAGE_COLUMNS;
use crate::domain::{ChatId, MessageItem};
use crate::storage::Result;

const EXPORT_EXCLUDED_SQL: &str = "(view_once = 1 OR (ephemeral_expiration > 0 AND kind_json NOT LIKE '{\"System\"%' AND kind_json NOT LIKE '{\"Call\"%'))";

fn export_filter_sql(now: i64) -> String {
    let filter = not_expired_sql("", now);
    format!("view_once = 0 AND ephemeral_expiration = 0 AND {filter}")
}

const EXPORT_PAGE_SIZE: i64 = 200;

pub(super) fn stream_export_messages(
    store: &SqliteChatStore,
    chat: &ChatId,
    now: i64,
    visitor: &mut dyn FnMut(MessageItem) -> Result<bool>,
) -> Result<()> {
    let filter = export_filter_sql(now);
    let mut after: Option<(i64, i64)> = None;
    loop {
        let page: Vec<(MessageItem, i64)> = {
            let conn = store.read_conn();
            let mut page = Vec::new();
            match after {
                Some((timestamp, row_id)) => {
                    let sql = format!(
                        "SELECT {MESSAGE_COLUMNS}, row_id FROM messages
                         WHERE chat_id = ?1 AND {filter}
                           AND (timestamp, row_id) > (?2, ?3)
                         ORDER BY timestamp ASC, row_id ASC LIMIT ?4"
                    );
                    let mut stmt = conn.prepare_cached(&sql)?;
                    let mut rows = stmt.query(params![
                        chat.0,
                        timestamp,
                        row_id,
                        EXPORT_PAGE_SIZE
                    ])?;
                    while let Some(row) = rows.next()? {
                        page.push((message_from_row(row)?, row.get::<_, i64>(22)?));
                    }
                }
                None => {
                    let sql = format!(
                        "SELECT {MESSAGE_COLUMNS}, row_id FROM messages
                         WHERE chat_id = ?1 AND {filter}
                         ORDER BY timestamp ASC, row_id ASC LIMIT ?2"
                    );
                    let mut stmt = conn.prepare_cached(&sql)?;
                    let mut rows = stmt.query(params![chat.0, EXPORT_PAGE_SIZE])?;
                    while let Some(row) = rows.next()? {
                        page.push((message_from_row(row)?, row.get::<_, i64>(22)?));
                    }
                }
            }
            page
        };
        if page.is_empty() {
            break;
        }
        let fetched = page.len();
        let next_after = page.last().map(|(message, row_id)| (message.timestamp, *row_id));
        for (message, _) in page {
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

pub(super) fn count_export_messages(
    store: &SqliteChatStore,
    chat: &ChatId,
    now: i64,
) -> Result<u64> {
    let filter = export_filter_sql(now);
    let sql = format!("SELECT COUNT(*) FROM messages WHERE chat_id = ?1 AND {filter}");
    let count: i64 = store
        .read_conn()
        .query_row(&sql, params![chat.0], |row| row.get(0))?;
    Ok(count.max(0) as u64)
}

pub(super) fn count_export_excluded(store: &SqliteChatStore, chat: &ChatId) -> Result<u64> {
    let sql = format!("SELECT COUNT(*) FROM messages WHERE chat_id = ?1 AND {EXPORT_EXCLUDED_SQL}");
    let count: i64 = store
        .read_conn()
        .query_row(&sql, params![chat.0], |row| row.get(0))?;
    Ok(count.max(0) as u64)
}
