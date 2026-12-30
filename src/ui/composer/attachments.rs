use rune::{El, col, el, icon, row, text};
use rune_kit::{IconButton, IconButtonVariant, glyphs};

use crate::bridge::OutgoingMediaKind;
use crate::domain::QuotedMessage;
use crate::theme::WhatsAppTheme;
use crate::ui::chat::formatted_preview;
use crate::ui::format::{
    MentionLabel, format_jid_phone, label_mentions, phone_display,
};
use crate::ui::state::{AppUiState, ComposerEvent, PendingAttachment};
use crate::ui::typo;

use super::actions::cancel_banner;
use super::{
    ATTACHMENT_DOCUMENT_KEY, ATTACHMENT_HD_KEY, ATTACHMENTS_BAR_KEY, ATTACHMENTS_CLEAR_KEY,
    BANNER_CLOSE_KEY, SMALL, SMALL_STRONG,
};

const ATTACHMENT_TILE: f32 = 64.0;
const ATTACHMENT_VIDEO_NOTE_KEY: &str = "composer/attachment-video-note";

fn attachment_preview(
    s: &AppUiState,
    item: &PendingAttachment,
    t: &WhatsAppTheme,
    scale: f32,
) -> El {
    let tile = el()
        .size(ATTACHMENT_TILE, ATTACHMENT_TILE)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .center();
    let image = matches!(
        item.kind,
        OutgoingMediaKind::Image | OutgoingMediaKind::Sticker
    )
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
        .child(text(label).font(typo::CAPTION_STRONG).color(if selected {
            t.accent
        } else {
            t.text_secondary
        }))
}

pub(super) fn attachments_strip(s: &AppUiState, t: &WhatsAppTheme, scale: f32) -> Option<El> {
    if s.composer.pending_attachments.is_empty() {
        return None;
    }
    let selected = s
        .composer
        .attachment_focus
        .get()
        .filter(|index| *index < s.composer.pending_attachments.len());
    let mut tiles = row().grow(1.0).shrink().min_w(0.0).gap(10.0).flex_wrap();
    for (index, item) in s.composer.pending_attachments.iter().enumerate() {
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
            .focusable(true)
            .press_on_return()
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
            && matches!(
                item.kind,
                OutgoingMediaKind::Image | OutgoingMediaKind::Video
            )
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
            .role("button")
            .label(format!("Attachment {}", item.file_name))
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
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
    let count = s.composer.pending_attachments.len();
    let clear = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Cancel attachments")
        .help("Remove all")
        .on_press(|s: &mut AppUiState| {
            s.clear_pending_attachments();
            s.request_focus_composer();
        })
        .build(&t.kit)
        .key(ATTACHMENTS_CLEAR_KEY);
    let mut header = row().w_full().center_y().gap(8.0).child(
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
        && s.composer.pending_attachments.first().is_some_and(|item| {
            matches!(
                item.kind,
                OutgoingMediaKind::Image | OutgoingMediaKind::Video
            ) && !item.send_as_document
        });
    if view_once_allowed {
        let view_once = s.composer.pending_attachments[0].view_once;
        let ink = if view_once {
            t.accent
        } else {
            t.text_secondary
        };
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
                    s.composer_step(ComposerEvent::ToggleViewOnce);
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
        let item = &s.composer.pending_attachments[index];
        let mut options = row().w_full().gap(8.0).center_y().child(
            text(item.file_name.clone())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .truncate(),
        );
        if item.kind == OutgoingMediaKind::Video
            && !item.gif_playback
            && !item.send_as_document
        {
            let video_note = item.video_note;
            options = options.child(attachment_chip(
                ATTACHMENT_VIDEO_NOTE_KEY,
                if video_note {
                    "Video note".to_owned()
                } else {
                    "Send as video note".to_owned()
                },
                video_note,
                t,
                move |s| s.toggle_attachment_video_note(index),
            ));
        }
        if matches!(
            item.kind,
            OutgoingMediaKind::Image | OutgoingMediaKind::Video
        ) {
            let hd = item.hd;
            options = options.child(attachment_chip(
                ATTACHMENT_HD_KEY,
                if hd {
                    "HD".to_owned()
                } else {
                    "Standard".to_owned()
                },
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

fn quote_preview(s: &AppUiState, quote: &QuotedMessage) -> String {
    if quote
        .remote_jid
        .as_ref()
        .is_some_and(|c| s.is_chat_locked_hidden(c))
    {
        return "Message from a locked chat".to_owned();
    }
    let Some(active) = s.chat.active_chat.id() else {
        return quote.preview.clone();
    };
    let source = quote.remote_jid.as_ref().unwrap_or(active);
    if let Some(message) = s.message(source, &quote.message_id) {
        return formatted_preview(s, message);
    }
    let mut labels: Vec<MentionLabel> = Vec::new();
    if let Some(group) = s.groups.group_info.get(source) {
        for participant in &group.participants {
            let token = participant
                .wire
                .as_deref()
                .unwrap_or_else(|| participant.id.as_str())
                .split('@')
                .next()
                .unwrap_or_default();
            if token.is_empty() {
                continue;
            }
            let label = participant
                .name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    s.contacts
                        .items
                        .get(&participant.id)
                        .map(|contact| contact.display_name())
                })
                .unwrap_or_else(|| {
                    format_jid_phone(participant.id.as_str()).unwrap_or_else(|| {
                        participant
                            .id
                            .as_str()
                            .split('@')
                            .next()
                            .unwrap_or("")
                            .to_owned()
                    })
                });
            labels.push(MentionLabel {
                token: token.to_owned(),
                label: phone_display(&label),
                target: None,
            });
        }
    }
    for (user, contact) in &s.contacts.items {
        let token = user.as_str().split('@').next().unwrap_or_default();
        if token.is_empty() || !token.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        labels.push(MentionLabel {
            token: token.to_owned(),
            label: phone_display(&contact.display_name()),
            target: None,
        });
    }
    label_mentions(&quote.preview, &labels)
}

pub(super) fn banner(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let (title, preview) = if s.composer.is_editing() {
        ("Editing message".to_owned(), None)
    } else {
        let quote = s.composer.reply()?;
        let locked_remote = quote
            .remote_jid
            .as_ref()
            .is_some_and(|c| s.is_chat_locked_hidden(c));
        if locked_remote {
            (
                "Replying to locked chat".to_owned(),
                Some("Message from a locked chat".to_owned()),
            )
        } else {
            let sender = if quote.from_me {
                "You".to_owned()
            } else {
                phone_display(&quote.sender_name)
            };
            (format!("Replying to {sender}"), Some(quote_preview(s, quote)))
        }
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
        .label(if s.composer.is_editing() {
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
