use std::path::{Path, PathBuf};

use rune::tok::TextStyle;
use rune::{
    ClipboardContent, Color, Cx, El, FileDialogOptions, Key, TextEdit, Tx, col, el, icon, row,
    text,
};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, Placement, Popover, TextArea, TextInput,
    glyphs,
};

use crate::bridge::{OutgoingMediaKind, UiCommand};
use crate::domain::{GroupParticipant, Mention, PresenceState, StickerEntry, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::TIMELINE_KEY;
use crate::ui::format::{
    ATTACH_ICON, EMOJI_ICON, PERSON_ICON, SEND_ICON, STICKER_ICON, VIDEO_ICON, encode_mentions,
    mention_query, phone_display,
};
use crate::ui::rich_cards::{
    POLL_ICON, open_contact_dialog, open_event_dialog, open_poll_dialog,
};
use crate::ui::state::{AppUiState, ComposerPickerTab, PendingAttachment};
use crate::ui::typo;
use crate::ui::widgets::{icon_disc, initials_of, photo_avatar};

pub const COMPOSER_INPUT_KEY: &str = "composer/input";
pub const SEND_BUTTON_KEY: &str = "composer/send";
pub const MIC_BUTTON_KEY: &str = "composer/mic";
pub const EMOJI_BUTTON_KEY: &str = "composer/emoji";
pub const ATTACH_BUTTON_KEY: &str = "composer/attach";
pub const BANNER_CLOSE_KEY: &str = "composer/banner-close";
pub const ATTACHMENTS_BAR_KEY: &str = "composer/attachments";
pub const ATTACHMENTS_CLEAR_KEY: &str = "composer/attachments-clear";
pub const ATTACHMENT_HD_KEY: &str = "composer/attachment-hd";
pub const ATTACHMENT_DOCUMENT_KEY: &str = "composer/attachment-document";
pub const STICKER_IMPORT_KEY: &str = "composer/sticker-import";
pub const GIF_ATTACH_KEY: &str = "composer/gif-attach";
pub const PICKER_TAB_EMOJI_KEY: &str = "composer/picker-tab/emoji";
pub const PICKER_TAB_STICKERS_KEY: &str = "composer/picker-tab/stickers";
pub const PICKER_TAB_GIFS_KEY: &str = "composer/picker-tab/gifs";
const SEND_TO_MIC_COOLDOWN_SECS: f64 = 0.65;
const EMOJI_REOPEN_COOLDOWN_SECS: f64 = 0.25;

const SMALL: TextStyle = typo::CAPTION;
const SMALL_STRONG: TextStyle = typo::CAPTION_STRONG;

pub const EMOJI_CATEGORIES: [(&str, &str, emojis::Group); 8] = [
    ("Smileys", "😀", emojis::Group::SmileysAndEmotion),
    ("People", "👋", emojis::Group::PeopleAndBody),
    ("Nature", "🐻", emojis::Group::AnimalsAndNature),
    ("Food", "🍔", emojis::Group::FoodAndDrink),
    ("Travel", "✈️", emojis::Group::TravelAndPlaces),
    ("Activities", "⚽", emojis::Group::Activities),
    ("Objects", "💡", emojis::Group::Objects),
    ("Symbols", "🔣", emojis::Group::Symbols),
];

const EMOJI_SEARCH_LIMIT: usize = 160;
pub const MENTION_PICKER_KEY: &str = "composer/mentions";
const MENTION_LIMIT: usize = 8;
const MENTION_ROW_H: f32 = 44.0;
const MENTION_VISIBLE_ROWS: f32 = 5.5;

#[derive(Clone)]
pub struct MentionCandidate {
    pub label: String,
    pub token: String,
    pub mention: Mention,
}

fn active_mention(s: &AppUiState) -> Option<(usize, String)> {
    if !s.is_active_chat_group() || s.editing_message.is_some() {
        return None;
    }
    let draft = &s.composer_draft;
    if draft.anchor != draft.focus {
        return None;
    }
    let (at, query) = mention_query(&draft.text, draft.focus)?;
    (s.mention_dismissed != Some(at)).then(|| (at, query.to_owned()))
}

fn participant_label(s: &AppUiState, p: &GroupParticipant) -> String {
    let name = p
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| s.contacts.get(&p.id).map(crate::domain::ContactInfo::display_name))
        .unwrap_or_else(|| match p.id.as_str().split_once('@') {
            Some((digits, "s.whatsapp.net")) => format!("+{digits}"),
            _ => p.id.to_string(),
        });
    phone_display(&name)
}

