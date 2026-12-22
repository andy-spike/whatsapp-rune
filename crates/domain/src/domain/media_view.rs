use super::ids::{ChatId, MessageId};
use super::messages::{MessageItem, MessageKind};
use super::search::message_urls;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MediaViewFilter {
    #[default]
    All,
    Photos,
    Videos,
    Documents,
    Links,
}

impl MediaViewFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Photos,
        Self::Videos,
        Self::Documents,
        Self::Links,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Photos => "Photos",
            Self::Videos => "Videos",
            Self::Documents => "Documents",
            Self::Links => "Links",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MediaViewSort {
    #[default]
    Newest,
    Oldest,
    Largest,
}

impl MediaViewSort {
    pub const ALL: [Self; 3] = [Self::Newest, Self::Oldest, Self::Largest];

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Largest => "Largest",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaViewCursor {
    pub sort_value: i64,
    pub timestamp: i64,
    pub seq: i64,
    pub id: MessageId,
    pub chat_id: ChatId,
}

impl MediaViewCursor {
    pub fn for_message(message: &MessageItem, sort: MediaViewSort) -> Self {
        Self {
            sort_value: match sort {
                MediaViewSort::Largest => media_view_item_size(message),
                MediaViewSort::Newest | MediaViewSort::Oldest => message.timestamp,
            },
            timestamp: message.timestamp,
            seq: message.seq,
            id: message.id.clone(),
            chat_id: message.chat_id.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaViewPage {
    pub messages: Vec<MessageItem>,
    pub has_more: bool,
}

pub fn media_view_item_size(message: &MessageItem) -> i64 {
    message
        .kind
        .media()
        .and_then(|media| media.size_bytes)
        .map_or(0, |size| size.min(i64::MAX as u64) as i64)
}

pub fn media_view_matches(message: &MessageItem, filter: MediaViewFilter) -> bool {
    if message.deleted || message.view_once {
        return false;
    }
    match filter {
        MediaViewFilter::All => {
            matches!(
                message.kind,
                MessageKind::Image { .. }
                    | MessageKind::Video { .. }
                    | MessageKind::Document { .. }
            ) || !message_urls(message).is_empty()
        }
        MediaViewFilter::Photos => matches!(message.kind, MessageKind::Image { .. }),
        MediaViewFilter::Videos => matches!(message.kind, MessageKind::Video { .. }),
        MediaViewFilter::Documents => matches!(message.kind, MessageKind::Document { .. }),
        MediaViewFilter::Links => !message_urls(message).is_empty(),
    }
}
