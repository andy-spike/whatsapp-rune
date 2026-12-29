use std::hash::{Hash, Hasher};

use crate::domain::{MediaMeta, MediaStatus, MessageItem, MessageKind, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::widgets::mention_labels;

use super::bubbles::sender_avatar_path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineRowModel {
    Single(usize),
    Album(Vec<usize>),
}

fn album_eligible(msg: &MessageItem) -> bool {
    if msg.deleted
        || msg.edited
        || msg.view_once
        || msg.reply_to.is_some()
        || !msg.reactions.is_empty()
    {
        return false;
    }
    match &msg.kind {
        MessageKind::Image { .. } => true,
        MessageKind::Video {
            gif_playback, ptv, ..
        } => !*gif_playback && !*ptv,
        _ => false,
    }
}

fn same_album_sender(a: &MessageItem, b: &MessageItem) -> bool {
    a.sender_id == b.sender_id
        && a.outgoing == b.outgoing
        && b.timestamp >= a.timestamp
        && b.timestamp - a.timestamp <= 60
}

pub fn group_timeline_rows(messages: &[MessageItem]) -> Vec<TimelineRowModel> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < messages.len() {
        let mut end = i + 1;
        if album_eligible(&messages[i]) {
            while end < messages.len()
                && album_eligible(&messages[end])
                && same_album_sender(&messages[end - 1], &messages[end])
            {
                end += 1;
            }
        }
        if end - i >= 2 {
            rows.push(TimelineRowModel::Album((i..end).collect()));
            i = end;
        } else {
            rows.push(TimelineRowModel::Single(i));
            i += 1;
        }
    }
    rows
}

pub(super) struct RowContext<'a> {
    pub(super) theme: &'a WhatsAppTheme,
    pub(super) is_group: bool,
    pub(super) own: Option<&'a UserId>,
    pub(super) scale: f32,
    pub(super) pane_px: f32,
    pub(super) bubble_max_w: f32,
    pub(super) media_max_w: f32,
    pub(super) now: i64,
}