pub fn mention_candidates(s: &AppUiState) -> Vec<MentionCandidate> {
    let Some((_, query)) = active_mention(s) else {
        return Vec::new();
    };
    let Some(group) = s.active_chat.as_ref().and_then(|c| s.group_info.get(c)) else {
        return Vec::new();
    };
    let needle = query.to_lowercase();
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let mut found: Vec<(bool, MentionCandidate)> = group
        .participants
        .iter()
        .filter(|p| p.name.as_deref() != Some("You"))
        .filter_map(|p| {
            let label = participant_label(s, p);
            let lower = label.to_lowercase();
            let wire = p.wire.clone().unwrap_or_else(|| p.id.0.clone());
            let token = wire.split('@').next().unwrap_or_default().to_owned();
            let by_name = lower.contains(&needle);
            let by_number = !digits.is_empty() && p.id.as_str().contains(&digits);
            if !(needle.is_empty() || by_name || by_number) || token.is_empty() {
                return None;
            }
            let starts = lower.starts_with(&needle)
                || lower.split_whitespace().any(|w| w.starts_with(&needle));
            Some((
                starts,
                MentionCandidate {
                    mention: Mention {
                        token: token.clone(),
                        user: Some(UserId::new(p.id.as_str())),
                        wire: Some(wire),
                    },
                    label,
                    token,
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.label.starts_with('+').cmp(&b.1.label.starts_with('+')))
            .then_with(|| a.1.label.to_lowercase().cmp(&b.1.label.to_lowercase()))
    });
    found.into_iter().take(MENTION_LIMIT).map(|(_, c)| c).collect()
}

pub fn pick_mention(s: &mut AppUiState, index: usize) -> bool {
    let Some((at, _)) = active_mention(s) else {
        return false;
    };
    let Some(candidate) = mention_candidates(s).into_iter().nth(index) else {
        return false;
    };
    let caret = s.composer_draft.focus;
    s.composer_draft.set_selection(at, caret);
    s.composer_draft.insert(&format!("@{} ", candidate.label));
    s.composer_mentions
        .retain(|(label, _, _)| label != &candidate.label);
    s.composer_mentions
        .push((candidate.label, candidate.token, candidate.mention));
    s.mention_index = 0;
    note_draft_changed(s);
    true
}

fn mention_key(s: &mut AppUiState, key: &rune::KeyEvent) -> bool {
    let count = mention_candidates(s).len();
    if count == 0 {
        return false;
    }
    match key.key {
        Key::Down => {
            s.mention_index = (s.mention_index + 1) % count;
            true
        }
        Key::Up => {
            s.mention_index = (s.mention_index + count - 1) % count;
            true
        }
        Key::Enter | Key::Tab => pick_mention(s, s.mention_index.min(count - 1)),
        Key::Escape => {
            s.mention_dismissed = active_mention(s).map(|(at, _)| at);
            true
        }
        _ => false,
    }
}

fn mention_picker(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let candidates = mention_candidates(s);
    if candidates.is_empty() {
        return None;
    }
    let selected = s.mention_index.min(candidates.len() - 1);
    let mut list = col().w_full();
    for (i, candidate) in candidates.iter().enumerate() {
        let user = candidate.mention.user.clone().unwrap_or_else(|| UserId::new(""));
        let avatar = s.contacts.get(&user).and_then(|c| c.avatar_path.as_deref());
        let on = i == selected;
        list = list.child(
            row()
                .key(format!("{MENTION_PICKER_KEY}/{i}"))
                .w_full()
                .h(MENTION_ROW_H)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(if on { t.row_selected } else { rune::Color::default() })
                .hover(t.tok.hover)
                .role("option")
                .a11y_selected(on)
                .label(candidate.label.clone())
                .cursor(rune::Cursor::Pointer)
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut AppUiState| {
                    pick_mention(s, i);
                })
                .child(photo_avatar(
                    s,
                    t,
                    user.as_str(),
                    &initials_of(&candidate.label),
                    avatar,
                    30.0,
                    2.0,
                ))
                .child(
                    text(candidate.label.clone())
                        .font(typo::BODY)
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    let max_h = MENTION_ROW_H * MENTION_VISIBLE_ROWS;
    Some(
        col()
            .key(MENTION_PICKER_KEY)
            .role("listbox")
            .label("Mention someone")
            .w_full()
            .max_h(max_h)
            .padding(4.0)
            .radius(10.0)
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .scroll(rune::ScrollSpec::default())
            .child(list),
    )
}

pub fn submit_composer(s: &mut AppUiState) -> bool {
    let body = s.composer_draft.text.trim().to_owned();
    let has_attachments = !s.pending_attachments.is_empty();
    if body.is_empty() && !has_attachments {
        return false;
    }
    let was_edit = if let Some((chat, message_id)) = s.editing_message.clone() {
        if body.is_empty() {
            return false;
        }
        if s.messages.contains_key(&chat) && s.message(&chat, &message_id).is_none_or(|m| m.deleted)
        {
            s.cancel_edit_preserving_draft();
            s.push_toast("Message is no longer available to edit", true);
            return false;
        }
        s.editing_message = None;
        s.dispatch(UiCommand::EditMessage {
            chat,
            message_id,
            text: body,
        });
        true
    } else if has_attachments {
        let Some(chat) = s.active_chat.clone() else {
            return false;
        };
        let had_selected = s.selected_attachment.is_some();
        if s.selected_attachment.is_none() {
            s.selected_attachment = Some(0);
        }
        if had_selected || !s.composer_draft.text.is_empty() {
            s.sync_selected_attachment_caption();
        }
        let attachments = std::mem::take(&mut s.pending_attachments);
        s.selected_attachment = None;
        let (mut reply_to, mut reply_chat) = s
            .reply_to
            .take()
            .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
        s.prepare_for_send(&chat);
        for attachment in attachments {
            let kind = if attachment.send_as_document {
                OutgoingMediaKind::Document
            } else {
                attachment.kind
            };
            let caption = attachment.caption.trim();
            let caption = (!caption.is_empty()).then(|| caption.to_owned());
            s.dispatch(UiCommand::SendMedia {
                chat: chat.clone(),
                path: attachment.path,
                kind,
                caption,
                reply_to: reply_to.take(),
                reply_chat: reply_chat.take(),
                view_once: attachment.view_once,
                hd: attachment.hd,
                gif_playback: attachment.gif_playback,
            });
        }
        false
    } else {
        let Some(chat) = s.active_chat.clone() else {
            return false;
        };
        let (reply_to, reply_chat) = s
            .reply_to
            .take()
            .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
        let (text, mentions) = encode_mentions(&body, &s.composer_mentions);
        s.prepare_for_send(&chat);
        s.dispatch(UiCommand::SendText {
            chat,
            text,
            reply_to,
            reply_chat,
            mentions,
        });
        false
    };
    s.composer_draft.clear();
    s.composer_mentions.clear();
    s.mention_index = 0;
    s.mention_dismissed = None;
    s.stashed_draft_for_edit = None;
    s.stashed_reply_for_edit = None;
    s.reply_to = None;
    s.emoji_picker_open = false;
    if was_edit {
        s.pending_scroll_bottom = false;
    }
    s.pending_focus_composer = true;
    if let Some(chat) = &s.active_chat {
        s.drafts.remove(chat);
    }
    stop_typing(s);
    true
}

pub fn note_draft_changed(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let empty = s.composer_draft.text.trim().is_empty();
    if !empty {
        let now = std::time::Instant::now();
        s.typing_last_edit = Some(now);
        if s.typing_sent_for.as_ref() != Some(&chat) {
            stop_typing(s);
            s.typing_sent_for = Some(chat.clone());
            s.typing_last_sent = Some(now);
            s.dispatch(UiCommand::SetTyping {
                chat,
                state: PresenceState::Composing,
            });
        }
    } else {
        stop_typing(s);
    }
}

fn stop_typing(s: &mut AppUiState) {
    s.typing_last_edit = None;
    s.typing_last_sent = None;
    if let Some(chat) = s.typing_sent_for.take() {
        s.dispatch(UiCommand::SetTyping {
            chat,
            state: PresenceState::Available,
        });
    }
}

pub fn insert_emoji(s: &mut AppUiState, emoji: &str) {
    s.composer_draft.insert(emoji);
    s.pending_focus_composer = true;
    note_draft_changed(s);
}

pub fn cancel_banner(s: &mut AppUiState) -> bool {
    if s.editing_message.is_some() {
        s.cancel_edit_preserving_draft();
        s.pending_focus_composer = true;
        return true;
    }
    if s.clear_pending_attachments() {
        s.pending_focus_composer = true;
        return true;
    }
    if s.reply_to.take().is_some() {
        s.pending_focus_composer = true;
        return true;
    }
    false
}

pub fn infer_media_kind(path: &Path) -> OutgoingMediaKind {
    crate::media::infer_outgoing_kind(path)
}

fn stage_attachment_with(
    s: &mut AppUiState,
    path: PathBuf,
    temp_file: bool,
    kind: OutgoingMediaKind,
    gif_playback: bool,
) -> bool {
    if s.active_chat.is_none() {
        if temp_file {
            let _ = std::fs::remove_file(&path);
        }
        return false;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("attachment")
        .to_owned();
    if !s.pending_attachments.is_empty() {
        for existing in &mut s.pending_attachments {
            existing.view_once = false;
        }
    }
    let caption = if s.pending_attachments.is_empty() && s.editing_message.is_none() {
        s.composer_draft.text.clone()
    } else {
        String::new()
    };
    s.pending_attachments.push(PendingAttachment {
        path,
        kind,
        file_name,
        temp_file,
        view_once: false,
        caption,
        hd: false,
        send_as_document: false,
        gif_playback,
    });
    if s.pending_attachments.len() == 1 {
        s.selected_attachment = Some(0);
    }
    s.pending_focus_composer = true;
    true
}

pub fn stage_attachment(s: &mut AppUiState, path: PathBuf, temp_file: bool) -> bool {
    let kind = infer_media_kind(&path);
    stage_attachment_with(s, path, temp_file, kind, false)
}

pub fn stage_gif_attachment(s: &mut AppUiState, path: PathBuf, temp_file: bool) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let kind = if extension.as_deref() == Some("gif") {
        OutgoingMediaKind::Image
    } else {
        infer_media_kind(&path)
    };
    stage_attachment_with(s, path, temp_file, kind, true)
}

fn handle_composer_paste(s: &mut AppUiState, content: &ClipboardContent, tx: &mut Tx) -> bool {
    let files = content.files();
    if !files.is_empty() {
        let mut staged = false;
        for (path, _) in crate::desktop::classify_dropped_files(files) {
            staged |= stage_attachment(s, path, false);
        }
        if staged {
            tx.focus(COMPOSER_INPUT_KEY, false);
            return true;
        }
    }
    if let Some(image) = content.image() {
        match crate::desktop::save_pasted_png(image.png()) {
            Ok(path) => {
                if stage_attachment(s, path, true) {
                    tx.focus(COMPOSER_INPUT_KEY, false);
                }
            }
            Err(error) => s.push_toast(format!("Couldn't paste image: {error}"), true),
        }
        return true;
    }
    false
}

fn open_attach_dialog(s: &AppUiState, tx: &mut Tx) {
    let Some(captured_chat) = s.active_chat.clone() else {
        return;
    };
    let mut options = FileDialogOptions::new()
        .filter("All files", &["*"])
        .filter("Images", &["jpg", "jpeg", "png", "gif", "webp", "heic"])
        .filter("Videos", &["mp4", "mov", "mkv", "webm"])
        .filter("Audio", &["mp3", "ogg", "opus", "m4a", "wav"]);
    options.title = "Attach a file".into();
    tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result {
            if s.active_chat.as_ref() != Some(&captured_chat) {
                s.push_toast("Attachment cancelled because you switched chats", false);
                return;
            }
            stage_attachment(s, path, false);
        }
    });
}

pub fn composer_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let scale = cx.env().scale;
    let mut bar = col()
        .key("composer")
        .w_full()
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(12.0)
        .py(8.0)
        .gap(6.0);
    if let Some(picker) = mention_picker(s, t) {
        bar = bar.child(picker);
    }
    if let Some(banner) = banner(s, t) {
        bar = bar.child(banner);
    }
    if let Some(strip) = attachments_strip(s, t, scale) {
        bar = bar.child(strip);
    }
    if s.recording_voice {
        return bar.child(crate::ui::media::voice_recording_bar(s, t));
    }
    bar.child(input_row(s, t, layer))
}

const ATTACHMENT_TILE: f32 = 64.0;

fn attachment_preview(s: &AppUiState, item: &PendingAttachment, t: &WhatsAppTheme, scale: f32) -> El {
    let tile = el()
        .size(ATTACHMENT_TILE, ATTACHMENT_TILE)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .center();
    let image = matches!(item.kind, OutgoingMediaKind::Image | OutgoingMediaKind::Sticker)
        .then(|| crate::ui::media::load_image_scaled(s, &item.path, ATTACHMENT_TILE, scale))
        .flatten()
        .filter(|img| img.size().is_some());
    if let Some(img) = image {
        return tile.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(img.pixels(), rune::SurfaceFit::Fill),
        );
    }
    let glyph = match item.kind {
        OutgoingMediaKind::Image | OutgoingMediaKind::Sticker => &glyphs::FILE_IMAGE,
        OutgoingMediaKind::Video => &glyphs::TRIANGLE_RIGHT,
        OutgoingMediaKind::Audio => &glyphs::MIC,
        OutgoingMediaKind::Document => &glyphs::FILE_TEXT,
    };
    let ext = std::path::Path::new(&item.file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.chars().take(4).collect::<String>().to_ascii_uppercase())
        .unwrap_or_default();
    tile.child(
        col()
            .gap(4.0)
            .items_center()
            .child(icon(glyph, 20.0).color(t.accent))
            .child(text(ext).font(typo::BADGE).color(t.text_secondary)),
    )
}

