use std::path::PathBuf;

use super::ids::{ChatId, MessageId};

pub const LARGE_FILE_THRESHOLD_BYTES: u64 = 5_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StorageMediaRef {
    pub chat_id: ChatId,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageChatEntry {
    pub chat_id: ChatId,
    pub title: String,
    pub size_bytes: u64,
    pub file_count: u32,
    pub irreplaceable_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageFileEntry {
    pub chat_id: ChatId,
    pub chat_title: String,
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    pub irreplaceable: bool,
    pub message_count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageOverview {
    pub total_cache_bytes: u64,
    pub chats: Vec<StorageChatEntry>,
    pub large_files: Vec<StorageFileEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageChatFiles {
    pub chat_id: ChatId,
    pub title: String,
    pub files: Vec<StorageFileEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaReference {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub local_path: Option<PathBuf>,
    pub thumbnail_path: Option<PathBuf>,
    pub irreplaceable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClearedMedia {
    pub messages: Vec<MessageId>,
    pub queued_paths: Vec<PathBuf>,
}
