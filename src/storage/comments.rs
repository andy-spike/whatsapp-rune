use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::domain::{ChatId, CommentItem, MessageId};

pub const COMMENTS_FILE: &str = "comments.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommentCatalog {
    pub threads: Vec<CommentThread>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentThread {
    pub chat_id: ChatId,
    pub parent_message_id: MessageId,
    pub comments: Vec<CommentItem>,
}

fn unique_temp(dir: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    dir.join(format!(
        ".comments-{}-{nanos}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write_private(dir: &Path, dest: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = unique_temp(dir);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, dest));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

impl CommentCatalog {
    pub fn file_path(cache_dir: &Path) -> PathBuf {
        cache_dir.join(COMMENTS_FILE)
    }

    pub fn load(cache_dir: &Path) -> Self {
        let path = Self::file_path(cache_dir);
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut catalog) => {
                catalog.sanitize();
                catalog
            }
            Err(error) => {
                tracing::warn!(%error, "could not read the comment catalog");
                Self::default()
            }
        }
    }

    pub fn save(&self, cache_dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_private(cache_dir, &Self::file_path(cache_dir), &bytes)
    }

    pub fn wipe(cache_dir: &Path) {
        let path = Self::file_path(cache_dir);
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "could not remove cached comments"),
        }
    }

    fn sanitize(&mut self) {
        let mut threads: Vec<CommentThread> = Vec::new();
        for mut thread in self.threads.drain(..) {
            if thread.comments.is_empty() {
                continue;
            }
            normalize_comments(&mut thread.comments);
            if let Some(existing) = threads.iter_mut().find(|item| {
                item.chat_id == thread.chat_id
                    && item.parent_message_id == thread.parent_message_id
            }) {
                existing.comments.extend(thread.comments);
                normalize_comments(&mut existing.comments);
            } else {
                threads.push(thread);
            }
        }
        self.threads = threads;
    }

    pub fn upsert_comment(&mut self, comment: CommentItem) -> bool {
        let thread = match self.threads.iter_mut().find(|thread| {
            thread.chat_id == comment.chat_id
                && thread.parent_message_id == comment.parent_message_id
        }) {
            Some(thread) => thread,
            None => {
                let chat_id = comment.chat_id.clone();
                let parent_message_id = comment.parent_message_id.clone();
                self.threads.push(CommentThread {
                    chat_id,
                    parent_message_id,
                    comments: Vec::new(),
                });
                self.threads.last_mut().expect("thread was pushed")
            }
        };
        if let Some(existing) = thread.comments.iter_mut().find(|item| item.id == comment.id) {
            if *existing == comment {
                return false;
            }
            *existing = comment;
        } else {
            thread.comments.push(comment);
        }
        normalize_comments(&mut thread.comments);
        true
    }

    pub fn comments(&self, chat: &ChatId, parent_message_id: &MessageId) -> Vec<CommentItem> {
        self.threads
            .iter()
            .find(|thread| {
                &thread.chat_id == chat && &thread.parent_message_id == parent_message_id
            })
            .map(|thread| thread.comments.clone())
            .unwrap_or_default()
    }

    pub fn count(&self, chat: &ChatId, parent_message_id: &MessageId) -> usize {
        self.threads
            .iter()
            .find(|thread| {
                &thread.chat_id == chat && &thread.parent_message_id == parent_message_id
            })
            .map_or(0, |thread| thread.comments.len())
    }

    pub fn counts(&self, chat: &ChatId) -> Vec<(MessageId, usize)> {
        let mut counts: Vec<(MessageId, usize)> = self
            .threads
            .iter()
            .filter(|thread| &thread.chat_id == chat && !thread.comments.is_empty())
            .map(|thread| (thread.parent_message_id.clone(), thread.comments.len()))
            .collect();
        counts.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        counts
    }

    pub fn remove_chat(&mut self, chat: &ChatId) -> bool {
        let before = self.threads.len();
        self.threads.retain(|thread| &thread.chat_id != chat);
        self.threads.len() != before
    }
}