fn attachment_badge(label: &str, t: &WhatsAppTheme) -> El {
    el().pin(Some(4.0), Some(4.0), None, None)
        .h(16.0)
        .px(5.0)
        .radius(4.0)
        .center()
        .fill(t.accent)
        .child(text(label).font(typo::BADGE).color(t.on_accent))
}

fn attachment_chip(
    key: &'static str,
    label: String,
    selected: bool,
    t: &WhatsAppTheme,
    action: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .h(26.0)
        .px(10.0)
        .center_y()
        .radius(13.0)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .fill(if selected {
            t.accent.alpha(0.16)
        } else {
            t.tok.card
        })
        .border(
            1.0,
            if selected {
                t.accent.alpha(0.5)
            } else {
                t.separator
            },
        )
        .on_press(move |s: &mut AppUiState| action(s))
        .child(
            text(label)
                .font(typo::CAPTION_STRONG)
                .color(if selected { t.accent } else { t.text_secondary }),
        )
}

fn attachments_strip(s: &AppUiState, t: &WhatsAppTheme, scale: f32) -> Option<El> {
    if s.pending_attachments.is_empty() {
        return None;
    }
    let selected = s
        .selected_attachment
        .filter(|index| *index < s.pending_attachments.len());
    let mut tiles = row().grow(1.0).shrink().min_w(0.0).gap(10.0).flex_wrap();
    for (index, item) in s.pending_attachments.iter().enumerate() {
        let remove = el()
            .key(format!("composer/attachment-remove/{index}"))
            .pin(None, Some(-6.0), Some(-6.0), None)
            .size(22.0, 22.0)
            .radius(11.0)
            .center()
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .role("button")
            .label(format!("Remove {}", item.file_name))
            .cursor(rune::Cursor::Pointer)
            .hover(t.tok.hover)
            .on_press(move |s: &mut AppUiState| s.remove_pending_attachment(index))
            .child(icon(&glyphs::CLOSE, 12.0).color(t.text_secondary));
        let is_selected = selected == Some(index);
        let mut preview = el()
            .size(ATTACHMENT_TILE, ATTACHMENT_TILE)
            .radius(10.0)
            .clip_rounded(10.0)
            .child(attachment_preview(s, item, t, scale))
            .child(remove);
        if item.gif_playback {
            preview = preview.child(attachment_badge("GIF", t));
        } else if item.send_as_document {
            preview = preview.child(attachment_badge("DOC", t));
        } else if item.hd
            && matches!(item.kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video)
        {
            preview = preview.child(attachment_badge("HD", t));
        }
        if is_selected {
            preview = preview.outline(2.0, 2.0, t.accent);
        }
        let tile = col()
            .key(format!("composer/attachment/{index}"))
            .w(ATTACHMENT_TILE + 8.0)
            .gap(4.0)
            .items_center()
            .child(preview)
            .child(
                text(item.file_name.clone())
                    .font(typo::META)
                    .color(if is_selected {
                        t.text
                    } else {
                        t.text_secondary
                    })
                    .w_full()
                    .truncate()
                    .align(rune::Align::Center),
            )
            .on_press(move |s: &mut AppUiState| {
                s.select_attachment(index);
            });
        tiles = tiles.child(tile);
    }
    let count = s.pending_attachments.len();
    let clear = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Cancel attachments")
        .help("Remove all")
        .on_press(|s: &mut AppUiState| {
            s.clear_pending_attachments();
            s.pending_focus_composer = true;
        })
        .build(&t.kit)
        .key(ATTACHMENTS_CLEAR_KEY);
    let mut header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            text(if count == 1 {
                "1 attachment".to_owned()
            } else {
                format!("{count} attachments")
            })
            .font(typo::CAPTION_STRONG)
            .color(t.text_secondary)
            .grow(1.0),
        );
    let view_once_allowed = count == 1
        && s.pending_attachments.first().is_some_and(|item| {
            matches!(item.kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video)
                && !item.send_as_document
        });
    if view_once_allowed {
        let view_once = s.pending_attachments[0].view_once;
        let ink = if view_once { t.accent } else { t.text_secondary };
        header = header.child(
            el().key("composer/view-once")
                .h(26.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(13.0)
                .fill(if view_once {
                    t.accent.alpha(0.14)
                } else {
                    rune::Color::default()
                })
                .role("checkbox")
                .label("View once")
                .checked(view_once)
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(|s: &mut AppUiState| {
                    if let Some(item) = s.pending_attachments.first_mut() {
                        item.view_once = !item.view_once;
                    }
                })
                .child(icon(&glyphs::EYE, 14.0).color(ink))
                .child(text("View once").font(SMALL_STRONG).color(ink)),
        );
    }
    let header = header.child(clear);
    let mut bar = col()
        .key(ATTACHMENTS_BAR_KEY)
        .w_full()
        .radius(12.0)
        .fill(t.chat_bg)
        .pl(12.0)
        .pr(6.0)
        .pt(4.0)
        .pb(10.0)
        .gap(6.0)
        .child(header)
        .child(tiles);
    if let Some(index) = selected {
        let item = &s.pending_attachments[index];
        let mut options = row().w_full().gap(8.0).center_y().child(
            text(item.file_name.clone())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .truncate(),
        );
        if matches!(item.kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video) {
            let hd = item.hd;
            options = options.child(attachment_chip(
                ATTACHMENT_HD_KEY,
                if hd { "HD".to_owned() } else { "Standard".to_owned() },
                hd,
                t,
                move |s| s.toggle_attachment_hd(index),
            ));
            let as_document = item.send_as_document;
            options = options.child(attachment_chip(
                ATTACHMENT_DOCUMENT_KEY,
                if as_document {
                    "Sent as document".to_owned()
                } else {
                    "Send as document".to_owned()
                },
                as_document,
                t,
                move |s| s.toggle_attachment_document(index),
            ));
        }
        bar = bar.child(options);
    }
    Some(bar)
}

