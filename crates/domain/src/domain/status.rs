use serde::{Deserialize, Serialize};

use super::ids::{MessageId, UserId};
use super::media::MediaMeta;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextStatusDuration {
    #[default]
    Never,
    Hours24,
    Days3,
    Week1,
    Month1,
}

impl TextStatusDuration {
    pub const ALL: [Self; 5] = [
        Self::Never,
        Self::Hours24,
        Self::Days3,
        Self::Week1,
        Self::Month1,
    ];

    pub fn duration_secs(self) -> Option<u64> {
        match self {
            Self::Never => None,
            Self::Hours24 => Some(24 * 3_600),
            Self::Days3 => Some(3 * 24 * 3_600),
            Self::Week1 => Some(7 * 24 * 3_600),
            Self::Month1 => Some(30 * 24 * 3_600),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::Hours24 => "24h",
            Self::Days3 => "3d",
            Self::Week1 => "1w",
            Self::Month1 => "1m",
        }
    }
}

pub const STATUS_TTL_SECS: i64 = 86_400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StatusContent {
    Text {
        text: String,
        background_argb: u32,
        font: i32,
    },
    Image {
        media: MediaMeta,
        caption: Option<String>,
    },
    Video {
        media: MediaMeta,
        caption: Option<String>,
        duration_secs: Option<u32>,
    },
}

impl StatusContent {
    pub fn media(&self) -> Option<&MediaMeta> {
        match self {
            Self::Image { media, .. } | Self::Video { media, .. } => Some(media),
            Self::Text { .. } => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaMeta> {
        match self {
            Self::Image { media, .. } | Self::Video { media, .. } => Some(media),
            Self::Text { .. } => None,
        }
    }

    pub fn caption(&self) -> Option<&str> {
        match self {
            Self::Image { caption, .. } | Self::Video { caption, .. } => {
                caption.as_deref().filter(|text| !text.trim().is_empty())
            }
            Self::Text { .. } => None,
        }
    }

    pub fn preview(&self) -> String {
        match self {
            Self::Text { text, .. } => text.split_whitespace().collect::<Vec<_>>().join(" "),
            Self::Image { caption, .. } => caption
                .clone()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| "Photo".to_owned()),
            Self::Video { caption, .. } => caption
                .clone()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| "Video".to_owned()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusAudienceMode {
    #[default]
    Contacts,
    ContactsExcept,
    OnlyWith,
}

impl StatusAudienceMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contacts => "My contacts",
            Self::ContactsExcept => "My contacts except…",
            Self::OnlyWith => "Only share with…",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusAudience {
    #[serde(default)]
    pub mode: StatusAudienceMode,
    #[serde(default)]
    pub users: Vec<UserId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusAudienceChoice {
    #[default]
    PhoneSetting,
    Custom(StatusAudience),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusAudienceSync {
    #[default]
    Unknown,
    Known(StatusAudience),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusViewerEntry {
    pub user_id: UserId,
    pub name: String,
    pub avatar_path: Option<std::path::PathBuf>,
    #[serde(default)]
    pub viewed_at: Option<i64>,
    #[serde(default)]
    pub reaction: Option<String>,
    #[serde(default)]
    pub reacted_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusItem {
    pub id: MessageId,
    pub author: UserId,
    pub author_name: String,
    #[serde(default)]
    pub wire_author: Option<String>,
    pub outgoing: bool,
    pub timestamp: i64,
    pub content: StatusContent,
    pub viewed: bool,
    #[serde(default, skip_serializing)]
    pub raw_proto: Option<Vec<u8>>,
    #[serde(default)]
    pub audience: Option<StatusAudience>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArchivedStatus {
    pub status: StatusItem,
    pub viewers: Vec<StatusViewerEntry>,
}

impl ArchivedStatus {
    pub fn likes(&self) -> usize {
        self.viewers
            .iter()
            .filter(|viewer| {
                viewer
                    .reaction
                    .as_deref()
                    .is_some_and(|emoji| !emoji.trim().is_empty())
            })
            .count()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusAuthorGroup {
    pub author: UserId,
    pub author_name: String,
    pub avatar_path: Option<std::path::PathBuf>,
    pub is_own: bool,
    pub muted: bool,
    pub items: Vec<StatusItem>,
    pub latest_timestamp: i64,
    pub unviewed_count: usize,
}

impl StatusAuthorGroup {
    pub fn first_unviewed(&self) -> Option<&StatusItem> {
        self.items.iter().find(|item| !item.viewed)
    }
}
