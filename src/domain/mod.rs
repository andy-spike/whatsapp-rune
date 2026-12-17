use std::cmp::Reverse;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use linkify::{LinkFinder, LinkKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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
        Self::ALL.into_iter().find(|filter| filter.as_str() == value)
    }

    pub fn matches(self, message: &MessageItem) -> bool {
        self.matches_kind(&message.kind, message.link_preview.as_ref(), message.deleted)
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
            Self::Photos => matches!(kind, MessageKind::Image { .. }) && !kind.is_gif(),
            Self::Videos => matches!(kind, MessageKind::Video { .. }) && !kind.is_gif(),
            Self::Links => {
                link_preview.is_some_and(|preview| !preview.url.trim().is_empty())
                    || kind
                        .searchable_text()
                        .is_some_and(|text| !extract_urls(&text).is_empty())
            }
            Self::Gifs => kind.is_gif(),
            Self::Audio => matches!(kind, MessageKind::Audio { .. }),
            Self::Documents => matches!(kind, MessageKind::Document { .. }),
            Self::Polls => matches!(kind, MessageKind::Poll { .. }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
    Archived,
    Favorites,
    Locked,
    Label(String),
}

impl ChatFilter {
    pub fn matches(&self, chat: &ChatSummary) -> bool {
        match self {
            Self::All => !chat.archived && !chat.locked,
            Self::Unread => !chat.archived && !chat.locked && chat.unread_count > 0,
            Self::Groups => !chat.archived && !chat.locked && chat.kind == ChatKind::Group,
            Self::Archived => chat.archived && !chat.locked,
            Self::Favorites => chat.favorite && !chat.archived && !chat.locked,
            Self::Locked => chat.locked,
            Self::Label(id) => {
                !chat.archived && !chat.locked && chat.label_ids.iter().any(|label| label == id)
            }
        }
    }

    pub fn discriminant(&self) -> u8 {
        match self {
            Self::All => 0,
            Self::Unread => 1,
            Self::Groups => 2,
            Self::Archived => 3,
            Self::Favorites => 4,
            Self::Locked => 5,
            Self::Label(_) => 6,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLabel {
    pub id: String,
    pub name: String,
    pub color: i32,
    pub order_index: i32,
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
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub label_ids: Vec<String>,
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

pub fn extract_urls(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || (!trimmed.contains('.') && !trimmed.contains("://")) {
        return Vec::new();
    }
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]);
    finder.url_must_have_scheme(false);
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

pub fn security_code_groups(digits: &str) -> Vec<String> {
    let clean: Vec<char> = digits.chars().filter(char::is_ascii_digit).collect();
    clean
        .chunks(5)
        .map(|chunk| chunk.iter().collect())
        .collect()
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
    #[serde(default)]
    pub remote_jid: Option<ChatId>,
}

impl QuotedMessage {
    pub fn from_message(msg: &MessageItem, sender_name: impl Into<String>) -> Self {
        Self {
            message_id: msg.id.clone(),
            sender_name: sender_name.into(),
            preview: msg.kind.preview(),
            thumbnail_path: msg.kind.quote_thumbnail(),
            remote_jid: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReceiptEntry {
    pub user_id: UserId,
    pub user_name: Option<String>,
    pub delivered_at: Option<i64>,
    pub read_at: Option<i64>,
    pub played_at: Option<i64>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallPhaseUi {
    Dialing,
    Ringing,
    Connecting,
    Connected,
    Reconnecting,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveCallParticipant {
    pub user_id: UserId,
    pub name: String,
    pub muted: bool,
    pub connected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveCallState {
    pub call_id: String,
    pub peer_chat: Option<ChatId>,
    pub title: String,
    pub is_group: bool,
    pub is_video: bool,
    pub phase: CallPhaseUi,
    pub connected_at: Option<i64>,
    pub muted: bool,
    pub speaker_muted: bool,
    pub participants: Vec<ActiveCallParticipant>,
    pub call_link_url: Option<String>,
}

pub fn parse_call_link_token(input: &str) -> Option<String> {
    let value = input.trim();
    if value.is_empty() {
        return None;
    }
    const PREFIX: &str = "https://call.whatsapp.com/";
    if let Some(path) = value.strip_prefix(PREFIX) {
        let path = path.split_once(['?', '#']).map_or(path, |(path, _)| path);
        let mut parts = path.split('/');
        let media = parts.next()?;
        if media != "voice" && media != "video" {
            return None;
        }
        let token = parts.next().filter(|token| !token.is_empty())?;
        if parts.next().is_some() || token.chars().any(char::is_whitespace) {
            return None;
        }
        return Some(token.to_owned());
    }
    if value.contains("://") || value.contains('/') || value.chars().any(char::is_whitespace) {
        return None;
    }
    Some(value.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnProfile {
    pub user_id: Option<UserId>,
    pub push_name: String,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
    pub about_expires_at: Option<i64>,
    pub username: Option<String>,
    pub phone: Option<String>,
    pub avatar_path: Option<PathBuf>,
}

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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusAuthorGroup {
    pub author: UserId,
    pub author_name: String,
    pub avatar_path: Option<PathBuf>,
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
pub struct CommunitySubgroup {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub is_announcement: bool,
    pub is_general: bool,
    pub is_member: bool,
    pub participant_count: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySummary {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub avatar_path: Option<PathBuf>,
    pub announcement_chat_id: Option<ChatId>,
    pub is_admin: bool,
    pub subgroups: Vec<CommunitySubgroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentItem {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub parent_message_id: MessageId,
    pub sender_id: UserId,
    pub sender_name: String,
    pub outgoing: bool,
    pub timestamp: i64,
    pub text: String,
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
    #[serde(default)]
    pub is_community: bool,
    #[serde(default)]
    pub is_announcement_group: bool,
    #[serde(default)]
    pub linked_parent_id: Option<ChatId>,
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

pub const CHANNEL_PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChannelRole {
    Subscriber,
    Admin,
    Owner,
    Guest,
}

impl ChannelRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Subscriber => "Subscriber",
            Self::Admin => "Admin",
            Self::Owner => "Owner",
            Self::Guest => "Guest",
        }
    }

    pub fn can_manage(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSummary {
    pub id: ChatId,
    pub name: String,
    pub description: Option<String>,
    pub invite_code: Option<String>,
    pub subscriber_count: u64,
    pub verified: bool,
    pub muted: bool,
    pub role: ChannelRole,
    pub avatar_path: Option<PathBuf>,
    pub preview_text: Option<String>,
    pub last_post_at: Option<i64>,
}

impl ChannelSummary {
    pub fn invite_link(&self) -> Option<String> {
        self.invite_code
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(|code| format!("https://whatsapp.com/channel/{code}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPollOption {
    pub name: String,
    pub vote_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelPostKind {
    Text(String),
    Media {
        media_type: String,
        caption: Option<String>,
    },
    Poll {
        question: String,
        options: Vec<ChannelPollOption>,
        my_votes: Vec<String>,
    },
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelReactionCount {
    pub emoji: String,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPost {
    pub server_id: u64,
    pub message_id: String,
    pub timestamp: i64,
    pub views_count: u64,
    pub kind: ChannelPostKind,
    pub reactions: Vec<ChannelReactionCount>,
    pub my_reaction: Option<String>,
    pub edited: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CallDirection {
    Incoming,
    Outgoing,
}

impl CallDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incoming => "incoming",
            Self::Outgoing => "outgoing",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "incoming" => Some(Self::Incoming),
            "outgoing" => Some(Self::Outgoing),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CallOutcome {
    Connected,
    Missed,
    Declined,
    Cancelled,
    Unavailable,
    Ongoing,
}

impl CallOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Missed => "missed",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
            Self::Unavailable => "unavailable",
            Self::Ongoing => "ongoing",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "connected" => Some(Self::Connected),
            "missed" => Some(Self::Missed),
            "declined" => Some(Self::Declined),
            "cancelled" => Some(Self::Cancelled),
            "unavailable" => Some(Self::Unavailable),
            "ongoing" => Some(Self::Ongoing),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Missed => "Missed",
            Self::Declined => "Declined",
            Self::Cancelled => "Cancelled",
            Self::Unavailable => "Unavailable",
            Self::Ongoing => "Ongoing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    pub call_id: String,
    pub peer_id: UserId,
    pub peer_name: String,
    pub chat_id: Option<ChatId>,
    pub direction: CallDirection,
    pub is_video: bool,
    pub is_group: bool,
    pub outcome: CallOutcome,
    pub started_at: i64,
    pub duration_secs: Option<u32>,
    pub participants: Vec<UserId>,
}

impl CallRecord {
    pub fn chat_target(&self) -> ChatId {
        self.chat_id
            .clone()
            .unwrap_or_else(|| ChatId::new(self.peer_id.as_str()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingCallAlert {
    pub call_id: String,
    pub caller: UserId,
    pub caller_name: String,
    pub caller_avatar: Option<PathBuf>,
    pub group_jid: Option<ChatId>,
    pub is_video: bool,
    pub is_group: bool,
    pub received_at: i64,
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
pub enum PrivacyScope {
    Everyone,
    Contacts,
    ContactsExcept,
    Nobody,
    MatchLastSeen,
    Known,
    Off,
    OnStandard,
    Unknown(String),
}

impl PrivacyScope {
    pub fn label(&self) -> &str {
        match self {
            Self::Everyone => "Everyone",
            Self::Contacts => "Contacts",
            Self::ContactsExcept => "My contacts except…",
            Self::Nobody => "Nobody",
            Self::MatchLastSeen => "Same as last seen",
            Self::Known => "Known numbers",
            Self::Off => "Off",
            Self::OnStandard => "On",
            Self::Unknown(value) => value.as_str(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivacySettingKind {
    LastSeen,
    Online,
    ProfilePhoto,
    About,
    GroupAdd,
    ReadReceipts,
    CallAdd,
    Messages,
    DefenseMode,
}

impl PrivacySettingKind {
    pub const ALL: [Self; 9] = [
        Self::LastSeen,
        Self::Online,
        Self::ProfilePhoto,
        Self::About,
        Self::GroupAdd,
        Self::ReadReceipts,
        Self::CallAdd,
        Self::Messages,
        Self::DefenseMode,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastSeen => "last_seen",
            Self::Online => "online",
            Self::ProfilePhoto => "profile_photo",
            Self::About => "about",
            Self::GroupAdd => "group_add",
            Self::ReadReceipts => "read_receipts",
            Self::CallAdd => "call_add",
            Self::Messages => "messages",
            Self::DefenseMode => "defense_mode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastSeen => "Last seen",
            Self::Online => "Online",
            Self::ProfilePhoto => "Profile photo",
            Self::About => "About",
            Self::GroupAdd => "Groups",
            Self::ReadReceipts => "Read receipts",
            Self::CallAdd => "Calls",
            Self::Messages => "Messages",
            Self::DefenseMode => "Defense mode",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettings {
    #[serde(default)]
    pub last_seen: Option<PrivacyScope>,
    #[serde(default)]
    pub online: Option<PrivacyScope>,
    #[serde(default)]
    pub profile_photo: Option<PrivacyScope>,
    #[serde(default)]
    pub about: Option<PrivacyScope>,
    #[serde(default)]
    pub group_add: Option<PrivacyScope>,
    #[serde(default)]
    pub read_receipts: Option<PrivacyScope>,
    #[serde(default)]
    pub call_add: Option<PrivacyScope>,
    #[serde(default)]
    pub messages: Option<PrivacyScope>,
    #[serde(default)]
    pub defense_mode: Option<PrivacyScope>,
    #[serde(default)]
    pub default_disappearing_secs: u32,
    #[serde(default)]
    pub loaded: bool,
}

impl PrivacySettings {
    pub fn scope(&self, kind: PrivacySettingKind) -> Option<&PrivacyScope> {
        match kind {
            PrivacySettingKind::LastSeen => self.last_seen.as_ref(),
            PrivacySettingKind::Online => self.online.as_ref(),
            PrivacySettingKind::ProfilePhoto => self.profile_photo.as_ref(),
            PrivacySettingKind::About => self.about.as_ref(),
            PrivacySettingKind::GroupAdd => self.group_add.as_ref(),
            PrivacySettingKind::ReadReceipts => self.read_receipts.as_ref(),
            PrivacySettingKind::CallAdd => self.call_add.as_ref(),
            PrivacySettingKind::Messages => self.messages.as_ref(),
            PrivacySettingKind::DefenseMode => self.defense_mode.as_ref(),
        }
    }

    pub fn set_scope(&mut self, kind: PrivacySettingKind, scope: Option<PrivacyScope>) {
        match kind {
            PrivacySettingKind::LastSeen => self.last_seen = scope,
            PrivacySettingKind::Online => self.online = scope,
            PrivacySettingKind::ProfilePhoto => self.profile_photo = scope,
            PrivacySettingKind::About => self.about = scope,
            PrivacySettingKind::GroupAdd => self.group_add = scope,
            PrivacySettingKind::ReadReceipts => self.read_receipts = scope,
            PrivacySettingKind::CallAdd => self.call_add = scope,
            PrivacySettingKind::Messages => self.messages = scope,
            PrivacySettingKind::DefenseMode => self.defense_mode = scope,
        }
    }

    pub fn has_contacts_except(&self) -> bool {
        PrivacySettingKind::ALL.into_iter().any(|kind| {
            matches!(self.scope(kind), Some(PrivacyScope::ContactsExcept))
        })
    }
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub notifications_enabled: bool,
    pub notification_preview: bool,
    pub keep_running_in_tray: bool,
    #[serde(default)]
    pub download_dir: Option<PathBuf>,
    pub auto_download_images: bool,
    pub sidebar_width: Option<u32>,
    pub drawer_width: Option<u32>,
    #[serde(default)]
    pub disable_link_previews: bool,
    #[serde(default = "default_true")]
    pub auto_download_photos: bool,
    #[serde(default = "default_true")]
    pub auto_download_audio: bool,
    #[serde(default = "default_false")]
    pub auto_download_videos: bool,
    #[serde(default = "default_false")]
    pub auto_download_documents: bool,
    #[serde(default = "default_true")]
    pub keep_chats_archived: bool,
    #[serde(default)]
    pub chat_lock_passcode_hash: Option<String>,
    #[serde(default)]
    pub chat_lock_passcode_salt: Option<String>,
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
            auto_download_photos: true,
            auto_download_audio: true,
            auto_download_videos: false,
            auto_download_documents: false,
            keep_chats_archived: true,
            chat_lock_passcode_hash: None,
            chat_lock_passcode_salt: None,
        }
    }
}

impl AppSettings {
    pub fn should_auto_download(&self, kind: &MessageKind) -> bool {
        if !self.auto_download_images {
            return false;
        }
        match kind {
            MessageKind::Image { .. } => self.auto_download_photos,
            MessageKind::Audio { .. } => self.auto_download_audio,
            MessageKind::Video { .. } => self.auto_download_videos,
            MessageKind::Document { .. } => self.auto_download_documents,
            MessageKind::Sticker { .. } => true,
            _ => false,
        }
    }
}

static PASSCODE_SALT_COUNTER: AtomicU64 = AtomicU64::new(0);

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn new_chat_lock_salt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let counter = PASSCODE_SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-salt:");
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hex_encode(&hasher.finalize())
}

pub fn hash_chat_lock_passcode(passcode: &str, salt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-passcode:");
    hasher.update((salt.len() as u64).to_le_bytes());
    hasher.update(salt.as_bytes());
    hasher.update((passcode.len() as u64).to_le_bytes());
    hasher.update(passcode.as_bytes());
    hex_encode(&hasher.finalize())
}

pub fn make_chat_lock_passcode(passcode: &str) -> (String, String) {
    let salt = new_chat_lock_salt();
    let hash = hash_chat_lock_passcode(passcode, &salt);
    (hash, salt)
}

pub fn verify_chat_lock_passcode(passcode: &str, hash: &str, salt: &str) -> bool {
    let candidate = hash_chat_lock_passcode(passcode, salt);
    let (a, b) = (candidate.as_bytes(), hash.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::ReceiptState::{Delivered, Failed, Pending, Read, Sent};
    use super::{
        AppSettings, MediaMeta, MessageKind, PrivacyScope, PrivacySettingKind, PrivacySettings,
        StickerSound,
    };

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
    fn group_info_stored_before_community_flags_still_loads() {
        let json = r#"{"id":"1203630000@g.us","subject":"Book club","description":"Reading together","owner":null,"created_at":null,"participants":[],"admins_only":false,"ephemeral_expiration":0,"locked":false,"membership_approval":false,"member_add_mode_all":false,"invite_link":null}"#;
        let group: super::GroupInfo = serde_json::from_str(json).unwrap();
        assert!(!group.is_community);
        assert!(!group.is_announcement_group);
        assert_eq!(group.linked_parent_id, None);
        let parent = super::ChatId::new("1203630001@g.us");
        let updated = super::GroupInfo {
            is_announcement_group: true,
            linked_parent_id: Some(parent.clone()),
            ..group
        };
        let encoded = serde_json::to_string(&updated).unwrap();
        let restored: super::GroupInfo = serde_json::from_str(&encoded).unwrap();
        assert!(restored.is_announcement_group);
        assert_eq!(restored.linked_parent_id, Some(parent));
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
    fn quoted_messages_stored_before_remote_jid_still_load() {
        let json = r#"{"message_id":"m1","sender_name":"Ana","preview":"hi","thumbnail_path":null}"#;
        let quoted: super::QuotedMessage = serde_json::from_str(json).unwrap();
        assert_eq!(quoted.message_id, super::MessageId::new("m1"));
        assert_eq!(quoted.sender_name, "Ana");
        assert_eq!(quoted.preview, "hi");
        assert_eq!(quoted.remote_jid, None);
        let round_trip = serde_json::to_string(&super::QuotedMessage {
            remote_jid: Some(super::ChatId::new("1203630000@g.us")),
            ..quoted
        })
        .unwrap();
        let restored: super::QuotedMessage = serde_json::from_str(&round_trip).unwrap();
        assert_eq!(
            restored.remote_jid,
            Some(super::ChatId::new("1203630000@g.us"))
        );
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
    fn security_code_groups_split_sixty_digits_into_twelve_groups() {
        let digits = "123456789012345678901234567890123456789012345678901234567890";
        let groups = super::security_code_groups(digits);
        assert_eq!(groups.len(), 12);
        assert!(groups.iter().all(|group| group.len() == 5));
        assert_eq!(
            groups.join(" "),
            "12345 67890 12345 67890 12345 67890 12345 67890 12345 67890 12345 67890"
        );
        assert_eq!(
            super::security_code_groups(" 12-345 67890 "),
            ["12345", "67890"]
        );
        assert!(super::security_code_groups("").is_empty());
    }

    #[test]
    fn extracts_unique_trailing_punctuation_free_urls() {
        assert_eq!(
            super::extract_urls(
                "See https://example.com/a?b=1. Also example.org/x, then https://example.com/a?b=1"
            ),
            ["https://example.com/a?b=1", "example.org/x"]
        );
        assert!(super::extract_urls("no links here").is_empty());
    }

    #[test]
    fn media_filters_match_distinct_message_kinds() {
        use super::SearchMediaFilter;
        let image = MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        };
        let gif = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: None,
            gif_playback: true,
        };
        let link = MessageKind::Text("read https://example.com today".into());
        let poll = MessageKind::Poll {
            question: "Q".into(),
            options: Vec::new(),
            selectable_count: 1,
            is_quiz: false,
            correct_option: None,
            votes: Vec::new(),
        };
        assert!(SearchMediaFilter::Photos.matches_kind(&image, None, false));
        assert!(!SearchMediaFilter::Photos.matches_kind(&gif, None, false));
        assert!(SearchMediaFilter::Gifs.matches_kind(&gif, None, false));
        assert!(SearchMediaFilter::Links.matches_kind(&link, None, false));
        assert!(SearchMediaFilter::Polls.matches_kind(&poll, None, false));
        assert!(!SearchMediaFilter::Polls.matches_kind(&poll, None, true));
        assert!(!SearchMediaFilter::Videos.matches_kind(&image, None, false));
    }

    #[test]
    fn text_status_durations_map_to_expected_seconds_and_labels() {
        assert_eq!(super::TextStatusDuration::Never.duration_secs(), None);
        assert_eq!(
            super::TextStatusDuration::Hours24.duration_secs(),
            Some(86_400)
        );
        assert_eq!(
            super::TextStatusDuration::Days3.duration_secs(),
            Some(259_200)
        );
        assert_eq!(
            super::TextStatusDuration::Week1.duration_secs(),
            Some(604_800)
        );
        assert_eq!(
            super::TextStatusDuration::Month1.duration_secs(),
            Some(2_592_000)
        );
        let labels: Vec<&str> = super::TextStatusDuration::ALL
            .iter()
            .map(|duration| duration.label())
            .collect();
        assert_eq!(labels, ["Never", "24h", "3d", "1w", "1m"]);
    }

    #[test]
    fn app_settings_legacy_json_defaults_new_media_and_privacy_fields() {
        let legacy = r#"{"theme":"Dark","notifications_enabled":false,"notification_preview":false,"keep_running_in_tray":false,"download_dir":null,"auto_download_images":true,"sidebar_width":null,"drawer_width":null,"disable_link_previews":true}"#;
        let parsed: AppSettings = serde_json::from_str(legacy).unwrap();
        assert!(parsed.auto_download_photos);
        assert!(parsed.auto_download_audio);
        assert!(!parsed.auto_download_videos);
        assert!(!parsed.auto_download_documents);
        assert!(parsed.keep_chats_archived);
        assert!(parsed.auto_download_images);
        assert!(parsed.disable_link_previews);

        let old_off = r#"{"theme":"Light","notifications_enabled":true,"notification_preview":true,"keep_running_in_tray":true,"download_dir":null,"auto_download_images":false,"sidebar_width":null,"drawer_width":null,"disable_link_previews":false}"#;
        let parsed: AppSettings = serde_json::from_str(old_off).unwrap();
        assert!(!parsed.auto_download_images);
        assert!(parsed.auto_download_photos);
        assert!(parsed.auto_download_audio);

        let custom = AppSettings {
            auto_download_images: false,
            auto_download_photos: false,
            auto_download_audio: false,
            auto_download_videos: true,
            auto_download_documents: true,
            download_dir: Some("/tmp/downloads".into()),
            keep_chats_archived: false,
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        assert_eq!(serde_json::from_str::<AppSettings>(&json).unwrap(), custom);
    }

    #[test]
    fn should_auto_download_honors_per_type_flags_and_master_toggle() {
        let image = MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        };
        let voice = MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: None,
            ptt: true,
            waveform: Vec::new(),
        };
        let song = MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: None,
            ptt: false,
            waveform: Vec::new(),
        };
        let video = MessageKind::Video {
            media: MediaMeta::default(),
            caption: None,
            duration_secs: None,
            gif_playback: false,
        };
        let gif = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: None,
            gif_playback: true,
        };
        let document = MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "report.pdf".into(),
            caption: None,
        };
        let sticker = MessageKind::Sticker {
            media: MediaMeta::default(),
            sound: None,
        };
        let text = MessageKind::Text("hello".into());

        let defaults = AppSettings::default();
        assert!(defaults.should_auto_download(&image));
        assert!(defaults.should_auto_download(&voice));
        assert!(defaults.should_auto_download(&song));
        assert!(!defaults.should_auto_download(&video));
        assert!(!defaults.should_auto_download(&gif));
        assert!(!defaults.should_auto_download(&document));
        assert!(defaults.should_auto_download(&sticker));
        assert!(!defaults.should_auto_download(&text));

        let photos_off = AppSettings {
            auto_download_photos: false,
            ..AppSettings::default()
        };
        assert!(!photos_off.should_auto_download(&image));
        assert!(photos_off.should_auto_download(&voice));
        assert!(photos_off.should_auto_download(&sticker));

        let media_on = AppSettings {
            auto_download_audio: false,
            auto_download_videos: true,
            auto_download_documents: true,
            ..AppSettings::default()
        };
        assert!(!media_on.should_auto_download(&voice));
        assert!(!media_on.should_auto_download(&song));
        assert!(media_on.should_auto_download(&image));
        assert!(media_on.should_auto_download(&video));
        assert!(media_on.should_auto_download(&gif));
        assert!(media_on.should_auto_download(&document));

        let master_off = AppSettings {
            auto_download_images: false,
            auto_download_videos: true,
            auto_download_documents: true,
            ..AppSettings::default()
        };
        for kind in [
            &image, &voice, &song, &video, &gif, &document, &sticker,
        ] {
            assert!(!master_off.should_auto_download(kind));
        }
    }

    #[test]
    fn privacy_settings_round_trip_known_scopes_and_contacts_except() {
        let empty = PrivacySettings::default();
        assert!(!empty.has_contacts_except());
        assert_eq!(empty.scope(PrivacySettingKind::LastSeen), None);
        let mut privacy = PrivacySettings {
            default_disappearing_secs: 604_800,
            loaded: true,
            ..PrivacySettings::default()
        };
        privacy.set_scope(
            PrivacySettingKind::LastSeen,
            Some(PrivacyScope::ContactsExcept),
        );
        privacy.set_scope(
            PrivacySettingKind::Online,
            Some(PrivacyScope::MatchLastSeen),
        );
        privacy.set_scope(
            PrivacySettingKind::DefenseMode,
            Some(PrivacyScope::OnStandard),
        );
        assert!(privacy.has_contacts_except());
        assert_eq!(
            privacy.scope(PrivacySettingKind::LastSeen),
            Some(&PrivacyScope::ContactsExcept)
        );
        assert_eq!(
            privacy.scope(PrivacySettingKind::Online),
            Some(&PrivacyScope::MatchLastSeen)
        );
        assert_eq!(privacy.default_disappearing_secs, 604_800);
        assert_eq!(PrivacyScope::Unknown("new".into()).label(), "new");
        let json = serde_json::to_string(&privacy).unwrap();
        assert_eq!(serde_json::from_str::<PrivacySettings>(&json).unwrap(), privacy);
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

    #[test]
    fn chat_lock_passcodes_are_salted_sha256_and_never_plaintext() {
        let (hash, salt) = super::make_chat_lock_passcode("correct horse");
        let (other_hash, other_salt) = super::make_chat_lock_passcode("correct horse");
        assert_eq!(hash.len(), 64);
        assert_eq!(salt.len(), 64);
        assert_ne!(salt, other_salt);
        assert_ne!(hash, other_hash);
        assert!(!hash.contains("correct horse"));
        assert!(!salt.contains("correct horse"));
        assert!(super::verify_chat_lock_passcode(
            "correct horse",
            &hash,
            &salt
        ));
        assert!(!super::verify_chat_lock_passcode("wrong", &hash, &salt));
        assert!(super::verify_chat_lock_passcode(
            "correct horse",
            &super::hash_chat_lock_passcode("correct horse", "fixed"),
            "fixed"
        ));
        assert!(!super::verify_chat_lock_passcode(
            "correct horse",
            &super::hash_chat_lock_passcode("correct horse", "fixed-a"),
            "fixed-b"
        ));
    }

    #[test]
    fn call_link_token_accepts_voice_video_urls_and_raw_tokens() {
        use super::parse_call_link_token;
        assert_eq!(
            parse_call_link_token("https://call.whatsapp.com/voice/AbC123-_xyz").as_deref(),
            Some("AbC123-_xyz")
        );
        assert_eq!(
            parse_call_link_token("  https://call.whatsapp.com/video/VideoTok?source=copy#x  ").as_deref(),
            Some("VideoTok")
        );
        assert_eq!(parse_call_link_token("RawToken_123").as_deref(), Some("RawToken_123"));
        assert_eq!(parse_call_link_token(""), None);
        assert_eq!(parse_call_link_token("   "), None);
        assert_eq!(parse_call_link_token("https://call.whatsapp.com/voice/"), None);
        assert_eq!(parse_call_link_token("https://call.whatsapp.com/voice/a/b"), None);
        assert_eq!(parse_call_link_token("https://call.whatsapp.com/audio/token"), None);
        assert_eq!(parse_call_link_token("https://example.com/voice/token"), None);
        assert_eq!(parse_call_link_token("voice/token"), None);
        assert_eq!(parse_call_link_token("two words"), None);
    }

    #[test]
    fn chat_filters_respect_favorites_labels_and_locked_visibility() {
        use super::{ChatFilter, ChatId, ChatKind, ChatSummary};
        let mut chat = ChatSummary {
            id: ChatId::new("1@s.whatsapp.net"),
            kind: ChatKind::Direct,
            title: "Ada".into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 2,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: true,
            locked: false,
            label_ids: vec!["work".into()],
        };
        assert!(ChatFilter::All.matches(&chat));
        assert!(ChatFilter::Unread.matches(&chat));
        assert!(ChatFilter::Favorites.matches(&chat));
        assert!(ChatFilter::Label("work".into()).matches(&chat));
        assert!(!ChatFilter::Label("family".into()).matches(&chat));
        assert!(!ChatFilter::Locked.matches(&chat));

        chat.locked = true;
        assert!(!ChatFilter::All.matches(&chat));
        assert!(!ChatFilter::Unread.matches(&chat));
        assert!(!ChatFilter::Favorites.matches(&chat));
        assert!(!ChatFilter::Label("work".into()).matches(&chat));
        assert!(ChatFilter::Locked.matches(&chat));
        assert!(!ChatFilter::Archived.matches(&chat));

        chat.locked = false;
        chat.archived = true;
        assert!(ChatFilter::Archived.matches(&chat));
        assert!(!ChatFilter::All.matches(&chat));
        assert!(!ChatFilter::Favorites.matches(&chat));
        assert!(!ChatFilter::Label("work".into()).matches(&chat));
    }
}