fn banner(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let (title, preview) = if s.editing_message.is_some() {
        ("Editing message".to_owned(), None)
    } else {
        let quote = s.reply_to.as_ref()?;
        (
            format!("Replying to {}", phone_display(&quote.sender_name)),
            Some(quote.preview.clone()),
        )
    };
    let mut body = col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(text(title).font(SMALL_STRONG).color(t.accent).truncate());
    if let Some(preview) = preview {
        body = body.child(text(preview).font(SMALL).color(t.text_secondary).truncate());
    }
    let close = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label(if s.editing_message.is_some() {
            "Cancel edit"
        } else {
            "Cancel reply"
        })
        .on_press(|s: &mut AppUiState| {
            cancel_banner(s);
        })
        .build(&t.kit)
        .key(BANNER_CLOSE_KEY);
    Some(
        row()
            .key("composer/banner")
            .w_full()
            .radius(8.0)
            .fill(t.chat_bg)
            .clip_rounded(8.0)
            .center_y()
            .gap(10.0)
            .pr(4.0)
            .child(el().w(4.0).h(40.0).fill(t.accent))
            .child(body)
            .child(close),
    )
}

fn submit_and_focus(s: &mut AppUiState, tx: &mut Tx) {
    if submit_composer(s) {
        s.last_send_clock = Some(tx.clock());
        if s.pending_scroll_bottom {
            tx.scroll_to_bottom(TIMELINE_KEY);
        }
        tx.focus(COMPOSER_INPUT_KEY, false);
    }
}

fn input_row(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    row()
        .key("composer/row")
        .w_full()
        .items_end()
        .gap(4.0)
        .child(
            row()
                .h(40.0)
                .center_y()
                .gap(2.0)
                .child(emoji_control(s, t, layer))
                .child(attach_control(s, t, layer)),
        )
        .child(composer_input(s, t))
        .child(row().h(40.0).center_y().child(send_or_mic_action(s, t)))
}

fn attach_menu_item(
    t: &WhatsAppTheme,
    key: &'static str,
    label: &'static str,
    glyph: &'static rune::Icon,
    action: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            s.attach_menu_open = false;
            action(s);
        })
        .child(icon(glyph, 16.0).color(t.text_secondary))
        .child(
            text(label)
                .font(typo::UI)
                .color(t.text)
                .grow(1.0),
        )
}

fn attach_menu(_s: &AppUiState, t: &WhatsAppTheme) -> El {
    let file_item = el()
        .key("composer/attach-file")
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .role("button")
        .label("Attach file")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
            s.attach_menu_open = false;
            open_attach_dialog(s, tx);
        })
        .child(icon(&glyphs::FILE, 16.0).color(t.text_secondary))
        .child(
            text("Attach file")
                .font(typo::UI)
                .color(t.text)
                .grow(1.0),
        );
    col()
        .key("composer/attach-menu-items")
        .w_full()
        .gap(2.0)
        .child(file_item)
        .child(rune::rule(1.0, t.separator))
        .child(attach_menu_item(
            t,
            "composer/attach-poll",
            "Poll",
            &POLL_ICON,
            open_poll_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-event",
            "Event",
            &glyphs::CALENDAR,
            open_event_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-contact",
            "Contact",
            &PERSON_ICON,
            open_contact_dialog,
        ))
}

fn attach_control(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    let trigger = IconButton::new(&ATTACH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Attach")
        .pressed(s.attach_menu_open)
        .on_press(|s: &mut AppUiState| {
            s.attach_menu_open = !s.attach_menu_open;
            if s.attach_menu_open {
                s.emoji_picker_open = false;
            }
        })
        .build(&t.kit)
        .key(ATTACH_BUTTON_KEY);
    let popover = Popover::new("composer/attach-menu")
        .trigger(trigger)
        .open(s.attach_menu_open)
        .placement(Placement::TopStart)
        .gutter(10.0)
        .padding(4.0)
        .width(210.0)
        .label("Attach")
        .on_close(|s: &mut AppUiState| s.attach_menu_open = false);
    let popover = if s.attach_menu_open {
        popover.child(attach_menu(s, t))
    } else {
        popover
    };
    popover.build(&t.kit, layer)
}

fn emoji_control(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    let k = &t.kit;
    let emoji_trigger = IconButton::new(&EMOJI_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Emoji")
        .pressed(s.emoji_picker_open)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
            if s.emoji_picker_open {
                s.emoji_picker_open = false;
            } else if s
                .emoji_closed_clock
                .is_none_or(|at| (tx.clock() - at).abs() >= EMOJI_REOPEN_COOLDOWN_SECS)
            {
                s.emoji_picker_open = true;
                if !s.stickers_loaded {
                    s.dispatch(UiCommand::LoadStickers);
                }
            }
        })
        .build(k)
        .key(EMOJI_BUTTON_KEY);
    let popover = Popover::new("composer/emoji-picker")
        .trigger(emoji_trigger)
        .open(s.emoji_picker_open)
        .placement(Placement::TopStart)
        .gutter(10.0)
        .padding(0.0)
        .width(352.0)
        .label("Emoji, stickers and GIFs")
        .non_blocking_dismiss(true)
        .on_close_tx(|s: &mut AppUiState, tx| {
            s.emoji_picker_open = false;
            s.emoji_closed_clock = Some(tx.clock());
        });
    let popover = if s.emoji_picker_open {
        popover.child(composer_picker(s, t))
    } else {
        popover
    };
    popover.build(k, layer)
}

fn composer_input(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let placeholder = if s.pending_attachments.is_empty() {
        "Type a message"
    } else {
        "Add a caption"
    };
    let field = TextArea::new(&s.composer_draft)
        .placeholder(placeholder)
        .plain()
        .auto_grow(1, 6)
        .on_edit(|s: &mut AppUiState| &mut s.composer_draft)
        .on_change(|s: &mut AppUiState, _tx| {
            if !s.pending_attachments.is_empty() {
                s.sync_selected_attachment_caption();
            }
            s.mention_index = 0;
            if s.mention_dismissed.is_some()
                && mention_query(&s.composer_draft.text, s.composer_draft.focus).map(|(at, _)| at)
                    != s.mention_dismissed
            {
                s.mention_dismissed = None;
            }
            note_draft_changed(s);
        })
        .on_key_preview(|s: &mut AppUiState, key, _tx| mention_key(s, key))
        .on_input_paste(handle_composer_paste)
        .on_submit(submit_and_focus)
        .on_key(|s: &mut AppUiState, key, tx| {
            if composer_format_shortcut(s, key) {
                return true;
            }
            match key.key {
                Key::Escape => cancel_banner(s),
                Key::PageUp => {
                    tx.scroll_page(TIMELINE_KEY, -1);
                    true
                }
                Key::PageDown => {
                    tx.scroll_page(TIMELINE_KEY, 1);
                    true
                }
                _ => false,
            }
        })
        .build(&t.kit)
        .key(COMPOSER_INPUT_KEY);
    row()
        .grow(1.0)
        .shrink()
        .min_h(40.0)
        .center_y()
        .px(6.0)
        .radius(20.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .child(field.grow(1.0).shrink())
}

fn composer_format_shortcut(s: &mut AppUiState, ev: &rune::KeyEvent) -> bool {
    let m = ev.mods;
    if !(m.cmd || m.ctrl) || m.alt {
        return false;
    }
    let c = match &ev.key {
        Key::Command(c) => c.to_ascii_lowercase(),
        Key::Text(text) if !text.is_empty() => {
            let mut chars = text.chars();
            let Some(first) = chars.next() else {
                return false;
            };
            if chars.next().is_some() {
                return false;
            }
            first.to_ascii_lowercase()
        }
        _ => return false,
    };
    let marker = match (c, m.shift) {
        ('b', false) => '*',
        ('i', false) => '_',
        ('e', false) => '`',
        ('x', true) => '~',
        _ => return false,
    };
    wrap_composer_selection(s, marker)
}

pub fn wrap_composer_selection(s: &mut AppUiState, marker: char) -> bool {
    let edit = &mut s.composer_draft;
    let (start, end) = edit.range();
    let selected = edit.selected().to_owned();
    let marker_len = marker.len_utf8();
    if selected.is_empty() {
        edit.set_selection(start, start);
        edit.insert(&format!("{marker}{marker}"));
        edit.set_selection(start + marker_len, start + marker_len);
    } else if selected.len() >= marker_len * 2
        && selected.starts_with(marker)
        && selected.ends_with(marker)
    {
        let inner = selected[marker_len..selected.len() - marker_len].to_owned();
        edit.set_selection(start, end);
        edit.insert(&inner);
        edit.set_selection(start, start + inner.len());
    } else {
        edit.set_selection(start, end);
        edit.insert(&format!("{marker}{selected}{marker}"));
        edit.set_selection(start + marker_len, start + marker_len + selected.len());
    }
    if !s.pending_attachments.is_empty() {
        s.sync_selected_attachment_caption();
    }
    note_draft_changed(s);
    true
}

pub fn send_sticker(s: &mut AppUiState, entry: &StickerEntry) -> bool {
    let Some(chat) = s.active_chat.clone() else {
        return false;
    };
    if entry.path.as_os_str().is_empty() {
        return false;
    }
    let now = crate::ui::format::now_ts();
    if let Some(stored) = s
        .stickers
        .iter_mut()
        .find(|item| item.filehash == entry.filehash)
    {
        stored.recent = true;
        stored.last_used = now;
    }
    let (reply_to, reply_chat) = s
        .reply_to
        .take()
        .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::SendMedia {
        chat,
        path: entry.path.clone(),
        kind: OutgoingMediaKind::Sticker,
        caption: None,
        reply_to,
        reply_chat,
        view_once: false,
        hd: false,
        gif_playback: false,
    });
    s.emoji_picker_open = false;
    s.pending_focus_composer = true;
    true
}

