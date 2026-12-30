use std::path::PathBuf;

use sha2::{Digest, Sha256};

use crate::domain::{ChatId, MessageId, MessageItem, ReceiptState, UserId};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn fts5_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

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
    #[error("messages could not be backed up before updating the database: {0}")]
    Backup(String),
    #[error("stored data is corrupt: {0}")]
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WipeFlags {
    pub wipe_db: bool,
    pub wipe_session: bool,
    pub wipe_media: bool,
}

impl WipeFlags {
    pub fn any(self) -> bool {
        self.wipe_db || self.wipe_session || self.wipe_media
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountOwner {
    pub pn: Option<String>,
    pub lid: Option<String>,
}

impl AccountOwner {
    pub fn is_empty(&self) -> bool {
        self.pn.as_deref().is_none_or(str::is_empty)
            && self.lid.as_deref().is_none_or(str::is_empty)
    }

    pub fn matches(&self, pn: Option<&str>, lid: Option<&str>) -> bool {
        let pn_match = match (self.pn.as_deref(), pn) {
            (Some(existing), Some(incoming)) => !existing.is_empty() && existing == incoming,
            _ => false,
        };
        let lid_match = match (self.lid.as_deref(), lid) {
            (Some(existing), Some(incoming)) => !existing.is_empty() && existing == incoming,
            _ => false,
        };
        pn_match || lid_match
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PendingMutationKind {
    Edit {
        body: String,
    },
    Revoke {
        admin: bool,
    },
    React {
        emoji: String,
    },
    PollVote {
        enc_payload: Vec<u8>,
        enc_iv: Vec<u8>,
        voter_wire: String,
    },
    EventResponse {
        enc_payload: Vec<u8>,
        enc_iv: Vec<u8>,
        responder_wire: String,
    },
    Receipt {
        receipt: ReceiptState,
        played: bool,
    },
    ReadSelf,
    PlayedSelf,
    Star {
        starred: bool,
    },
    DeleteForMe,
    MessageLabel {
        label_id: String,
        labeled: bool,
    },
    Keep {
        keep: bool,
        admin: bool,
    },
    EventEdit {
        name: String,
        description: Option<String>,
        start_time: i64,
        end_time: Option<i64>,
        location_name: Option<String>,
        location_address: Option<String>,
        join_link: Option<String>,
        canceled: bool,
        extra_guests_allowed: bool,
    },
}

mod double_option_i64 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<Option<i64>>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match value {
            Some(inner) => serializer.serialize_some(inner),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Option<Option<i64>>, D::Error> {
        Option::<i64>::deserialize(deserializer).map(Some)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredChatFlags {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "double_option_i64"
    )]
    pub muted_until: Option<Option<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

impl StoredChatFlags {
    pub fn merge_with(&mut self, incoming: Self) {
        self.pinned = incoming.pinned.or(self.pinned);
        self.muted_until = incoming.muted_until.or(self.muted_until);
        self.archived = incoming.archived.or(self.archived);
        self.favorite = incoming.favorite.or(self.favorite);
        self.locked = incoming.locked.or(self.locked);
    }

    pub fn is_empty(&self) -> bool {
        self.pinned.is_none()
            && self.muted_until.is_none()
            && self.archived.is_none()
            && self.favorite.is_none()
            && self.locked.is_none()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpiredMessage {
    pub row_id: i64,
    pub message: MessageItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFileDelete {
    pub path: PathBuf,
    pub queued_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDeleteFile {
    pub path: PathBuf,
    pub owner: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingMutation {
    pub chat_id: ChatId,
    pub target_id: MessageId,
    pub author_id: UserId,
    pub from_me: bool,
    pub timestamp: i64,
    pub kind: PendingMutationKind,
}

pub type UnindexedMediaRawRow = (i64, ChatId, MessageId, Vec<u8>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaShaSibling {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub local_path: Option<PathBuf>,
    pub raw_proto: Option<Vec<u8>>,
    pub timestamp: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryExistingUpdate {
    pub id: MessageId,
    pub timestamp: Option<i64>,
    pub mark_deleted: bool,
    pub mark_starred: bool,
    pub receipt: Option<ReceiptState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedHistoryKey {
    pub chat: String,
    pub sender: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StagedHistoryMeta {
    pub sync_type: Option<i32>,
    pub chunk_order: Option<u32>,
    pub progress: Option<u32>,
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedHistoryNotification {
    pub key: StagedHistoryKey,
    pub notification: Vec<u8>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedHistoryChunk {
    pub key: StagedHistoryKey,
    pub meta: StagedHistoryMeta,
    pub compressed: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingScheduledEnvelope {
    pub reveal_key_id: String,
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub sender_id: UserId,
    pub sender_name: String,
    pub wire_sender: Option<String>,
    pub outgoing: bool,
    pub timestamp: i64,
    pub scheduled_at: i64,
    pub raw_proto: Vec<u8>,
    pub created_at: i64,
    pub ephemeral_expiration: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingScheduledReveal {
    pub reveal_key_id: String,
    pub chat_id: Option<ChatId>,
    pub reveal_key: Vec<u8>,
    pub scheduled_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OfflineMessageRangeKey {
    pub message_id: MessageId,
    pub from_me: bool,
    #[serde(default)]
    pub wire_sender: Option<String>,
    pub timestamp: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OfflineMessageRange {
    pub last_message_timestamp: i64,
    #[serde(default)]
    pub last_system_message_timestamp: Option<i64>,
    #[serde(default)]
    pub messages: Vec<OfflineMessageRangeKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingReadReceiptRow {
    pub id: i64,
    pub chat_id: ChatId,
    pub sender_jid: Option<String>,
    pub message_ids: Vec<String>,
    pub message_range: Option<OfflineMessageRange>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OfflineActionKind {
    SendMessage {
        message_id: MessageId,
        #[serde(default)]
        handed_to_socket: bool,
    },
    DeleteMessageForMe {
        message_id: MessageId,
        timestamp: i64,
        from_me: bool,
        wire_sender: Option<String>,
    },
    ClearChat {
        delete_starred: bool,
    },
    DeleteChat,
    SetStarred {
        message_id: MessageId,
        starred: bool,
        from_me: bool,
        wire_sender: Option<String>,
    },
    CancelScheduled {
        message_id: MessageId,
        reveal_key_id: String,
    },
    MarkPlayed {
        message_id: MessageId,
        sender_jid: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineQueueItem {
    pub id: i64,
    pub chat_id: ChatId,
    pub kind: OfflineActionKind,
    pub message_range: Option<OfflineMessageRange>,
    pub attempts: u32,
    pub created_at: i64,
    pub last_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::fts5_query;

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
