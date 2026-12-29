use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::messages::{MessageItem, MessageKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaPreview {
    Photo,
    Video,
    Voice,
    Audio,
    Document,
    Sticker,
    VoiceCall,
    VideoCall,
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
            MessageKind::Call { is_video: true, .. } => Some(Self::VideoCall),
            MessageKind::Call {
                is_video: false, ..
            } => Some(Self::VoiceCall),
            MessageKind::Text(_)
            | MessageKind::Poll { .. }
            | MessageKind::Event { .. }
            | MessageKind::Location { .. }
            | MessageKind::ContactCard { .. }
            | MessageKind::GroupInvite { .. }
            | MessageKind::System(_)
            | MessageKind::Unavailable
            | MessageKind::Unsupported
            | MessageKind::Interactive { .. }
            | MessageKind::Product(_)
            | MessageKind::Order(_) => None,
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
            Self::VoiceCall => "voice_call",
            Self::VideoCall => "video_call",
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
            Self::VoiceCall,
            Self::VideoCall,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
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
    Unavailable,
    Deleted,
    DeletedPermanently,
}

impl MediaStatus {
    pub fn is_deleted(self) -> bool {
        matches!(self, Self::Deleted | Self::DeletedPermanently)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MediaDownloadEvent {
    Begin,
    Progress(f32),
    Complete,
    Fail(String),
    MarkUnavailable,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaDownloadEffect {
    StartDownload,
    DiscardPartial,
    AcceptDownload,
}

pub fn transition_media_download(
    status: MediaStatus,
    event: MediaDownloadEvent,
) -> (MediaStatus, Vec<MediaDownloadEffect>) {
    match (status, event) {
        (
            MediaStatus::NotDownloaded
            | MediaStatus::Failed(_)
            | MediaStatus::Unavailable
            | MediaStatus::Deleted,
            MediaDownloadEvent::Begin,
        ) => (
            MediaStatus::Downloading(0.0),
            vec![MediaDownloadEffect::StartDownload],
        ),
        (MediaStatus::Downloading(_), MediaDownloadEvent::Progress(progress)) => (
            MediaStatus::Downloading(progress.clamp(0.0, 1.0)),
            Vec::new(),
        ),
        (MediaStatus::Downloading(_), MediaDownloadEvent::Complete) => (
            MediaStatus::Ready,
            vec![MediaDownloadEffect::AcceptDownload],
        ),
        (MediaStatus::Downloading(_), MediaDownloadEvent::Fail(reason)) => (
            MediaStatus::Failed(reason),
            vec![MediaDownloadEffect::DiscardPartial],
        ),
        (MediaStatus::Downloading(_), MediaDownloadEvent::MarkUnavailable) => (
            MediaStatus::Unavailable,
            vec![MediaDownloadEffect::DiscardPartial],
        ),
        (
            MediaStatus::Failed(_)
            | MediaStatus::Unavailable
            | MediaStatus::Downloading(_)
            | MediaStatus::Ready,
            MediaDownloadEvent::Reset,
        ) => (
            MediaStatus::NotDownloaded,
            vec![MediaDownloadEffect::DiscardPartial],
        ),
        (status, _) => (status, Vec::new()),
    }
}

impl MediaStatus {
    pub fn transition(self, event: MediaDownloadEvent) -> (Self, Vec<MediaDownloadEffect>) {
        transition_media_download(self, event)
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
