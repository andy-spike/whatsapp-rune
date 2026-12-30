use rusqlite::params;

use super::SqliteChatStore;
use super::expiry::not_expired_sql;
use super::message_query::message_from_row;
use super::schema::MESSAGE_COLUMNS;
use super::sql::{query_rows, sql_limit};
use crate::domain::{
    MediaViewCursor, MediaViewFilter, MediaViewPage, MediaViewSort, MessageItem,
    media_view_matches,
};
use crate::storage::Result;

pub(super) const GLOBAL_MEDIA_FILTER_SQL: &str = "(m.kind_json LIKE '{\"Image\"%' OR m.kind_json LIKE '{\"Video\"%' OR m.kind_json LIKE '{\"Document\"%' OR m.link_preview_json IS NOT NULL OR m.kind_json LIKE '%http%')";

pub(super) const GLOBAL_MEDIA_SIZE_SQL: &str = "COALESCE(CAST(json_extract(m.kind_json, '$.Image.media.size_bytes') AS INTEGER), CAST(json_extract(m.kind_json, '$.Video.media.size_bytes') AS INTEGER), CAST(json_extract(m.kind_json, '$.Document.media.size_bytes') AS INTEGER), 0)";

fn filter_sql(filter: MediaViewFilter) -> &'static str {
    match filter {
        MediaViewFilter::All => "1",
        MediaViewFilter::Photos => "m.kind_json LIKE '{\"Image\"%'",
        MediaViewFilter::Videos => "m.kind_json LIKE '{\"Video\"%'",
        MediaViewFilter::Documents => "m.kind_json LIKE '{\"Document\"%'",
        MediaViewFilter::Links => "(m.link_preview_json IS NOT NULL OR m.kind_json LIKE '%http%')",
    }
}

fn expired_sql(now: i64) -> String {
    not_expired_sql("m.", now)
}

fn cursor_clause(sort: MediaViewSort, has_cursor: bool) -> String {
    if !has_cursor {
        return match sort {
            MediaViewSort::Largest => format!(" AND {GLOBAL_MEDIA_SIZE_SQL} >= ?1"),
            MediaViewSort::Newest | MediaViewSort::Oldest => " AND m.timestamp >= ?1".to_owned(),
        };
    }
    match sort {
        MediaViewSort::Newest => {
            " AND m.timestamp >= ?1 AND (m.timestamp, m.seq, m.id, m.chat_id) < (?2, ?3, ?4, ?5)".to_owned()
        }
        MediaViewSort::Oldest => {
            " AND m.timestamp >= ?1 AND (m.timestamp, m.seq, m.id, m.chat_id) > (?2, ?3, ?4, ?5)".to_owned()
        }
        MediaViewSort::Largest => format!(
            " AND {GLOBAL_MEDIA_SIZE_SQL} >= ?1 AND ({GLOBAL_MEDIA_SIZE_SQL} < ?2 OR ({GLOBAL_MEDIA_SIZE_SQL} = ?2 AND (m.timestamp, m.seq, m.id, m.chat_id) < (?3, ?4, ?5, ?6)))"
        ),
    }
}

fn order_sql(sort: MediaViewSort) -> String {
    match sort {
        MediaViewSort::Newest => {
            "m.timestamp DESC, m.seq DESC, m.id DESC, m.chat_id DESC".to_owned()
        }
        MediaViewSort::Oldest => "m.timestamp ASC, m.seq ASC, m.id ASC, m.chat_id ASC".to_owned(),
        MediaViewSort::Largest => format!(
            "{GLOBAL_MEDIA_SIZE_SQL} DESC, m.timestamp DESC, m.seq DESC, m.id DESC, m.chat_id DESC"
        ),
    }
}

pub(super) fn global_media_query_sql(
    now: i64,
    filter: MediaViewFilter,
    sort: MediaViewSort,
    has_cursor: bool,
    limit_placeholder: &str,
) -> String {
    let expired = expired_sql(now);
    format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages m
         WHERE m.deleted = 0 AND m.view_once = 0
           AND {GLOBAL_MEDIA_FILTER_SQL}
           AND {} AND {expired}
           AND NOT EXISTS (
               SELECT 1 FROM chats c WHERE c.id = m.chat_id AND c.is_locked = 1
           ){}
         ORDER BY {}
         LIMIT {limit_placeholder}",
        filter_sql(filter),
        cursor_clause(sort, has_cursor),
        order_sql(sort),
    )
}

fn query_page(
    store: &SqliteChatStore,
    filter: MediaViewFilter,
    sort: MediaViewSort,
    cursor: Option<&MediaViewCursor>,
    batch: usize,
    now: i64,
) -> Result<Vec<MessageItem>> {
    let limit_placeholder = match (sort, cursor.is_some()) {
        (MediaViewSort::Newest | MediaViewSort::Oldest, false) => "?2",
        (MediaViewSort::Newest | MediaViewSort::Oldest, true) => "?6",
        (MediaViewSort::Largest, false) => "?2",
        (MediaViewSort::Largest, true) => "?7",
    };
    let sql = global_media_query_sql(now, filter, sort, cursor.is_some(), limit_placeholder);
    let conn = store.read_conn();
    let mut rows = match (sort, cursor) {
        (MediaViewSort::Newest | MediaViewSort::Oldest, None) => query_rows(
            &conn,
            &sql,
            params![i64::MIN, sql_limit(batch)],
            message_from_row,
        ),
        (MediaViewSort::Newest | MediaViewSort::Oldest, Some(cursor)) => query_rows(
            &conn,
            &sql,
            params![
                i64::MIN,
                cursor.timestamp,
                cursor.seq,
                cursor.id.0,
                cursor.chat_id.0,
                sql_limit(batch)
            ],
            message_from_row,
        ),
        (MediaViewSort::Largest, None) => query_rows(
            &conn,
            &sql,
            params![0i64, sql_limit(batch)],
            message_from_row,
        ),
        (MediaViewSort::Largest, Some(cursor)) => query_rows(
            &conn,
            &sql,
            params![
                0i64,
                cursor.sort_value,
                cursor.timestamp,
                cursor.seq,
                cursor.id.0,
                cursor.chat_id.0,
                sql_limit(batch)
            ],
            message_from_row,
        ),
    }?;
    super::message_query::hide_expired_quotes(&conn, &mut rows, now)?;
    Ok(rows)
}

impl SqliteChatStore {
    pub fn list_global_media(
        &self,
        filter: MediaViewFilter,
        sort: MediaViewSort,
        before: Option<&MediaViewCursor>,
        limit: usize,
    ) -> Result<MediaViewPage> {
        if limit == 0 {
            return Ok(MediaViewPage::default());
        }
        let now = self.query_now();
        let batch = (limit + 8).clamp(64, 500);
        let mut cursor = before.cloned();
        let mut collected: Vec<MessageItem> = Vec::new();
        loop {
            let rows = query_page(self, filter, sort, cursor.as_ref(), batch, now)?;
            let fetched = rows.len();
            if fetched == 0 {
                break;
            }
            let mut last_cursor = None;
            for message in rows {
                last_cursor = Some(MediaViewCursor::for_message(&message, sort));
                if media_view_matches(&message, filter) {
                    collected.push(message);
                    if collected.len() > limit {
                        collected.truncate(limit);
                        return Ok(MediaViewPage {
                            messages: collected,
                            has_more: true,
                        });
                    }
                }
            }
            if fetched < batch {
                break;
            }
            cursor = last_cursor;
        }
        Ok(MediaViewPage {
            messages: collected,
            has_more: false,
        })
    }
}

#[cfg(test)]
mod tests;