pub(super) fn message_row_version(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.id.hash(&mut h);
    msg.timestamp.hash(&mut h);
    msg.sender_id.hash(&mut h);
    msg.sender_name.hash(&mut h);
    if let Some(contact) = s.contacts.items.get(&msg.sender_id) {
        contact.name.hash(&mut h);
        contact.push_name.hash(&mut h);
    }
    msg.outgoing.hash(&mut h);
    msg.edited.hash(&mut h);
    msg.deleted.hash(&mut h);
    msg.starred.hash(&mut h);
    msg.forwarded.hash(&mut h);
    msg.receipt.hash(&mut h);
    msg.view_once.hash(&mut h);
    msg.view_once_opened.hash(&mut h);
    msg.kept.hash(&mut h);
    msg.ephemeral_expiration.hash(&mut h);
    msg.label_ids.hash(&mut h);
    if let Some(preview) = &msg.link_preview {
        preview.url.hash(&mut h);
        preview.title.hash(&mut h);
        preview.description.hash(&mut h);
        preview.canonical_url.hash(&mut h);
        preview.thumbnail_path.hash(&mut h);
    }
    if let Some(q) = &msg.reply_to {
        q.message_id.hash(&mut h);
        q.sender_name.hash(&mut h);
        q.preview.hash(&mut h);
        q.thumbnail_path.hash(&mut h);
    }
    for r in &msg.reactions {
        r.emoji.hash(&mut h);
        r.sender_id.hash(&mut h);
    }
    hash_message_kind(&msg.kind, &mut h);
    if matches!(msg.kind, MessageKind::Event { .. }) {
        s.chat
            .event_plus_ones
            .get(&(msg.chat_id.clone(), msg.id.clone()))
            .copied()
            .hash(&mut h);
    }
    if let MessageKind::Interactive { cards } = &msg.kind {
        for card_index in 0..cards.len() {
            format!(
                "{:?}",
                s.interactive
                    .card_answer(&msg.chat_id, &msg.id, card_index)
            )
            .hash(&mut h);
        }
    }
    if !msg.mentions.is_empty() {
        for m in mention_labels(s, msg) {
            m.label.hash(&mut h);
            m.target.hash(&mut h);
        }
    }
    ctx.is_group.hash(&mut h);
    new_day.hash(&mut h);
    continued.hash(&mut h);
    ctx.own.hash(&mut h);
    (s.chat.highlight.is_highlighted(&msg.id)).hash(&mut h);
    (s.chat.highlight.is_fading(&msg.id)).hash(&mut h);
    if !s.composer.poll_votes_open.is_empty() && matches!(msg.kind, MessageKind::Poll { .. }) {
        s.composer
            .poll_votes_open
            .contains(&(msg.chat_id.clone(), msg.id.clone()))
            .hash(&mut h);
    } else {
        false.hash(&mut h);
    }
    s.session.own_user_id.hash(&mut h);
    s.composer
        .reaction
        .is_picker_for(&msg.chat_id, &msg.id)
        .hash(&mut h);
    s.composer
        .reaction
        .is_details_for(&msg.chat_id, &msg.id)
        .hash(&mut h);
    s.selection_active_for(&msg.chat_id).hash(&mut h);
    s.is_message_selected(&msg.chat_id, &msg.id).hash(&mut h);
    let playing_this = s.audio.is_playing_target(&msg.chat_id, &msg.id);
    playing_this.hash(&mut h);
    if playing_this {
        s.audio.is_paused().hash(&mut h);
        s.audio.speed.to_bits().hash(&mut h);
        (s.audio.position_secs() as u32).hash(&mut h);
        ((s.audio.progress() * 40.0) as u32).hash(&mut h);
    }
    let video_active = s.media.video_playback.is_active_for(&msg.chat_id, &msg.id);
    video_active.hash(&mut h);
    if video_active && let Some(status) = s.media.video_playback.status() {
        status.playing.hash(&mut h);
        status.muted.hash(&mut h);
        status.frame_index.hash(&mut h);
        ((status.progress.clamp(0.0, 1.0) * 100.0) as u32).hash(&mut h);
    }
    s.video_is_loading(&msg.chat_id, &msg.id).hash(&mut h);
    match s
        .media
        .inline_gif_cache
        .preview_image(&msg.chat_id, &msg.id)
    {
        Some(image) => {
            true.hash(&mut h);
            image.id().hash(&mut h);
        }
        None => false.hash(&mut h),
    }
    ctx.theme.dark.hash(&mut h);
    ctx.scale.to_bits().hash(&mut h);
    (ctx.pane_px.round() as i32).hash(&mut h);
    (ctx.bubble_max_w.round() as i32).hash(&mut h);
    (ctx.media_max_w.round() as i32).hash(&mut h);
    s.runtime.image_cache.is_some().hash(&mut h);
    if new_day {
        (ctx.now / 3600).hash(&mut h);
    }
    s.comment_count(&msg.chat_id, &msg.id).hash(&mut h);
    s.is_announcement_chat(&msg.chat_id).hash(&mut h);
    if ctx.is_group && !msg.outgoing && !continued {
        sender_avatar_path(s, &msg.sender_id).hash(&mut h);
    }
    h.finish()
}

fn hash_media_meta(media: &MediaMeta, h: &mut impl Hasher) {
    media.mime_type.hash(h);
    media.size_bytes.hash(h);
    media.width.hash(h);
    media.height.hash(h);
    media.local_path.hash(h);
    media.thumbnail_path.hash(h);
    match &media.status {
        MediaStatus::NotDownloaded => 0u8.hash(h),
        MediaStatus::Downloading(p) => {
            1u8.hash(h);
            ((p.clamp(0.0, 1.0) * 100.0).round() as u32).hash(h);
        }
        MediaStatus::Ready => 2u8.hash(h),
        MediaStatus::Failed(err) => {
            3u8.hash(h);
            err.hash(h);
        }
        MediaStatus::Unavailable => 4u8.hash(h),
        MediaStatus::Deleted => 5u8.hash(h),
        MediaStatus::DeletedPermanently => 6u8.hash(h),
    }
}