fn normalize_comments(comments: &mut Vec<CommentItem>) {
    let mut seen: HashSet<MessageId> = HashSet::new();
    comments.retain(|comment| seen.insert(comment.id.clone()));
    comments.sort_by(|a, b| {
        a.timestamp
            .cmp(&b.timestamp)
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::CommentCatalog;
    use crate::domain::{ChatId, CommentItem, MessageId, UserId};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "whatsapp-rune-comments-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn comment(chat: &str, parent: &str, id: &str, ts: i64, text: &str) -> CommentItem {
        CommentItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            parent_message_id: MessageId::new(parent),
            sender_id: UserId::new("ana@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: ts,
            text: text.into(),
        }
    }

    #[test]
    fn comments_persist_privately_deduplicate_and_sort_chronologically() {
        let dir = TestDir::new();
        let cache = dir.path();
        let chat = ChatId::new("1203630000@g.us");
        let parent = MessageId::new("post-1");
        let mut catalog = CommentCatalog::default();
        assert!(catalog.upsert_comment(comment(
            chat.as_str(),
            parent.as_str(),
            "c2",
            200,
            "later"
        )));
        assert!(catalog.upsert_comment(comment(
            chat.as_str(),
            parent.as_str(),
            "c1",
            100,
            "first"
        )));
        assert!(!catalog.upsert_comment(comment(
            chat.as_str(),
            parent.as_str(),
            "c1",
            100,
            "first"
        )));
        catalog.save(cache).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(CommentCatalog::file_path(cache))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let loaded = CommentCatalog::load(cache);
        let list = loaded.comments(&chat, &parent);
        assert_eq!(
            list.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            vec!["first", "later"]
        );
        assert_eq!(loaded.count(&chat, &parent), 2);
        assert_eq!(loaded.counts(&chat), vec![(parent.clone(), 2)]);
        assert_eq!(loaded.comments(&chat, &MessageId::new("none")).len(), 0);
        CommentCatalog::wipe(cache);
        assert!(!CommentCatalog::file_path(cache).exists());
        assert_eq!(CommentCatalog::load(cache).count(&chat, &parent), 0);
    }

    #[test]
    fn comment_catalog_removes_chat_threads_and_merges_duplicate_threads() {
        let dir = TestDir::new();
        let chat = ChatId::new("1203630000@g.us");
        let other = ChatId::new("1203630001@g.us");
        let parent = MessageId::new("post-1");
        let mut catalog = CommentCatalog::default();
        assert!(catalog.upsert_comment(comment(
            chat.as_str(),
            parent.as_str(),
            "c1",
            10,
            "one"
        )));
        assert!(catalog.upsert_comment(comment(
            chat.as_str(),
            parent.as_str(),
            "c2",
            20,
            "two"
        )));
        assert!(catalog.upsert_comment(comment(
            other.as_str(),
            parent.as_str(),
            "c3",
            30,
            "three"
        )));
        catalog.save(dir.path()).unwrap();
        let raw = std::fs::read_to_string(CommentCatalog::file_path(dir.path())).unwrap();
        let mut parsed: CommentCatalog = serde_json::from_str(&raw).unwrap();
        let duplicate = parsed.threads[0].clone();
        parsed.threads[0].comments.reverse();
        parsed.threads.push(duplicate);
        let merged = CommentCatalog {
            threads: parsed.threads,
        };
        let merged_raw = serde_json::to_vec(&merged).unwrap();
        std::fs::write(CommentCatalog::file_path(dir.path()), merged_raw).unwrap();
        let mut loaded = CommentCatalog::load(dir.path());
        assert_eq!(loaded.comments(&chat, &parent).len(), 2);
        assert_eq!(
            loaded
                .comments(&chat, &parent)
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        assert!(loaded.remove_chat(&other));
        assert_eq!(loaded.counts(&other).len(), 0);
        assert!(!loaded.remove_chat(&other));
    }
}
