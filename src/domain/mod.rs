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
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub pinned_message_id: Option<MessageId>,
    #[serde(default)]
    pub pinned_until: Option<i64>,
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
    #[serde(default)]
    pub view_once: bool,
    #[serde(default)]
    pub view_once_opened: bool,
    #[serde(default)]
    pub kept: bool,
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub link_preview: Option<LinkPreview>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub canonical_url: Option<String>,
    pub thumbnail_path: Option<PathBuf>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOption {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollVote {
    pub voter_id: UserId,
    #[serde(default)]
    pub voter_name: Option<String>,
    #[serde(default)]
    pub selected: Vec<String>,
    pub timestamp: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventRsvpStatus {
    Going,
    NotGoing,
    Maybe,
}

impl EventRsvpStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Going => "Going",
            Self::NotGoing => "Can't go",
            Self::Maybe => "Maybe",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRsvp {
    pub user_id: UserId,
    #[serde(default)]
    pub user_name: Option<String>,
    pub status: EventRsvpStatus,
    #[serde(default)]
    pub extra_guests: u32,
    pub timestamp: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedContact {
    pub display_name: String,
    pub vcard: String,
    #[serde(default)]
    pub phones: Vec<String>,
}

impl SharedContact {
    pub fn new(display_name: impl Into<String>, vcard: impl Into<String>) -> Self {
        let vcard = vcard.into();
        let phones = extract_vcard_phones(&vcard);
        Self {
            display_name: display_name.into(),
            vcard,
            phones,
        }
    }
}

pub fn extract_vcard_phones(vcard: &str) -> Vec<String> {
    let mut unfolded: Vec<String> = Vec::new();
    for line in vcard.lines() {
        if let Some(last) = unfolded.last_mut()
            && let Some(continuation) = line.strip_prefix([' ', '\t'])
        {
            last.push_str(continuation);
            continue;
        }
        unfolded.push(line.to_owned());
    }
    let mut phones = Vec::new();
    for line in unfolded {
        let Some((meta, value)) = line.split_once(':') else {
            continue;
        };
        let name = meta
            .split(';')
            .next()
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("")
            .trim();
        if !name.eq_ignore_ascii_case("TEL") {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 4 && value.as_bytes()[..4].eq_ignore_ascii_case(b"tel:") {
            value = &value[4..];
        }
        let value = value.split(';').next().unwrap_or(value);
        let digits: String = value.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() && !phones.contains(&digits) {
            phones.push(digits);
        }
    }
    phones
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
    Poll {
        question: String,
        #[serde(default)]
        options: Vec<PollOption>,
        #[serde(default)]
        selectable_count: u32,
        #[serde(default)]
        is_quiz: bool,
        #[serde(default)]
        correct_option: Option<String>,
        #[serde(default)]
        votes: Vec<PollVote>,
    },
    Event {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        start_time: i64,
        #[serde(default)]
        end_time: Option<i64>,
        #[serde(default)]
        location_name: Option<String>,
        #[serde(default)]
        location_address: Option<String>,
        #[serde(default)]
        join_link: Option<String>,
        #[serde(default)]
        canceled: bool,
        #[serde(default)]
        extra_guests_allowed: bool,
        #[serde(default)]
        responses: Vec<EventRsvp>,
    },
    Location {
        latitude: f64,
        longitude: f64,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        live: bool,
    },
    ContactCard {
        #[serde(default)]
        contacts: Vec<SharedContact>,
    },
    GroupInvite {
        group_jid: String,
        group_name: String,
        invite_code: String,
        #[serde(default)]
        expiration: Option<i64>,
        #[serde(default)]
        caption: Option<String>,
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
            MessageKind::Text(_)
            | MessageKind::Poll { .. }
            | MessageKind::Event { .. }
            | MessageKind::Location { .. }
            | MessageKind::ContactCard { .. }
            | MessageKind::GroupInvite { .. }
            | MessageKind::System(_)
            | MessageKind::Unavailable => None,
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
            Self::Text(_)
            | Self::Poll { .. }
            | Self::Event { .. }
            | Self::Location { .. }
            | Self::ContactCard { .. }
            | Self::GroupInvite { .. }
            | Self::System(_)
            | Self::Unavailable => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaMeta> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Text(_)
            | Self::Poll { .. }
            | Self::Event { .. }
            | Self::Location { .. }
            | Self::ContactCard { .. }
            | Self::GroupInvite { .. }
            | Self::System(_)
            | Self::Unavailable => None,
        }
    }

    pub fn apply_poll_vote(&mut self, vote: PollVote) -> bool {
        let Self::Poll { votes, .. } = self else {
            return false;
        };
        votes.retain(|existing| existing.voter_id != vote.voter_id);
        if !vote.selected.is_empty() {
            votes.push(vote);
        }
        true
    }

    pub fn apply_event_rsvp(&mut self, rsvp: EventRsvp) -> bool {
        let Self::Event { responses, .. } = self else {
            return false;
        };
        responses.retain(|existing| existing.user_id != rsvp.user_id);
        responses.push(rsvp);
        true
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
            Self::Poll {
                question, options, ..
            } => {
                let mut parts = vec![question.clone()];
                parts.extend(options.iter().map(|option| option.name.clone()));
                Some(parts.join("\n"))
            }
            Self::Event {
                name,
                description,
                location_name,
                location_address,
                ..
            } => {
                let parts = [Some(name.clone()), description.clone(), location_name.clone(), location_address.clone()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.trim().is_empty())
                    .collect::<Vec<_>>();
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Location { name, address, .. } => {
                let parts = [name.clone(), address.clone()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.trim().is_empty())
                    .collect::<Vec<_>>();
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::ContactCard { contacts } => {
                let mut parts = Vec::new();
                for contact in contacts {
                    if !contact.display_name.trim().is_empty() {
                        parts.push(contact.display_name.clone());
                    }
                    parts.extend(
                        contact
                            .phones
                            .iter()
                            .filter(|phone| !phone.is_empty())
                            .cloned(),
                    );
                }
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::GroupInvite {
                group_name, caption, ..
            } => {
                let parts = [Some(group_name.clone()), caption.clone()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.trim().is_empty())
                    .collect::<Vec<_>>();
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Audio { .. }
            | Self::Sticker { .. }
            | Self::System(_)
            | Self::Unavailable => None,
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
            Self::Poll {
                question, is_quiz, ..
            } => format!("{}: {question}", if *is_quiz { "Quiz" } else { "Poll" }),
            Self::Event { name, .. } => format!("Event: {name}"),
            Self::Location { name, .. } => name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Location".into()),
            Self::ContactCard { contacts } => contacts
                .first()
                .map(|contact| {
                    if !contact.display_name.trim().is_empty() {
                        format!("Contact: {}", contact.display_name)
                    } else if let Some(phone) = contact.phones.first() {
                        format!("Contact: +{phone}")
                    } else {
                        "Contact card".into()
                    }
                })
                .unwrap_or_else(|| "Contact card".into()),
            Self::GroupInvite { group_name, .. } if !group_name.trim().is_empty() => {
                format!("Group invite: {group_name}")
            }
            Self::GroupInvite { .. } => "Group invite".into(),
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
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub membership_approval: bool,
    #[serde(default)]
    pub member_add_mode_all: bool,
    #[serde(default)]
    pub invite_link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupJoinRequest {
    pub user_id: UserId,
    pub name: Option<String>,
    pub requested_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupParticipantAction {
    Add,
    Remove,
    Promote,
    Demote,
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
    #[serde(default)]
    pub disable_link_previews: bool,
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
            disable_link_previews: false,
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

    #[test]
    fn extracts_normalized_phones_from_vcards() {
        let vcard = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada Lovelace\r\n\
                     TEL;TYPE=CELL:+1 (555) 123-4567\r\n\
                     item1.TEL;type=voice:tel:+44-20-7946-0958;ext=42\r\n\
                     TEL;TYPE=HOME:+1 555 123 4567\r\n\
                     END:VCARD\r\n";
        assert_eq!(
            super::extract_vcard_phones(vcard),
            vec!["15551234567", "442079460958"]
        );
        let folded = "BEGIN:VCARD\nTEL;TYPE=CELL:+57 300 123\n 4567\nEND:VCARD";
        assert_eq!(super::extract_vcard_phones(folded), vec!["573001234567"]);
        assert!(super::extract_vcard_phones("FN:No Phone").is_empty());
    }

    #[test]
    fn poll_votes_and_event_rsvps_are_last_write_wins() {
        let mut kind = MessageKind::Poll {
            question: "Lunch?".into(),
            options: vec![
                super::PollOption { name: "Yes".into() },
                super::PollOption { name: "No".into() },
            ],
            selectable_count: 1,
            is_quiz: false,
            correct_option: None,
            votes: vec![],
        };
        assert!(kind.apply_poll_vote(super::PollVote {
            voter_id: super::UserId::new("bob"),
            voter_name: Some("Bob".into()),
            selected: vec!["Yes".into()],
            timestamp: 10,
        }));
        assert!(kind.apply_poll_vote(super::PollVote {
            voter_id: super::UserId::new("bob"),
            voter_name: Some("Bob".into()),
            selected: vec![],
            timestamp: 11,
        }));
        assert!(kind.apply_poll_vote(super::PollVote {
            voter_id: super::UserId::new("mía"),
            voter_name: Some("Mia".into()),
            selected: vec!["No".into()],
            timestamp: 12,
        }));
        let MessageKind::Poll { votes, .. } = &kind else {
            panic!("poll");
        };
        assert_eq!(votes.len(), 1);
        assert_eq!(votes[0].voter_id, super::UserId::new("mía"));
        assert_eq!(kind.preview(), "Poll: Lunch?");
        assert!(kind.searchable_text().unwrap().contains("Yes"));

        let mut event = MessageKind::Event {
            name: "Launch".into(),
            description: Some("Demo day".into()),
            start_time: 1_700_000_000,
            end_time: None,
            location_name: None,
            location_address: None,
            join_link: None,
            canceled: false,
            extra_guests_allowed: false,
            responses: vec![],
        };
        for status in [
            super::EventRsvpStatus::Going,
            super::EventRsvpStatus::Maybe,
        ] {
            assert!(event.apply_event_rsvp(super::EventRsvp {
                user_id: super::UserId::new("bob"),
                user_name: Some("Bob".into()),
                status,
                extra_guests: 0,
                timestamp: 20,
            }));
        }
        let MessageKind::Event { responses, .. } = &event else {
            panic!("event");
        };
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].status, super::EventRsvpStatus::Maybe);
        assert_eq!(event.preview(), "Event: Launch");
    }

    #[test]
    fn new_message_kinds_round_trip_through_json_and_default_missing_fields() {
        let kinds = [
            MessageKind::Poll {
                question: "Q".into(),
                options: vec![super::PollOption { name: "A".into() }],
                selectable_count: 1,
                is_quiz: false,
                correct_option: None,
                votes: vec![super::PollVote {
                    voter_id: super::UserId::new("u"),
                    voter_name: None,
                    selected: vec!["A".into()],
                    timestamp: 1,
                }],
            },
            MessageKind::Event {
                name: "Party".into(),
                description: None,
                start_time: 100,
                end_time: Some(200),
                location_name: Some("Here".into()),
                location_address: None,
                join_link: None,
                canceled: false,
                extra_guests_allowed: true,
                responses: vec![super::EventRsvp {
                    user_id: super::UserId::new("u"),
                    user_name: Some("U".into()),
                    status: super::EventRsvpStatus::Going,
                    extra_guests: 2,
                    timestamp: 5,
                }],
            },
            MessageKind::Location {
                latitude: 4.711,
                longitude: -74.0721,
                name: Some("Bogotá".into()),
                address: None,
                live: false,
            },
            MessageKind::ContactCard {
                contacts: vec![super::SharedContact::new(
                    "Ada",
                    "BEGIN:VCARD\r\nVERSION:3.0\r\nTEL:+15551234567\r\nEND:VCARD\r\n",
                )],
            },
            MessageKind::GroupInvite {
                group_jid: "123@g.us".into(),
                group_name: "Team".into(),
                invite_code: "CODE".into(),
                expiration: Some(1_700_000_000),
                caption: Some("Join us".into()),
            },
        ];
        for kind in kinds {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<MessageKind>(&json).unwrap(), kind);
        }
        let old = r#"{"Poll":{"question":"Q","options":[{"name":"A"}],"selectable_count":1,"is_quiz":false,"correct_option":null}}"#;
        let parsed: MessageKind = serde_json::from_str(old).unwrap();
        assert!(matches!(parsed, MessageKind::Poll { votes, .. } if votes.is_empty()));
    }

    #[test]
    fn group_info_admin_settings_default_when_reading_legacy_json() {
        let legacy = r#"{"id":"120363@g.us","subject":"Team","description":null,"owner":null,"created_at":null,"participants":[],"admins_only":false,"ephemeral_expiration":0}"#;
        let parsed: super::GroupInfo = serde_json::from_str(legacy).unwrap();
        assert!(!parsed.locked);
        assert!(!parsed.membership_approval);
        assert!(!parsed.member_add_mode_all);
        assert_eq!(parsed.invite_link, None);

        let mut group = parsed;
        group.locked = true;
        group.membership_approval = true;
        group.member_add_mode_all = true;
        group.invite_link = Some("https://chat.whatsapp.com/AbCdEfGh".into());
        let json = serde_json::to_string(&group).unwrap();
        assert_eq!(serde_json::from_str::<super::GroupInfo>(&json).unwrap(), group);
    }
}