pub fn recent_gif_paths(s: &AppUiState) -> Vec<PathBuf> {
    let mut found: Vec<(i64, PathBuf)> = Vec::new();
    for list in s.messages.values() {
        for msg in list {
            if msg.deleted || !msg.kind.is_gif() {
                continue;
            }
            let Some(media) = msg.kind.media() else {
                continue;
            };
            let Some(path) = media.local_path.clone() else {
                continue;
            };
            if !(s.bridge.is_none() || path.is_file()) {
                continue;
            }
            if found.iter().any(|(_, existing)| existing == &path) {
                continue;
            }
            found.push((msg.timestamp, path));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut paths: Vec<PathBuf> = found.into_iter().take(12).map(|(_, path)| path).collect();
    if let Some(cache_dir) = &s.media_cache_dir {
        for dir in [cache_dir.clone(), cache_dir.join("wa")] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut extra: Vec<(std::time::SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    let is_gif = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
                    if !is_gif || paths.contains(&path) {
                        return None;
                    }
                    Some((entry.metadata().ok()?.modified().ok()?, path))
                })
                .collect();
            extra.sort_by_key(|entry| std::cmp::Reverse(entry.0));
            for (_, path) in extra {
                if paths.len() >= 12 {
                    break;
                }
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

fn open_gif_dialog(_s: &AppUiState, tx: &mut Tx) {
    let mut options = FileDialogOptions::new()
        .filter("GIFs", &["gif", "mp4"])
        .filter("All files", &["*"]);
    options.title = "Attach GIF".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result
            && stage_gif_attachment(s, path, false)
        {
            s.emoji_picker_open = false;
            s.pending_focus_composer = true;
        }
    });
}

fn open_sticker_dialog(_s: &AppUiState, tx: &mut Tx) {
    let mut options = FileDialogOptions::new().filter("WebP stickers", &["webp"]);
    options.title = "Import sticker".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result {
            s.dispatch(UiCommand::ImportSticker { path });
        }
    });
}

fn send_or_mic_action(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let can_send = !s.composer_draft.text.trim().is_empty() || !s.pending_attachments.is_empty();
    if can_send {
        let label = if s.editing_message.is_some() {
            "Save edit"
        } else {
            "Send"
        };
        icon_disc(SEND_BUTTON_KEY, 40.0, label, &SEND_ICON, 20.0, t.on_accent)
            .fill(t.accent)
            .hover(t.accent.alpha(0.88))
            .press_scale(0.94)
            .on_press(submit_and_focus)
    } else {
        IconButton::new(&glyphs::MIC)
            .variant(IconButtonVariant::GhostMuted)
            .label("Record voice message")
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                if s.last_send_clock
                    .is_some_and(|at| (tx.clock() - at).abs() < SEND_TO_MIC_COOLDOWN_SECS)
                {
                    return;
                }
                s.stop_audio_playback();
                s.recording_voice = true;
                s.recording_elapsed_secs = 0.0;
                s.voice_recording_action = crate::ui::state::VoiceRecordingAction::None;
            })
            .build(&t.kit)
            .key(MIC_BUTTON_KEY)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EmojiPickerTarget {
    Composer,
    Reaction,
}

fn emoji_prefix(target: EmojiPickerTarget) -> &'static str {
    match target {
        EmojiPickerTarget::Composer => "composer",
        EmojiPickerTarget::Reaction => "reaction",
    }
}

fn emoji_item_key(target: EmojiPickerTarget, glyph: &str) -> String {
    match target {
        EmojiPickerTarget::Composer => format!("emoji/{glyph}"),
        EmojiPickerTarget::Reaction => format!("reaction/emoji/{glyph}"),
    }
}

fn emoji_search_field(s: &AppUiState, target: EmojiPickerTarget) -> &TextEdit {
    match target {
        EmojiPickerTarget::Composer => &s.emoji_search,
        EmojiPickerTarget::Reaction => &s.reaction_emoji_search,
    }
}

fn emoji_search_field_mut(s: &mut AppUiState, target: EmojiPickerTarget) -> &mut TextEdit {
    match target {
        EmojiPickerTarget::Composer => &mut s.emoji_search,
        EmojiPickerTarget::Reaction => &mut s.reaction_emoji_search,
    }
}

fn emoji_category_index(s: &AppUiState, target: EmojiPickerTarget) -> usize {
    match target {
        EmojiPickerTarget::Composer => s.emoji_category,
        EmojiPickerTarget::Reaction => s.reaction_emoji_category,
    }
}

fn set_emoji_category(s: &mut AppUiState, target: EmojiPickerTarget, index: usize) {
    match target {
        EmojiPickerTarget::Composer => s.emoji_category = index,
        EmojiPickerTarget::Reaction => s.reaction_emoji_category = index,
    }
}

fn pick_emoji(s: &mut AppUiState, target: EmojiPickerTarget, glyph: &'static str) {
    match target {
        EmojiPickerTarget::Composer => insert_emoji(s, glyph),
        EmojiPickerTarget::Reaction => {
            let Some((chat, message_id)) = s.reaction_picker_for.clone() else {
                return;
            };
            s.dispatch(UiCommand::React {
                chat,
                message_id,
                emoji: glyph.to_owned(),
            });
            s.close_reaction_picker();
        }
    }
}

pub(crate) fn reaction_emoji_picker(s: &AppUiState, t: &WhatsAppTheme) -> El {
    emoji_picker_panel(s, t, EmojiPickerTarget::Reaction)
}

fn composer_picker(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let body = match s.composer_picker_tab {
        ComposerPickerTab::Emoji => emoji_picker_content(s, t, EmojiPickerTarget::Composer),
        ComposerPickerTab::Stickers => stickers_picker_body(s, t),
        ComposerPickerTab::Gifs => gifs_picker_body(s, t),
    };
    col()
        .key("composer/emoji-body")
        .instant_changes()
        .w_full()
        .h(380.0)
        .gap(6.0)
        .child(composer_picker_tabs(s, t))
        .child(body)
}

