use std::sync::OnceLock;

use linkify::{LinkFinder, LinkKind};

fn url_finder() -> &'static LinkFinder {
    static FINDER: OnceLock<LinkFinder> = OnceLock::new();
    FINDER.get_or_init(|| {
        let mut finder = LinkFinder::new();
        finder.kinds(&[LinkKind::Url]);
        finder.url_must_have_scheme(false);
        finder
    })
}
use serde::{Deserialize, Serialize};

use super::ids::{ChatId, MessageId};
use super::message_parts::LinkPreview;
use super::messages::{MessageItem, MessageKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SearchMediaFilter {
    Photos,
    Videos,
    Links,
    Gifs,
    Audio,
    Documents,
    Polls,
}

impl SearchMediaFilter {
    pub const ALL: [Self; 7] = [
        Self::Photos,
        Self::Videos,
        Self::Links,
        Self::Gifs,
        Self::Audio,
        Self::Documents,
        Self::Polls,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Photos => "Photos",
            Self::Videos => "Videos",
            Self::Links => "Links",
            Self::Gifs => "GIFs",
            Self::Audio => "Audio",
            Self::Documents => "Docs",
            Self::Polls => "Polls",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Photos => "photos",
            Self::Videos => "videos",
            Self::Links => "links",
            Self::Gifs => "gifs",
            Self::Audio => "audio",
            Self::Documents => "docs",
            Self::Polls => "polls",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|filter| filter.as_str() == value)
    }

    pub fn matches(self, message: &MessageItem) -> bool {
        self.matches_kind(
            &message.kind,
            message.link_preview.as_ref(),
            message.deleted,
        )
    }

    pub fn matches_kind(
        self,
        kind: &MessageKind,
        link_preview: Option<&LinkPreview>,
        deleted: bool,
    ) -> bool {
        if deleted {
            return false;
        }
        match self {
            Self::Photos => {
                (matches!(kind, MessageKind::Image { .. })
                    || kind
                        .media()
                        .is_some_and(|media| media.mime_type.starts_with("image/")))
                    && !kind.is_gif()
            }
            Self::Videos => {
                (matches!(kind, MessageKind::Video { .. })
                    || kind
                        .media()
                        .is_some_and(|media| media.mime_type.starts_with("video/")))
                    && !kind.is_gif()
            }
            Self::Links => {
                link_preview.is_some_and(|preview| !preview.url.trim().is_empty())
                    || kind
                        .searchable_text()
                        .is_some_and(|text| !extract_urls(&text).is_empty())
            }
            Self::Gifs => kind.is_gif(),
            Self::Audio => matches!(kind, MessageKind::Audio { .. }),
            Self::Documents => {
                matches!(kind, MessageKind::Document { .. })
                    || kind.media().is_some_and(|media| {
                        !media.mime_type.starts_with("image/")
                            && !media.mime_type.starts_with("video/")
                    })
            }
            Self::Polls => matches!(kind, MessageKind::Poll { .. }),
        }
    }
}

pub fn extract_urls(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || (!trimmed.contains('.') && !trimmed.contains("://")) {
        return Vec::new();
    }
    let finder = url_finder();
    let mut urls = Vec::new();
    for link in finder.links(trimmed) {
        let url = link
            .as_str()
            .trim()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
        if url.is_empty() || !url.contains('.') {
            continue;
        }
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("http://")
            && !lower.starts_with("https://")
            && !lower.starts_with("www.")
        {
            let host = lower.split(['/', '?', '#']).next().unwrap_or(&lower);
            let tld = host.rsplit('.').next().unwrap_or("");
            const FILE_EXTENSIONS: [&str; 24] = [
                "pdf", "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "txt", "md", "csv",
                "doc", "docx", "xls", "xlsx", "ppt", "pptx", "zip", "rar", "mp3", "mp4", "mov",
                "avi", "mkv",
            ];
            if FILE_EXTENSIONS.contains(&tld) {
                continue;
            }
        }
        if !urls.iter().any(|existing| existing == url) {
            urls.push(url.to_owned());
        }
    }
    urls
}

pub fn message_urls(message: &MessageItem) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(preview) = &message.link_preview {
        let url = preview
            .url
            .trim()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
        if !url.is_empty() {
            urls.push(url.to_owned());
        }
    }
    if let Some(text) = message.kind.searchable_text() {
        for url in extract_urls(&text) {
            if !urls.iter().any(|existing| existing == &url) {
                urls.push(url);
            }
        }
    }
    urls
}

pub fn message_has_url(message: &MessageItem) -> bool {
    !message_urls(message).is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub chat_id: ChatId,
    pub chat_title: String,
    pub message_id: MessageId,
    pub sender_name: String,
    pub timestamp: i64,
    pub snippet: String,
    pub highlights: Vec<(usize, usize)>,
}