fn hash_message_kind(kind: &MessageKind, h: &mut impl Hasher) {
    match kind {
        MessageKind::Text(body) => {
            0u8.hash(h);
            body.hash(h);
        }
        MessageKind::Image { media, caption } => {
            1u8.hash(h);
            hash_media_meta(media, h);
            caption.hash(h);
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
            gif_playback,
            ptv,
        } => {
            2u8.hash(h);
            hash_media_meta(media, h);
            caption.hash(h);
            duration_secs.hash(h);
            gif_playback.hash(h);
            ptv.hash(h);
        }
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => {
            3u8.hash(h);
            hash_media_meta(media, h);
            duration_secs.hash(h);
            ptt.hash(h);
            waveform.hash(h);
        }
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => {
            4u8.hash(h);
            hash_media_meta(media, h);
            file_name.hash(h);
            caption.hash(h);
        }
        MessageKind::Sticker { media, sound } => {
            5u8.hash(h);
            hash_media_meta(media, h);
            sound.hash(h);
        }
        MessageKind::Poll {
            question,
            options,
            selectable_count,
            is_quiz,
            correct_option,
            votes,
        } => {
            8u8.hash(h);
            question.hash(h);
            for option in options {
                option.name.hash(h);
            }
            selectable_count.hash(h);
            is_quiz.hash(h);
            correct_option.hash(h);
            for vote in votes {
                vote.voter_id.hash(h);
                vote.voter_name.hash(h);
                for selected in &vote.selected {
                    selected.hash(h);
                }
                vote.timestamp.hash(h);
            }
        }
        MessageKind::Event {
            name,
            description,
            start_time,
            end_time,
            location_name,
            location_address,
            join_link,
            canceled,
            extra_guests_allowed,
            responses,
        } => {
            9u8.hash(h);
            name.hash(h);
            description.hash(h);
            start_time.hash(h);
            end_time.hash(h);
            location_name.hash(h);
            location_address.hash(h);
            join_link.hash(h);
            canceled.hash(h);
            extra_guests_allowed.hash(h);
            for response in responses {
                response.user_id.hash(h);
                response.user_name.hash(h);
                response.status.hash(h);
                response.extra_guests.hash(h);
                response.timestamp.hash(h);
            }
        }
        MessageKind::Location {
            latitude,
            longitude,
            name,
            address,
            live,
            live_ended,
            live_updated_at,
            live_expires_at,
        } => {
            10u8.hash(h);
            latitude.to_bits().hash(h);
            longitude.to_bits().hash(h);
            name.hash(h);
            address.hash(h);
            live.hash(h);
            live_ended.hash(h);
            live_updated_at.hash(h);
            live_expires_at.hash(h);
        }
        MessageKind::ContactCard { contacts } => {
            11u8.hash(h);
            for contact in contacts {
                contact.display_name.hash(h);
                contact.vcard.hash(h);
                contact.phones.hash(h);
            }
        }
        MessageKind::GroupInvite {
            group_jid,
            group_name,
            invite_code,
            expiration,
            caption,
        } => {
            12u8.hash(h);
            group_jid.hash(h);
            group_name.hash(h);
            invite_code.hash(h);
            expiration.hash(h);
            caption.hash(h);
        }
        MessageKind::System(body) => {
            6u8.hash(h);
            body.hash(h);
        }
        MessageKind::Unavailable => 7u8.hash(h),
        MessageKind::Unsupported => 15u8.hash(h),
        MessageKind::Call {
            call_id,
            is_video,
            is_group,
            outcome,
            duration_secs,
        } => {
            13u8.hash(h);
            call_id.hash(h);
            is_video.hash(h);
            is_group.hash(h);
            outcome.hash(h);
            duration_secs.hash(h);
        }
        MessageKind::Interactive { .. } | MessageKind::Product(_) | MessageKind::Order(_) => {
            14u8.hash(h);
            format!("{kind:?}").hash(h);
        }
    }
}
pub fn own_user_id(msgs: &[MessageItem]) -> Option<UserId> {
    msgs.iter()
        .find(|m| m.outgoing && !m.sender_id.as_str().is_empty())
        .map(|m| m.sender_id.clone())
}