fn composer_picker_tab(
    key: &'static str,
    label: &'static str,
    selected: bool,
    tab: ComposerPickerTab,
    t: &WhatsAppTheme,
) -> El {
    let mut chip = el().key(key)
        .h(32.0)
        .px(12.0)
        .center_y()
        .radius(8.0)
        .role("tab")
        .a11y_selected(selected)
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.select_composer_picker_tab(tab));
    if selected {
        chip = chip.fill(t.accent.alpha(0.14));
    }
    chip.child(
        text(label)
            .font(SMALL_STRONG)
            .color(if selected { t.accent } else { t.text_secondary }),
    )
}

fn composer_picker_tabs(s: &AppUiState, t: &WhatsAppTheme) -> El {
    row()
        .w_full()
        .px(8.0)
        .pt(8.0)
        .gap(4.0)
        .child(composer_picker_tab(
            PICKER_TAB_EMOJI_KEY,
            "Emoji",
            s.composer_picker_tab == ComposerPickerTab::Emoji,
            ComposerPickerTab::Emoji,
            t,
        ))
        .child(composer_picker_tab(
            PICKER_TAB_STICKERS_KEY,
            "Stickers",
            s.composer_picker_tab == ComposerPickerTab::Stickers,
            ComposerPickerTab::Stickers,
            t,
        ))
        .child(composer_picker_tab(
            PICKER_TAB_GIFS_KEY,
            "GIFs",
            s.composer_picker_tab == ComposerPickerTab::Gifs,
            ComposerPickerTab::Gifs,
            t,
        ))
}

fn picker_heading(label: &str, t: &WhatsAppTheme) -> El {
    text(label.to_owned())
        .font(SMALL_STRONG)
        .color(t.text_secondary)
        .px(6.0)
        .pt(4.0)
}

fn stickers_picker_body(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut favorites: Vec<&StickerEntry> = s
        .stickers
        .iter()
        .filter(|entry| entry.favorite && !entry.path.as_os_str().is_empty())
        .collect();
    let mut recents: Vec<&StickerEntry> = s
        .stickers
        .iter()
        .filter(|entry| entry.recent && !entry.favorite && !entry.path.as_os_str().is_empty())
        .collect();
    favorites.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.filehash.cmp(&b.filehash)));
    recents.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.filehash.cmp(&b.filehash)));
    let mut content = col().w_full().gap(4.0).px(6.0).pb(8.0);
    if favorites.is_empty() && recents.is_empty() {
        content = content
            .child(
                text(if s.stickers_loaded {
                    "No stickers yet"
                } else {
                    "Loading stickers…"
                })
                .font(SMALL_STRONG)
                .color(t.text)
                .w_full()
                .center()
                .pt(28.0),
            )
            .child(
                text("Favorite a sticker or import a .webp file")
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .center(),
            );
    } else {
        if !favorites.is_empty() {
            content = content
                .child(picker_heading("Favorites", t))
                .child(sticker_grid(s, &favorites, t));
        }
        if !recents.is_empty() {
            content = content
                .child(picker_heading("Recent", t))
                .child(sticker_grid(s, &recents, t));
        }
    }
    let import = el().key(STICKER_IMPORT_KEY).child(
        Button::new("Import sticker (.webp)")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| open_sticker_dialog(s, tx))
            .build(&t.kit),
    );
    col().key("composer/stickers-panel")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(
            col().key("composer/stickers-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(content),
        )
        .child(row().w_full().px(10.0).pb(8.0).child(import))
}

fn sticker_grid(s: &AppUiState, entries: &[&StickerEntry], t: &WhatsAppTheme) -> El {
    let mut grid = row().w_full().flex_wrap().gap(6.0).px(4.0);
    for entry in entries {
        let preview = crate::ui::media::load_image_scaled(s, &entry.path, 70.0, 2.0)
            .filter(|image| image.size().is_some());
        let mut tile = el().key(format!("sticker-tile/{}", entry.filehash))
            .size(74.0, 74.0)
            .radius(10.0)
            .clip_rounded(10.0)
            .center()
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label("Send sticker");
        tile = match preview {
            Some(image) => tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
            ),
            None => tile.child(
                icon(&STICKER_ICON, 28.0).color(t.text_secondary),
            ),
        };
        let owned = (*entry).clone();
        grid = grid.child(tile.on_press(move |s: &mut AppUiState| {
            send_sticker(s, &owned);
        }));
    }
    grid
}

fn gifs_picker_body(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let gifs = recent_gif_paths(s);
    let mut content = col().w_full().gap(6.0).px(6.0).pb(8.0);
    if gifs.is_empty() {
        content = content
            .child(
                text("No GIFs yet")
                    .font(SMALL_STRONG)
                    .color(t.text)
                    .w_full()
                    .center()
                    .pt(28.0),
            )
            .child(
                text("Attach a .gif or .mp4 to send it as a GIF")
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .center(),
            );
    } else {
        let mut grid = row().w_full().flex_wrap().gap(6.0).px(4.0);
        for path in gifs.iter().take(12) {
            let preview = crate::ui::media::load_image_scaled(s, path, 150.0, 2.0)
                .filter(|image| image.size().is_some());
            let mut tile = el().key(format!("gif-tile/{}", path.display()))
                .size(150.0, 96.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .center()
                .fill(Color::BLACK.alpha(if t.dark { 0.35 } else { 0.12 }))
                .border(1.0, t.separator)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .cursor(rune::Cursor::Pointer)
                .role("button")
                .label("Attach GIF");
            tile = match preview {
                Some(image) => tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                ),
                None => tile.child(
                    col()
                        .gap(4.0)
                        .items_center()
                        .child(icon(&VIDEO_ICON, 24.0).color(t.text_secondary))
                        .child(
                            text("GIF")
                                .font(typo::BADGE)
                                .color(t.text_secondary),
                        ),
                ),
            };
            let chosen = path.clone();
            grid = grid.child(tile.on_press(move |s: &mut AppUiState| {
                if stage_gif_attachment(s, chosen.clone(), false) {
                    s.emoji_picker_open = false;
                    s.pending_focus_composer = true;
                }
            }));
        }
        content = content.child(picker_heading("Recent GIFs", t)).child(grid);
    }
    let attach = el().key(GIF_ATTACH_KEY).child(
        Button::new("Attach GIF (.gif / .mp4)")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| open_gif_dialog(s, tx))
            .build(&t.kit),
    );
    col().key("composer/gifs-panel")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(
            col().key("composer/gifs-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(content),
        )
        .child(row().w_full().px(10.0).pb(8.0).child(attach))
}

fn emoji_picker_panel(s: &AppUiState, t: &WhatsAppTheme, target: EmojiPickerTarget) -> El {
    let prefix = emoji_prefix(target);
    col()
        .key(format!("{prefix}/emoji-body"))
        .instant_changes()
        .w_full()
        .h(380.0)
        .gap(6.0)
        .pt(10.0)
        .child(emoji_picker_content(s, t, target))
}

