use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::calls::{CallOutcome, format_call_duration};
use super::contacts::SharedContact;
use super::ids::{ChatId, MessageId, UserId};
use super::interactive::{
    InteractiveAction, InteractiveCard, InteractiveHeader, OrderCard, ProductCard,
};
use super::media::{MediaMeta, StickerSound};
use super::message_parts::{
    EventRsvp, LinkPreview, Mention, PollOption, PollVote, QuotedMessage, Reaction, ReceiptState,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageItem {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub sender_id: UserId,
    pub sender_name: String,
    pub outgoing: bool,
    pub timestamp: i64,
    #[serde(default)]
    pub seq: i64,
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
    pub ephemeral_start: i64,
    #[serde(default)]
    pub link_preview: Option<LinkPreview>,
    #[serde(default)]
    pub label_ids: Vec<String>,
}

impl MessageItem {
    pub fn is_view_once_placeholder(&self) -> bool {
        self.view_once && self.kind == MessageKind::Unavailable
    }

    pub fn preview(&self) -> String {
        if !self.view_once {
            return self.kind.preview();
        }
        if self.is_view_once_placeholder() {
            return if self.outgoing {
                VIEW_ONCE_SENT_TEXT.into()
            } else {
                VIEW_ONCE_RECEIVED_TEXT.into()
            };
        }
        match &self.kind {
            MessageKind::Image { .. } => "Photo".into(),
            MessageKind::Video { .. } => "Video".into(),
            MessageKind::Audio { .. } => "Voice message".into(),
            _ => "View once message".into(),
        }
    }

    pub fn cursor(&self) -> MessageCursor {
        MessageCursor {
            timestamp: self.timestamp,
            seq: self.seq,
            id: self.id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageCursor {
    pub timestamp: i64,
    #[serde(default)]
    pub seq: i64,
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
        #[serde(default)]
        ptv: bool,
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
        #[serde(default)]
        live_ended: bool,
        #[serde(default)]
        live_updated_at: Option<i64>,
        #[serde(default)]
        live_expires_at: Option<i64>,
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
    Unsupported,
    Call {
        #[serde(default)]
        call_id: Option<String>,
        #[serde(default)]
        is_video: bool,
        #[serde(default)]
        is_group: bool,
        outcome: CallOutcome,
        #[serde(default)]
        duration_secs: Option<u32>,
    },
    Interactive {
        #[serde(default)]
        cards: Vec<InteractiveCard>,
    },
    Product(Box<ProductCard>),
    Order(OrderCard),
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
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub ephemeral_start: i64,
}

pub const VIEW_ONCE_RECEIVED_TEXT: &str = "View once message. Open it on your phone.";
pub const VIEW_ONCE_SENT_TEXT: &str = "You sent a view once message";
pub const UNAVAILABLE_TEXT: &str = "Waiting for this message. This may take a while.";
pub const UNSUPPORTED_TEXT: &str = "This message isn't supported here. Open it on your phone.";

impl MessageKind {
    pub fn media(&self) -> Option<&MediaMeta> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Interactive { cards } => cards.iter().find_map(|card| card.header.media()),
            Self::Product(card) => card.media.as_ref(),
            Self::Text(_)
            | Self::Poll { .. }
            | Self::Event { .. }
            | Self::Location { .. }
            | Self::ContactCard { .. }
            | Self::GroupInvite { .. }
            | Self::System(_)
            | Self::Unavailable
            | Self::Unsupported
            | Self::Call { .. }
            | Self::Order(_) => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaMeta> {
        match self {
            Self::Image { media, .. }
            | Self::Video { media, .. }
            | Self::Audio { media, .. }
            | Self::Document { media, .. }
            | Self::Sticker { media, .. } => Some(media),
            Self::Interactive { cards } => {
                cards.iter_mut().find_map(|card| card.header.media_mut())
            }
            Self::Product(card) => card.media.as_mut(),
            Self::Text(_)
            | Self::Poll { .. }
            | Self::Event { .. }
            | Self::Location { .. }
            | Self::ContactCard { .. }
            | Self::GroupInvite { .. }
            | Self::System(_)
            | Self::Unavailable
            | Self::Unsupported
            | Self::Call { .. }
            | Self::Order(_) => None,
        }
    }

    pub fn apply_poll_vote(&mut self, vote: PollVote) -> bool {
        let Self::Poll { votes, .. } = self else {
            return false;
        };
        if votes.iter().any(|existing| {
            existing.voter_id == vote.voter_id
                && existing.timestamp > 0
                && vote.timestamp > 0
                && existing.timestamp > vote.timestamp
        }) {
            return false;
        }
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
        if responses.iter().any(|existing| {
            existing.user_id == rsvp.user_id
                && existing.timestamp > 0
                && rsvp.timestamp > 0
                && existing.timestamp > rsvp.timestamp
        }) {
            return false;
        }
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
            Self::Image { media, .. } | Self::Video { media, .. } | Self::Sticker { media, .. } => {
                media
                    .thumbnail_path
                    .clone()
                    .or_else(|| media.local_path.clone())
            }
            Self::Document { media, .. } => media.thumbnail_path.clone(),
            Self::Interactive { .. } | Self::Product(_) => self.media().and_then(|media| {
                media
                    .thumbnail_path
                    .clone()
                    .or_else(|| media.local_path.clone())
            }),
            Self::Order(card) => card.thumbnail_path.clone(),
            _ => None,
        }
    }

    pub fn copy_text(&self) -> Option<String> {
        match self {
            Self::Interactive { .. } | Self::Product(_) | Self::Order(_) => self.searchable_text(),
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
                let parts = [
                    Some(name.clone()),
                    description.clone(),
                    location_name.clone(),
                    location_address.clone(),
                ]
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
                group_name,
                caption,
                ..
            } => {
                let parts = [Some(group_name.clone()), caption.clone()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.trim().is_empty())
                    .collect::<Vec<_>>();
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Interactive { cards } => {
                let mut parts = Vec::new();
                for card in cards {
                    if let InteractiveHeader::Text(text) = &card.header
                        && !text.trim().is_empty()
                    {
                        parts.push(text.clone());
                    }
                    for text in [card.body.as_ref(), card.footer.as_ref()]
                        .into_iter()
                        .flatten()
                    {
                        if !text.trim().is_empty() {
                            parts.push(text.clone());
                        }
                    }
                    for action in &card.actions {
                        if !action.label().trim().is_empty() {
                            parts.push(action.label().to_owned());
                        }
                        match action {
                            InteractiveAction::OpenUrl { url, .. } => {
                                if !url.trim().is_empty() {
                                    parts.push(url.clone());
                                }
                            }
                            InteractiveAction::CallPhone { phone, .. } => {
                                if !phone.trim().is_empty() {
                                    parts.push(phone.clone());
                                }
                            }
                            InteractiveAction::CopyCode { code, .. } => {
                                if !code.trim().is_empty() {
                                    parts.push(code.clone());
                                }
                            }
                            InteractiveAction::SelectFromList { sections, .. } => {
                                for section in sections {
                                    if let Some(title) = section
                                        .title
                                        .as_ref()
                                        .filter(|title| !title.trim().is_empty())
                                    {
                                        parts.push(title.clone());
                                    }
                                    for row in &section.rows {
                                        if !row.title.trim().is_empty() {
                                            parts.push(row.title.clone());
                                        }
                                        if let Some(description) = row
                                            .description
                                            .as_ref()
                                            .filter(|text| !text.trim().is_empty())
                                        {
                                            parts.push(description.clone());
                                        }
                                    }
                                }
                            }
                            InteractiveAction::QuickReply { .. }
                            | InteractiveAction::Unsupported { .. } => {}
                        }
                    }
                }
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Product(card) => {
                let mut parts = Vec::new();
                for text in [
                    card.title.as_ref(),
                    card.description.as_ref(),
                    card.body.as_ref(),
                    card.footer.as_ref(),
                    card.catalog_title.as_ref(),
                    card.retailer_id.as_ref(),
                    card.url.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    if !text.trim().is_empty() {
                        parts.push(text.clone());
                    }
                }
                if let Some(price) = &card.price {
                    parts.push(price.formatted());
                }
                if let Some(price) = &card.sale_price {
                    parts.push(price.formatted());
                }
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Order(card) => {
                let mut parts = Vec::new();
                for text in [card.title.as_ref(), card.message.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    if !text.trim().is_empty() {
                        parts.push(text.clone());
                    }
                }
                if let Some(total) = &card.total {
                    parts.push(total.formatted());
                }
                (!parts.is_empty()).then(|| parts.join("\n"))
            }
            Self::Audio { .. }
            | Self::Sticker { .. }
            | Self::System(_)
            | Self::Unavailable
            | Self::Unsupported
            | Self::Call { .. } => None,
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
            Self::Interactive { cards } => cards
                .iter()
                .find_map(|card| {
                    [
                        card.body.as_deref(),
                        card.header.text(),
                        card.footer.as_deref(),
                        card.actions.first().map(InteractiveAction::label),
                    ]
                    .into_iter()
                    .flatten()
                    .map(str::trim)
                    .find(|text| !text.is_empty())
                })
                .unwrap_or("Interactive message")
                .to_owned(),
            Self::Product(card) => card
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or("Product")
                .to_owned(),
            Self::Order(card) => {
                let text = card
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .or_else(|| {
                        card.message
                            .as_deref()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                    })
                    .map(str::to_owned)
                    .or_else(|| card.total.as_ref().map(|price| price.formatted()));
                text.unwrap_or_else(|| "Order".to_owned())
            }
            Self::Unavailable => UNAVAILABLE_TEXT.into(),
            Self::Unsupported => UNSUPPORTED_TEXT.into(),
            Self::Call {
                is_video,
                is_group,
                outcome,
                duration_secs,
                ..
            } => {
                let (noun_cap, noun_lower) = match (*is_group, *is_video) {
                    (true, true) => ("Group video call", "group video call"),
                    (true, false) => ("Group voice call", "group voice call"),
                    (false, true) => ("Video call", "video call"),
                    (false, false) => ("Voice call", "voice call"),
                };
                match outcome {
                    CallOutcome::Missed => format!("Missed {noun_lower}"),
                    CallOutcome::AcceptedElsewhere => {
                        match duration_secs.filter(|&duration| duration > 0) {
                            Some(duration) => {
                                format!("{noun_cap} · {}", format_call_duration(duration))
                            }
                            None => format!("{noun_cap} · Answered on another device"),
                        }
                    }
                    CallOutcome::RejectedElsewhere => {
                        format!("{noun_cap} · Declined on another device")
                    }
                    CallOutcome::Declined => format!("Declined {noun_lower}"),
                    CallOutcome::Cancelled => format!("Cancelled {noun_lower}"),
                    CallOutcome::Silenced => format!("Silenced {noun_lower}"),
                    CallOutcome::Unavailable => format!("Unavailable {noun_lower}"),
                    CallOutcome::Ongoing => format!("Ongoing {noun_lower}"),
                    CallOutcome::Connected => {
                        match duration_secs.filter(|&duration| duration > 0) {
                            Some(duration) => {
                                format!("{noun_cap} · {}", format_call_duration(duration))
                            }
                            None => noun_cap.to_owned(),
                        }
                    }
                }
            }
        };
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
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
