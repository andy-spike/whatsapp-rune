//! Local persistence contract for the app's own database (chats, messages, search, settings).
//!
//! Separate from `whatsapp-rust`'s `SqliteStore`, which keeps the protocol session in its own
//! file. The trait is synchronous: call it from the worker, never from the UI thread.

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

/// Turns free user input into a safe FTS5 `MATCH` expression: every word is quoted (so
/// operators are literal) and prefix-matched, all of them required. `None` for blank input.
pub fn fts5_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Conventions:
/// - Messages are keyed by `(ChatId, MessageId)`.
/// - `bool` results say whether the target row existed. A missing row is not an error.
/// - `ChatSummary::typing_users` is never persisted and reads back empty.
/// - Message writes do not touch chat rows: the caller maintains previews and unread counts.
/// - The search index follows every message write, edit and delete.
pub trait ChatStore: Send + Sync {
    /// Inserts or replaces the whole row.
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()>;
    /// Filtered by [`ChatFilter::matches`], ordered by [`ChatSummary::sort_key`].
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>>;
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>>;
    /// Also removes the chat's messages and their index entries.
    fn delete_chat(&self, chat: &ChatId) -> Result<bool>;
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool>;
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool>;
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool>;
    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool>;

    /// Inserts or replaces, including reactions. An existing receipt only moves forward
    /// ([`ReceiptState::advance`]), and stored media paths survive a replacement that lacks them.
    fn upsert_message(&self, message: &MessageItem) -> Result<()>;
    /// [`ChatStore::upsert_message`] for each, in one transaction (history sync).
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()>;
    /// Up to `limit` messages strictly older than `before` (newest page when `None`),
    /// returned oldest first.
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>>;
    /// Delete for me: removes the row.
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    /// Delete for everyone: keeps a tombstone with `deleted = true`, drops content from search.
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    /// Edit: replaces the text or caption and sets `edited`.
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool>;
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool>;
    /// One reaction per sender; an empty emoji removes it.
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool>;
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool>;
    /// The encoded `waproto` message, needed later to forward, quote or download.
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool>;
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>>;
    /// Full-text search over [`MessageKind::searchable_text`](crate::domain::MessageKind::searchable_text),
    /// newest first. `query` is raw user input (see [`fts5_query`]).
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

    /// Updates a message's media. `None` paths leave the stored ones unchanged.
    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool>;

    /// [`AppSettings::default`] when nothing was saved.
    fn load_settings(&self) -> Result<AppSettings>;
    fn save_settings(&self, settings: &AppSettings) -> Result<()>;

    /// Logout: removes every chat, message, contact and group. Keeps settings.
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