fn emoji_picker_content(s: &AppUiState, t: &WhatsAppTheme, target: EmojiPickerTarget) -> El {
    let prefix = emoji_prefix(target);
    let search = TextInput::new(emoji_search_field(s, target))
        .placeholder("Search emoji")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .on_edit(move |s: &mut AppUiState| emoji_search_field_mut(s, target))
        .on_submit(move |s: &mut AppUiState, _tx| {
            let query = emoji_search_field(s, target).text.trim().to_lowercase();
            let category = emoji_category_index(s, target);
            if let Some(first) = emoji_list(&query, category).first().map(|e| e.as_str()) {
                pick_emoji(s, target, first);
            }
        })
        .on_key(move |s: &mut AppUiState, key, _tx| {
            if key.key != rune::Key::Escape {
                return false;
            }
            match target {
                EmojiPickerTarget::Composer => {
                    s.emoji_picker_open = false;
                    s.emoji_search.clear();
                }
                EmojiPickerTarget::Reaction => s.close_reaction_picker(),
            }
            s.pending_focus_composer = true;
            true
        })
        .build(&t.kit)
        .key(format!("{prefix}/emoji-search"));

    let query = emoji_search_field(s, target).text.trim().to_lowercase();
    let category = emoji_category_index(s, target).min(EMOJI_CATEGORIES.len() - 1);
    let heading = if query.is_empty() {
        EMOJI_CATEGORIES[category].0
    } else {
        "Search results"
    };
    let grid_content_key = format!("{prefix}/emoji-grid-content");

    col()
        .key(format!("{prefix}/emoji-content"))
        .instant_changes()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(row().px(10.0).child(search.grow(1.0)))
        .child(emoji_tabs(query.is_empty(), category, t, target))
        .child(rune::rule(1.0, t.separator))
        .child(
            text(heading)
                .font(SMALL_STRONG)
                .color(t.text_secondary)
                .px(12.0),
        )
        .child(
            col()
                .key(format!("{prefix}/emoji-grid"))
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .pb(8.0)
                .scroll(rune::ScrollSpec::default())
                .child(rune::memo(
                    grid_content_key,
                    (prefix, query.as_str(), category, t.dark),
                    || emoji_grid(&query, category, t, target),
                )),
        )
}

fn emoji_tabs(
    show_selection: bool,
    category: usize,
    t: &WhatsAppTheme,
    target: EmojiPickerTarget,
) -> El {
    let prefix = emoji_prefix(target);
    let mut tabs = row().w_full().justify_between().px(6.0);
    for (i, (label, glyph, _)) in EMOJI_CATEGORIES.iter().enumerate() {
        let selected = show_selection && i == category;
        let underline = el().w(20.0).h(2.0).radius(1.0).fill(if selected {
            t.accent
        } else {
            t.accent.alpha(0.0)
        });
        tabs = tabs.child(
            col()
                .key(format!("{prefix}/emoji-tab/{i}"))
                .center()
                .gap(3.0)
                .size(36.0, 34.0)
                .radius(6.0)
                .hover(t.separator)
                .label(*label)
                .role("tab")
                .opacity(if selected { 1.0 } else { 0.6 })
                .child(text(*glyph).font(TextStyle::new(17.0, 400.0)))
                .child(underline)
                .on_press(move |s: &mut AppUiState| {
                    set_emoji_category(s, target, i);
                    emoji_search_field_mut(s, target).clear();
                }),
        );
    }
    tabs
}

fn emoji_list(query: &str, category: usize) -> Vec<&'static emojis::Emoji> {
    let category = category.min(EMOJI_CATEGORIES.len() - 1);
    if query.is_empty() {
        EMOJI_CATEGORIES[category].2.emojis().collect()
    } else {
        emojis::iter()
            .filter(|e| e.name().contains(query) || e.shortcodes().any(|c| c.contains(query)))
            .take(EMOJI_SEARCH_LIMIT)
            .collect()
    }
}

