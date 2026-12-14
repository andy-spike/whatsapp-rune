pub mod sqlite;
pub use sqlite::SqliteChatStore;

use std::path::Path;

use crate::domain::{
    AppSettings, ChatFilter, ChatId, ChatSummary, ContactInfo, GroupInfo, MediaStatus,
    MessageCursor, MessageId, MessageItem, Reaction, ReceiptState, SearchHit, UserId,
};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("could not encode or decode stored data: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("storage i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("stored data is corrupt: {0}")]
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

pub fn fts5_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

pub trait ChatStore: Send + Sync {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()>;
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>>;
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>>;
    fn delete_chat(&self, chat: &ChatId) -> Result<bool>;
    fn merge_chat_atomic(&self, from: &ChatId, into: &ChatId) -> Result<Option<(ChatSummary, bool)>>;
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize>;
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool>;
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool>;
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool>;
    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool>;

    fn upsert_message(&self, message: &MessageItem) -> Result<()>;
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()>;
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>>;
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool>;
    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool>;
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool>;
    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize>;
    fn fail_all_pending_outgoing(&self) -> Result<usize>;
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool>;
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool>;
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool>;
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>>;
    fn search_messages(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<SearchHit>>;

    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()>;
    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>>;
    fn upsert_group(&self, group: &GroupInfo) -> Result<()>;
    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>>;

    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool>;
    fn clear_media_path(&self, path: &Path) -> Result<usize>;

    fn load_settings(&self) -> Result<AppSettings>;
    fn save_settings(&self, settings: &AppSettings) -> Result<()>;

    fn clear_account_data(&self) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn bundled_sqlite_runs_fts5_with_safely_quoted_input() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE VIRTUAL TABLE m USING fts5(body, tokenize = 'unicode61 remove_diacritics 2');
             INSERT INTO m(body) VALUES ('Reunión mañana a las 5'), ('say \"hi\" OR NEAR(bye)');",
        )
        .unwrap();

        let search = |input: &str| -> Vec<String> {
            db.prepare("SELECT snippet(m, 0, '[', ']', '…', 8) FROM m WHERE m MATCH ?1")
                .unwrap()
                .query_map([fts5_query(input).unwrap()], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        assert_eq!(search("reunion man"), ["[Reunión] [mañana] a las 5"]);
        assert_eq!(search("\"hi\" OR").len(), 1);
        assert_eq!(search("NEAR(bye)").len(), 1);
        assert!(search("*").is_empty());
        assert_eq!(fts5_query("  "), None);
    }
}
