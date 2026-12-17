use std::cmp::Reverse;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(ChatId);
string_id!(MessageId);
string_id!(UserId);

pub const MUTED_FOREVER: i64 = i64::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    Direct,
    Group,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
    Archived,
}

impl ChatFilter {
    pub fn matches(self, chat: &ChatSummary) -> bool {
        match self {
            Self::All => !chat.archived,
            Self::Unread => !chat.archived && chat.unread_count > 0,
            Self::Groups => !chat.archived && chat.kind == ChatKind::Group,
            Self::Archived => chat.archived,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: ChatId,
    pub kind: ChatKind,
    pub title: String,
    pub avatar_path: Option<PathBuf>,
    pub initials: String,
    pub last_message_preview: String,
    #[serde(default)]
    pub last_sender: Option<String>,
    #[serde(default)]
    pub last_media: Option<MediaPreview>,
    pub last_message_ts: i64,
    pub last_message_outgoing: bool,
    pub last_receipt: Option<ReceiptState>,
    pub unread_count: u32,
    pub pinned: bool,
    pub muted_until: Option<i64>,
    pub archived: bool,
    pub typing_users: Vec<String>,
}

impl ChatSummary {
    pub fn sort_key(&self) -> (Reverse<bool>, Reverse<i64>, &ChatId) {
        (
            Reverse(self.pinned),
            Reverse(self.last_message_ts),
            &self.id,
        )
    }

    pub fn is_muted(&self, now: i64) -> bool {
        self.muted_until.is_some_and(|until| until > now)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageItem {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub sender_id: UserId,
    pub sender_name: String,
    pub outgoing: bool,
    pub timestamp: i64,
    pub kind: MessageKind,
    pub reply_to: Option<QuotedMessage>,
    pub reactions: Vec<Reaction>,
    pub receipt: ReceiptState,
    pub edited: bool,
    pub deleted: bool,
    pub starred: bool,
    #[serde(default)]
    pub forwarded: bool,
    #[serde(default)]
    pub mentions: Vec<Mention>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub token: String,
    pub user: Option<UserId>,
    pub wire: Option<String>,
}

impl Mention {
    pub fn everyone(token: &str) -> Self {
        Self {
            token: token.to_owned(),
            user: None,
            wire: None,
        }
    }
}

impl MessageItem {
    pub fn cursor(&self) -> MessageCursor {
        MessageCursor {
            timestamp: self.timestamp,
            id: self.id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageCursor {
    pub timestamp: i64,
    pub id: MessageId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MessageKind {
    Text(String),
    Image {
        media: MediaMeta,
        caption: Option<String>,
    },
    Video {
        media: MediaMeta,
        caption: Option<String>,
        duration_secs: Option<u32>,
        #[serde(default)]
        gif_playback: bool,
    },
    Audio {
        media: MediaMeta,
        duration_secs: Option<u32>,
        ptt: bool,
        waveform: Vec<u8>,
    },
    Document {
        media: MediaMeta,
        file_name: String,
        caption: Option<String>,
    },
    Sticker {
        media: MediaMeta,
        #[serde(default)]
        sound: Option<StickerSound>,
    },
    System(String),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaPreview {
    Photo,
    Video,
    Voice,
    Audio,
    Document,
    Sticker,
}

impl MediaPreview {
    pub fn of(message: &MessageItem) -> Option<Self> {
        if message.deleted {
            return None;
        }
        match &message.kind {
            MessageKind::Image { .. } => Some(Self::Photo),
            MessageKind::Video { .. } => Some(Self::Video),
            MessageKind::Audio { ptt: true, .. } => Some(Self::Voice),
            MessageKind::Audio { .. } => Some(Self::Audio),
            MessageKind::Document { .. } => Some(Self::Document),
            MessageKind::Sticker { .. } => Some(Self::Sticker),
            MessageKind::Text(_) | MessageKind::System(_) | MessageKind::Unavailable => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Video => "video",
            Self::Voice => "voice",
            Self::Audio => "audio",
            Self::Document => "document",
            Self::Sticker => "sticker",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Photo,
            Self::Video,
            Self::Voice,
            Self::Audio,
            Self::Document,
            Self::Sticker,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
    }
}

pub fn last_sender_of(message: &MessageItem) -> Option<String> {
    let system = matches!(message.kind, MessageKind::System(_));
    let name = message.sender_name.trim();
    (!message.outgoing && !system && !name.is_empty()).then(|| name.to_owned())
}

pub fn first_name(full: &str) -> &str {
    let name = full.trim().trim_start_matches('~').trim_start();
    if name.starts_with(|c: char| c == '+' || c.is_ascii_digit()) {
        return name;
    }
    name.split_whitespace().next().unwrap_or(name)
}

pub fn full_avatar_path(avatar: &Path) -> PathBuf {
    let is_full = avatar
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with(".full"));
    if is_full {
        avatar.to_path_buf()
    } else {
        avatar.with_extension("full.jpg")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StickerSound {
    pub mime_type: String,
    pub duration_secs: Option<u32>,
}

impl StickerSound {
    pub fn path_beside(&self, sticker: &Path) -> PathBuf {
        let subtype = self
            .mime_type
            .split(';')
            .next()
            .and_then(|m| m.split('/').nth(1))
            .unwrap_or("")
            .trim();
        let extension = match subtype {
            "mp4" | "m4a" | "x-m4a" => "m4a",
            "mpeg" | "mp3" => "mp3",
            "aac" => "aac",
            "wav" | "x-wav" => "wav",
            "webm" => "webm",
            _ => "ogg",
        };
        sticker.with_extension(format!("sound.{extension}"))
    }
}

pub const UNAVAILABLE_TEXT: &str = "Waiting for this message. This may take a while.";

impl MessageKind {
    pub fn media(&self) -> Option<&MediaMeta> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Text(_) | Self::System(_) | Self::Unavailable => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaMeta> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Text(_) | Self::System(_) | Self::Unavailable => None,
        }
    }

    pub fn sound_path(&self) -> Option<PathBuf> {
        match self {
            Self::Sticker {
                media,
                sound: Some(sound),
            } => media
                .local_path
                .as_deref()
                .map(|path| sound.path_beside(path)),
            _ => None,
        }
    }

    pub fn files_present(&self) -> bool {
        let Some(path) = self.media().and_then(|m| m.local_path.as_ref()) else {
            return false;
        };
        path.is_file() && self.sound_path().is_none_or(|sound| sound.is_file())
    }

    pub fn quote_thumbnail(&self) -> Option<PathBuf> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Sticker { media, .. } => media
                .thumbnail_path
                .clone()
                .or_else(|| media.local_path.clone()),
            Self::Document { media, .. } => media.thumbnail_path.clone(),
            _ => None,
        }
    }

    pub fn is_gif(&self) -> bool {
        match self {
            Self::Video {
                media,
                gif_playback,
                ..
            } => *gif_playback || media.mime_type == "image/gif",
            Self::Image { media, .. } => media.mime_type == "image/gif",
            _ => false,
        }
    }

    pub fn searchable_text(&self) -> Option<String> {
        match self {
            Self::Text(body) => Some(body.clone()),
            Self::Image { caption, .. } | Self::Video { caption, .. } => caption.clone(),
            Self::Document {
                file_name, caption, ..
            } => Some(match caption {
                Some(caption) => format!("{file_name}\n{caption}"),
                None => file_name.clone(),
            }),
            Self::Audio { .. } | Self::Sticker { .. } | Self::System(_) | Self::Unavailable => None,
        }
    }

    pub fn preview(&self) -> String {
        let or = |text: &Option<String>, fallback: &str| {
            text.clone().unwrap_or_else(|| fallback.to_owned())
        };
        let text = match self {
            Self::Text(body) | Self::System(body) => body.clone(),
            Self::Image { caption, .. } => or(caption, "Photo"),
            Self::Video { caption, .. } => or(caption, "Video"),
            Self::Audio { ptt: true, .. } => "Voice message".into(),
            Self::Audio { .. } => "Audio".into(),
            Self::Document { file_name, .. } => file_name.clone(),
            Self::Sticker { sound: Some(_), .. } => "Sound sticker".into(),
            Self::Sticker { .. } => "Sticker".into(),
            Self::Unavailable => UNAVAILABLE_TEXT.into(),
        };
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaMeta {
    pub mime_type: String,
    pub size_bytes: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub local_path: Option<PathBuf>,
    pub thumbnail_path: Option<PathBuf>,
    pub status: MediaStatus,
    pub remote_ref: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum MediaStatus {
    #[default]
    NotDownloaded,
    Downloading(f32),
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotedMessage {
    pub message_id: MessageId,
    pub sender_name: String,
    pub preview: String,
    #[serde(default)]
    pub thumbnail_path: Option<PathBuf>,
}

impl QuotedMessage {
    pub fn from_message(msg: &MessageItem, sender_name: impl Into<String>) -> Self {
        Self {
            message_id: msg.id.clone(),
            sender_name: sender_name.into(),
            preview: msg.kind.preview(),
            thumbnail_path: msg.kind.quote_thumbnail(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerEntry {
    pub filehash: String,
    pub path: PathBuf,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub recent: bool,
    #[serde(default)]
    pub last_used: i64,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub sender_id: UserId,
    pub sender_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReceiptState {
    #[default]
    Pending,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl ReceiptState {
    #[must_use]
    pub fn advance(self, next: Self) -> Self {
        let rank = |s| match s {
            Self::Failed => 0,
            Self::Pending => 1,
            Self::Sent => 2,
            Self::Delivered => 3,
            Self::Read => 4,
        };
        match (self, next) {
            (Self::Pending, Self::Failed) | (Self::Failed, _) => next,
            _ if rank(next) > rank(self) => next,
            _ => self,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresenceState {
    #[default]
    Unavailable,
    Available,
    Composing,
    Recording,
    LastSeen(i64),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ConnectionState {
    #[default]
    Unlinked,
    Linking,
    Connecting,
    Syncing {
        progress: Option<f32>,
    },
    Connected,
    Disconnected {
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AuthPrompt {
    #[default]
    None,
    QrCode {
        data: String,
        expires_at: Option<i64>,
    },
    PairingCode {
        code: String,
    },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactInfo {
    pub id: UserId,
    pub name: Option<String>,
    pub push_name: Option<String>,
    pub phone: Option<String>,
    pub about: Option<String>,
    pub avatar_path: Option<PathBuf>,
}

impl ContactInfo {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.push_name.clone())
            .or_else(|| self.phone.as_ref().map(|p| format!("+{p}")))
            .unwrap_or_else(|| self.id.0.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupParticipant {
    pub id: UserId,
    pub name: Option<String>,
    pub is_admin: bool,
    pub is_super_admin: bool,
    #[serde(default)]
    pub wire: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInfo {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub owner: Option<UserId>,
    pub created_at: Option<i64>,
    pub participants: Vec<GroupParticipant>,
    pub admins_only: bool,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationPayload {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub title: String,
    pub body: String,
    pub avatar_path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub notifications_enabled: bool,
    pub notification_preview: bool,
    pub keep_running_in_tray: bool,
    pub download_dir: Option<PathBuf>,
    pub auto_download_images: bool,
    pub sidebar_width: Option<u32>,
    pub drawer_width: Option<u32>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            notifications_enabled: true,
            notification_preview: true,
            keep_running_in_tray: true,
            download_dir: None,
            auto_download_images: true,
            sidebar_width: None,
            drawer_width: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::ReceiptState::{Delivered, Failed, Pending, Read, Sent};
    use super::{MediaMeta, MessageKind, StickerSound};

    #[test]
    fn full_avatars_live_beside_previews_without_compounding() {
        use std::path::Path;
        let preview = Path::new("/m/avatars/abc.jpg");
        let full = super::full_avatar_path(preview);
        assert_eq!(full, Path::new("/m/avatars/abc.full.jpg"));
        assert_eq!(super::full_avatar_path(&full), full);
    }

    #[test]
    fn first_names_skip_tildes_and_keep_phone_numbers_whole() {
        assert_eq!(super::first_name("Ana María López"), "Ana");
        assert_eq!(super::first_name("  ~ Rafa D. "), "Rafa");
        assert_eq!(super::first_name("+57 300 123 4567"), "+57 300 123 4567");
        assert_eq!(super::first_name("Juanmi"), "Juanmi");
        assert_eq!(super::first_name(""), "");
    }

    #[test]
    fn stickers_stored_before_sound_support_still_load() {
        let json = r#"{"Sticker":{"media":{"mime_type":"image/webp","size_bytes":null,"width":null,"height":null,"local_path":null,"thumbnail_path":null,"status":"NotDownloaded","remote_ref":null}}}"#;
        let kind: MessageKind = serde_json::from_str(json).unwrap();
        assert!(matches!(kind, MessageKind::Sticker { sound: None, .. }));
    }

    #[test]
    fn sticker_sound_lives_beside_the_sticker_with_a_decodable_extension() {
        let sticker = Path::new("/m/abc.webp");
        let sound = |mime: &str| StickerSound {
            mime_type: mime.into(),
            duration_secs: None,
        };
        assert_eq!(
            sound("audio/ogg; codecs=opus").path_beside(sticker),
            PathBuf::from("/m/abc.sound.ogg")
        );
        assert_eq!(
            sound("audio/mp4").path_beside(sticker),
            PathBuf::from("/m/abc.sound.m4a")
        );
        assert_eq!(
            sound("").path_beside(sticker),
            PathBuf::from("/m/abc.sound.ogg")
        );

        let kind = MessageKind::Sticker {
            media: MediaMeta {
                local_path: Some(sticker.into()),
                ..MediaMeta::default()
            },
            sound: Some(sound("audio/ogg")),
        };
        assert_eq!(kind.sound_path(), Some(PathBuf::from("/m/abc.sound.ogg")));
        assert!(!kind.files_present());
    }

    #[test]
    fn videos_stored_before_gif_playback_still_load() {
        let json = r#"{"Video":{"media":{"mime_type":"video/mp4","size_bytes":null,"width":null,"height":null,"local_path":null,"thumbnail_path":null,"status":"NotDownloaded","remote_ref":null},"caption":null,"duration_secs":3}}"#;
        let kind: MessageKind = serde_json::from_str(json).unwrap();
        assert!(matches!(
            kind,
            MessageKind::Video {
                gif_playback: false,
                ..
            }
        ));
    }

    #[test]
    fn receipts_never_go_backwards() {
        assert_eq!(Pending.advance(Sent), Sent);
        assert_eq!(Read.advance(Delivered), Read);
        assert_eq!(Sent.advance(Failed), Sent);
        assert_eq!(Pending.advance(Failed), Failed);
        assert_eq!(Failed.advance(Pending), Pending);
    }
}