fn emoji_grid(
    query: &str,
    category: usize,
    t: &WhatsAppTheme,
    target: EmojiPickerTarget,
) -> El {
    let list = emoji_list(query, category);
    if list.is_empty() {
        return row().w_full().px(6.0).child(
            text("No emoji found")
                .font(SMALL)
                .color(t.text_secondary)
                .py(24.0)
                .w_full()
                .center(),
        );
    }
    let mut grid = row().w_full().flex_wrap().px(6.0);
    for e in list {
        let glyph = e.as_str();
        grid = grid.child(
            el().key(emoji_item_key(target, glyph))
                .size(37.0, 37.0)
                .center()
                .radius(8.0)
                .hover(t.separator)
                .label(e.name())
                .role("button")
                .child(text(glyph).font(typo::EMOJI_LARGE))
                .on_press(move |s: &mut AppUiState| pick_emoji(s, target, glyph)),
        );
    }
    grid
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime, TextEdit};

    use super::*;
    use crate::domain::ChatId;

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(true);
        let mut layer = Vec::new();
        let composer = composer_view(s, &t, cx, &mut layer);
        col()
            .w_full()
            .h_full()
            .justify_end()
            .child(composer)
            .children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (720.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn state() -> AppUiState {
        AppUiState {
            active_chat: Some(ChatId::new("1@s.whatsapp.net")),
            ..Default::default()
        }
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    #[test]
    fn infers_media_kinds() {
        assert_eq!(
            infer_media_kind(Path::new("a/B.JPG")),
            OutgoingMediaKind::Image
        );
        assert_eq!(
            infer_media_kind(Path::new("clip.mov")),
            OutgoingMediaKind::Video
        );
        assert_eq!(
            infer_media_kind(Path::new("note.opus")),
            OutgoingMediaKind::Audio
        );
        assert_eq!(
            infer_media_kind(Path::new("report.pdf")),
            OutgoingMediaKind::Document
        );
        assert_eq!(
            infer_media_kind(Path::new("does-not-exist/Makefile")),
            OutgoingMediaKind::Document
        );
    }

    #[test]
    fn rapid_double_click_on_send_does_not_start_voice_recording() {
        let mut s = state();
        s.composer_draft = TextEdit::new("quick msg");
        let mut rt = runtime(s);
        rt.click(SEND_BUTTON_KEY);
        rt.frame(0.1);
        assert!(has_key(&rt, MIC_BUTTON_KEY));
        rt.click(MIC_BUTTON_KEY);
        rt.frame(0.1);
        assert!(!rt.state.recording_voice);
        rt.frame(1.0);
        rt.click(MIC_BUTTON_KEY);
        rt.frame(0.0);
        assert!(rt.state.recording_voice);
    }

    #[test]
    fn staged_attachment_waits_for_send_and_escape_cancels() {
        let mut s = state();
        assert!(stage_attachment(&mut s, PathBuf::from("photo.png"), false));
        let mut rt = runtime(s);
        assert!(has_key(&rt, ATTACHMENTS_BAR_KEY));
        assert!(has_key(&rt, SEND_BUTTON_KEY));
        assert!(rt.state.dispatched_commands.is_empty());
        rt.update(|s, _| {
            assert!(cancel_banner(s));
        });
        rt.frame(0.0);
        assert!(rt.state.pending_attachments.is_empty());
        assert!(!has_key(&rt, ATTACHMENTS_BAR_KEY));
    }

    #[test]
    fn attach_menu_opens_creation_flows() {
        let mut rt = runtime(state());
        rt.click(ATTACH_BUTTON_KEY);
        rt.frame(0.0);
        assert!(rt.state.attach_menu_open);
        for key in [
            "composer/attach-file",
            "composer/attach-poll",
            "composer/attach-event",
            "composer/attach-contact",
        ] {
            assert!(has_key(&rt, key), "missing {key}");
        }
        rt.click("composer/attach-poll");
        rt.frame(0.0);
        assert!(!rt.state.attach_menu_open);
        assert!(rt.state.create_poll_dialog.is_some());

        rt.update(|s, tx| {
            assert!(crate::ui::root::close_topmost_overlay(s));
            assert!(s.create_poll_dialog.is_none());
            let _ = tx;
        });
        rt.frame(0.0);
        rt.click(ATTACH_BUTTON_KEY);
        rt.frame(0.0);
        rt.click("composer/attach-event");
        rt.frame(0.0);
        assert!(rt.state.create_event_dialog.is_some());
        rt.update(|s, _| {
            assert!(crate::ui::root::close_topmost_overlay(s));
        });
        rt.frame(0.0);
        rt.click(ATTACH_BUTTON_KEY);
        rt.frame(0.0);
        rt.click("composer/attach-contact");
        rt.frame(0.0);
        assert!(rt.state.create_contact_dialog.is_some());
    }

    #[test]
    fn view_once_toggle_only_applies_to_single_photo_or_video_and_reaches_send() {
        let mut s = state();
        assert!(stage_attachment(&mut s, PathBuf::from("photo.png"), false));
        let mut rt = runtime(s);
        assert!(has_key(&rt, "composer/view-once"));
        rt.click("composer/view-once");
        rt.frame(0.0);
        assert!(rt.state.pending_attachments[0].view_once);
        rt.click(SEND_BUTTON_KEY);
        rt.frame(0.0);
        assert!(rt.state.dispatched_commands.iter().any(|command| matches!(
            command,
            UiCommand::SendMedia { view_once: true, .. }
        )));

        let mut s = state();
        assert!(stage_attachment(&mut s, PathBuf::from("photo.png"), false));
        assert!(stage_attachment(&mut s, PathBuf::from("clip.mp4"), false));
        let rt = runtime(s);
        assert!(!has_key(&rt, "composer/view-once"));
        assert!(rt.state.pending_attachments.iter().all(|item| !item.view_once));
    }

    #[test]
    fn emoji_trigger_second_click_closes_picker() {
        let mut rt = runtime(state());
        rt.click(EMOJI_BUTTON_KEY);
        rt.frame(0.5);
        assert!(rt.state.emoji_picker_open);
        rt.click(EMOJI_BUTTON_KEY);
        rt.frame(0.0);
        assert!(!rt.state.emoji_picker_open);
        rt.frame(0.5);
        rt.click(EMOJI_BUTTON_KEY);
        rt.frame(0.0);
        assert!(rt.state.emoji_picker_open);
    }

    fn command_key(c: char, shift: bool) -> rune::KeyEvent {
        rune::KeyEvent {
            key: Key::Command(c),
            mods: rune::Mods {
                cmd: true,
                ctrl: true,
                shift,
                ..rune::Mods::default()
            },
        }
    }

    #[test]
    fn formatting_shortcuts_wrap_toggle_and_keep_selection() {
        let mut s = state();
        s.composer_draft = TextEdit::new("hello world");
        s.composer_draft.set_selection(0, 5);
        assert!(composer_format_shortcut(&mut s, &command_key('b', false)));
        assert_eq!(s.composer_draft.text, "*hello* world");
        assert_eq!(s.composer_draft.selected(), "hello");
        assert!(composer_format_shortcut(&mut s, &command_key('i', false)));
        assert_eq!(s.composer_draft.text, "*_hello_* world");
        assert_eq!(s.composer_draft.selected(), "hello");
        assert!(!composer_format_shortcut(&mut s, &command_key('u', false)));

        s.composer_draft = TextEdit::new("~gone~");
        s.composer_draft.set_selection(0, 6);
        assert!(composer_format_shortcut(&mut s, &command_key('x', true)));
        assert_eq!(s.composer_draft.text, "gone");
        assert_eq!(s.composer_draft.selected(), "gone");

        s.composer_draft = TextEdit::new("abc");
        s.composer_draft.set_caret(1);
        assert!(composer_format_shortcut(&mut s, &command_key('e', false)));
        assert_eq!(s.composer_draft.text, "a``bc");
        assert_eq!(s.composer_draft.focus, 2);
        s.composer_draft = TextEdit::new("abc");
        s.composer_draft.set_caret(1);
        let text_key = rune::KeyEvent {
            key: Key::Text("b".into()),
            mods: command_key('b', false).mods,
        };
        assert!(composer_format_shortcut(&mut s, &text_key));
        assert_eq!(s.composer_draft.text, "a**bc");
    }

    #[test]
    fn attachments_keep_individual_captions_and_send_options() {
        let mut s = state();
        s.composer_draft = TextEdit::new("first");
        assert!(stage_attachment(&mut s, PathBuf::from("a.png"), false));
        assert_eq!(s.selected_attachment, Some(0));
        assert_eq!(s.pending_attachments[0].caption, "first");
        assert!(stage_attachment(&mut s, PathBuf::from("b.png"), false));
        s.composer_draft = TextEdit::new("first updated");
        s.sync_selected_attachment_caption();
        assert!(s.select_attachment(1));
        assert_eq!(s.composer_draft.text, "");
        s.composer_draft = TextEdit::new("second");
        s.sync_selected_attachment_caption();
        s.toggle_attachment_hd(1);
        s.toggle_attachment_document(1);
        assert!(submit_composer(&mut s));
        let sent: Vec<(PathBuf, OutgoingMediaKind, Option<String>, bool, bool)> = s
            .dispatched_commands
            .iter()
            .filter_map(|command| match command {
                UiCommand::SendMedia {
                    path,
                    kind,
                    caption,
                    hd,
                    gif_playback,
                    ..
                } => Some((path.clone(), *kind, caption.clone(), *hd, *gif_playback)),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            vec![
                (
                    PathBuf::from("a.png"),
                    OutgoingMediaKind::Image,
                    Some("first updated".into()),
                    false,
                    false,
                ),
                (
                    PathBuf::from("b.png"),
                    OutgoingMediaKind::Document,
                    Some("second".into()),
                    true,
                    false,
                ),
            ]
        );
        assert!(s.pending_attachments.is_empty());
        assert_eq!(s.selected_attachment, None);
    }

    #[test]
    fn gif_attachments_stage_with_gif_playback_and_submit_it() {
        let mut s = state();
        assert!(stage_gif_attachment(&mut s, PathBuf::from("loop.gif"), false));
        assert_eq!(s.pending_attachments[0].kind, OutgoingMediaKind::Image);
        assert!(s.pending_attachments[0].gif_playback);
        s.composer_draft = TextEdit::new("funny");
        s.sync_selected_attachment_caption();
        assert!(submit_composer(&mut s));
        assert!(matches!(
            s.dispatched_commands.last(),
            Some(UiCommand::SendMedia {
                gif_playback: true,
                caption: Some(caption),
                ..
            }) if caption == "funny"
        ));

        let mut s = state();
        assert!(stage_gif_attachment(&mut s, PathBuf::from("clip.mp4"), false));
        assert_eq!(s.pending_attachments[0].kind, OutgoingMediaKind::Video);
        assert!(s.pending_attachments[0].gif_playback);
    }

    #[test]
    fn sticker_tile_sends_immediately_and_tab_requests_catalog() {
        let mut s = state();
        let entry = StickerEntry {
            filehash: "hash".into(),
            path: PathBuf::from("x.webp"),
            favorite: true,
            recent: false,
            last_used: 10,
            width: Some(512),
            height: Some(512),
        };
        s.stickers = vec![entry.clone()];
        assert!(send_sticker(&mut s, &entry));
        assert!(matches!(
            s.dispatched_commands.last(),
            Some(UiCommand::SendMedia {
                kind: OutgoingMediaKind::Sticker,
                path,
                ..
            }) if path == Path::new("x.webp")
        ));
        assert!(s.stickers[0].recent);
        assert!(!s.emoji_picker_open);

        let mut s = state();
        s.select_composer_picker_tab(ComposerPickerTab::Stickers);
        assert_eq!(s.composer_picker_tab, ComposerPickerTab::Stickers);
        assert!(
            s.dispatched_commands
                .contains(&UiCommand::LoadStickers)
        );
    }

    #[test]
    fn recent_gif_paths_collect_gif_messages_newest_first() {
        use crate::domain::{MediaMeta, MessageId, MessageItem, MessageKind, ReceiptState, UserId};
        let mut s = state();
        let chat_id = ChatId::new("1@s.whatsapp.net");
        let gif = |id: &str, timestamp: i64, path: &str, gif: bool| MessageItem {
            id: MessageId::new(id),
            chat_id: chat_id.clone(),
            sender_id: UserId::new("1@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp,
            kind: MessageKind::Video {
                media: MediaMeta {
                    local_path: Some(PathBuf::from(path)),
                    ..MediaMeta::default()
                },
                caption: None,
                duration_secs: None,
                gif_playback: gif,
            },
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        };
        s.messages.insert(
            chat_id.clone(),
            vec![
                gif("old", 10, "old.mp4", true),
                gif("movie", 20, "movie.mp4", false),
                gif("new", 30, "new.mp4", true),
                gif("dup", 40, "new.mp4", true),
            ],
        );
        assert_eq!(
            recent_gif_paths(&s),
            vec![PathBuf::from("new.mp4"), PathBuf::from("old.mp4")]
        );
    }
}
