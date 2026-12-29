use rune::{Color, Cursor, El, SurfaceFit, Tx, col, el, icon, row, text};

use crate::bridge::UiCommand;
use crate::domain::{
    CallOutcome, ChatId, LinkPreview, MessageId, MessageItem, MessageKind, QuotedMessage,
    format_call_duration,
};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{VIDEO_CALL_ICON, VOICE_CALL_ICON};
use crate::ui::format::{open_link, phone_display};
use crate::ui::state::{AppUiState, DEFAULT_MESSAGE_PAGE_SIZE, PendingJumpEvent};
use crate::ui::typo;
use crate::ui::widgets::identity_color;

use super::timeline::jump_to_message;
use super::{META, SENDER};

const CARD_RADIUS: f32 = 8.0;

fn quote_color(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    quote: &QuotedMessage,
) -> Color {
    let lookup_chat = quote.remote_jid.as_ref().unwrap_or(chat_id);
    match s.message(lookup_chat, &quote.message_id) {
        Some(original) if original.outgoing => t.accent_ink,
        Some(original) => identity_color(t, original.sender_id.as_str()),
        None if quote.from_me => t.accent_ink,
        None => s
            .contacts
            .items
            .values()
            .find(|contact| contact.display_name() == quote.sender_name)
            .map_or_else(
                || identity_color(t, &quote.sender_name),
                |contact| identity_color(t, contact.id.as_str()),
            ),
    }
}

fn link_domain(url: &str) -> String {
    let without = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = without.split(['/', '?', '#']).next().unwrap_or(without);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        url.to_owned()
    } else {
        host.to_owned()
    }
}

pub(super) fn link_preview_card(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    preview: &LinkPreview,
    scale: f32,
) -> El {
    let target = preview
        .canonical_url
        .as_deref()
        .filter(|url| !url.is_empty())
        .unwrap_or(preview.url.as_str())
        .to_owned();
    let domain = link_domain(&target);
    let thumbnail = preview
        .thumbnail_path
        .as_ref()
        .filter(|path| crate::ui::widgets::path_is_file_cached(path))
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, 64.0, scale))
        .filter(|image| image.size().is_some());
    let title = preview
        .title
        .clone()
        .filter(|title| !title.trim().is_empty());
    let description = preview
        .description
        .clone()
        .filter(|description| !description.trim().is_empty());
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(domain).font(META).color(t.text_secondary).truncate());
    if let Some(title) = title {
        info = info.child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .max_lines(2)
                .wrap_anywhere(),
        );
    }
    if let Some(description) = description {
        info = info.child(
            text(description)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .max_lines(2)
                .wrap_anywhere(),
        );
    }
    let mut card = row()
        .key(format!("link-preview/{}", msg.id))
        .w_full()
        .gap(10.0)
        .center_y()
        .px(10.0)
        .py(8.0)
        .radius(CARD_RADIUS)
        .fill(t.text.alpha(0.06))
        .role("link")
        .label(format!("Open link {target}"))
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |_s: &mut AppUiState| open_link(&target));
    if let Some(image) = thumbnail {
        card = card.child(
            el().size(64.0, 64.0).radius(6.0).clip_rounded(6.0).child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            ),
        );
    }
    card.child(info)
}

pub(super) fn quote_card(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    msg_id: &MessageId,
    quote: &QuotedMessage,
    scale: f32,
) -> El {
    let locked_remote = quote
        .remote_jid
        .as_ref()
        .is_some_and(|c| s.is_chat_locked_hidden(c));
    let bar_color = if locked_remote {
        identity_color(t, "Locked chat")
    } else {
        quote_color(s, t, chat_id, quote)
    };
    let sender_label = if locked_remote {
        "Locked chat".to_owned()
    } else if quote.from_me {
        "You".to_owned()
    } else {
        phone_display(&quote.sender_name)
    };
    let preview_label = if locked_remote {
        "Message from a locked chat".to_owned()
    } else {
        quote.preview.clone()
    };
    let chat = chat_id.clone();
    let remote_chat = quote.remote_jid.clone().filter(|remote| remote != chat_id);
    let target = quote.message_id.clone();
    let thumbnail = if locked_remote {
        None
    } else {
        quote
            .thumbnail_path
            .as_deref()
            .filter(|path| crate::ui::widgets::path_is_file_cached(path))
            .and_then(|path| crate::ui::media::load_image_scaled(s, path, 36.0, scale))
            .filter(|image| image.size().is_some())
    };
    let mut card = row()
        .key(format!("quote/{msg_id}"))
        .w_full()
        .min_w(0.0)
        .corners([CARD_RADIUS; 4])
        .clip_rounded(CARD_RADIUS)
        .fill(t.text.alpha(0.06));
    if locked_remote {
        card = card.label("Message from a locked chat");
    } else {
        card = card
            .hover(t.text.alpha(0.09))
            .press(t.text.alpha(0.12))
            .role("button")
            .label("Jump to quoted message")
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                if let Some(remote_chat) = &remote_chat {
                    if s.is_chat_locked_hidden(remote_chat) {
                        return;
                    }
                    s.select_chat(remote_chat.clone());
                    if s.chat.active_chat.id() != Some(remote_chat) {
                        return;
                    }
                    let loaded = s
                        .chat
                        .messages
                        .get(remote_chat)
                        .is_some_and(|list| list.iter().any(|m| m.id == target));
                    s.set_highlighted_message(Some(target.clone()));
                    if loaded
                        && (s.chat.history_loaded.contains(remote_chat)
                            || s.runtime.bridge.is_none())
                    {
                        let _ = s.chat.pending_jump.step(PendingJumpEvent::ClearAround);
                        s.clear_scroll_bottom();
                        s.request_reveal(remote_chat.clone(), target.clone());
                    } else {
                        s.request_messages_around(
                            remote_chat.clone(),
                            target.clone(),
                            DEFAULT_MESSAGE_PAGE_SIZE,
                        );
                    }
                } else {
                    if s.is_chat_locked_hidden(&chat) {
                        return;
                    }
                    jump_to_message(s, tx, &chat, &target);
                }
            });
    }
    card = card
        .child(el().w(3.0).fill(bar_color))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .px(9.0)
                .py(6.0)
                .gap(2.0)
                .child(
                    text(sender_label)
                        .font(SENDER)
                        .color(bar_color)
                        .truncate(),
                )
                .child(
                    text(preview_label)
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .max_lines(2),
                ),
        );
    if let Some(image) = thumbnail {
        card = card.child(el().grow(1.0)).child(
            el().key(format!("quote-thumb/{msg_id}"))
                .size(36.0, 36.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .mr(4.0)
                .center()
                .child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                ),
        );
    }
    card
}

pub(crate) fn call_card(msg: &MessageItem, t: &WhatsAppTheme, max_w: f32, footer: El) -> El {
    let MessageKind::Call {
        is_video,
        is_group,
        outcome,
        duration_secs,
        ..
    } = &msg.kind
    else {
        return el();
    };
    let (noun_cap, noun_lower) = match (*is_group, *is_video) {
        (true, true) => ("Group video call", "group video call"),
        (true, false) => ("Group voice call", "group voice call"),
        (false, true) => ("Video call", "video call"),
        (false, false) => ("Voice call", "voice call"),
    };
    let title = match (msg.outgoing, outcome) {
        (false, CallOutcome::Missed) => format!("Missed {noun_lower}"),
        (false, CallOutcome::Silenced) => format!("Silenced {noun_lower}"),
        _ => noun_cap.to_owned(),
    };
    let duration = duration_secs.filter(|&value| value > 0);
    let subtitle = match outcome {
        CallOutcome::AcceptedElsewhere => match duration {
            Some(value) => format!(
                "{} · Answered on another device",
                format_call_duration(value)
            ),
            None => "Answered on another device".to_owned(),
        },
        CallOutcome::RejectedElsewhere => "Declined on another device".to_owned(),
        CallOutcome::Connected => match duration {
            Some(value) => format_call_duration(value),
            None => "Answered".to_owned(),
        },
        CallOutcome::Missed => {
            if msg.outgoing {
                "No answer".to_owned()
            } else {
                "Click to call back".to_owned()
            }
        }
        CallOutcome::Declined => "Declined".to_owned(),
        CallOutcome::Cancelled => "Cancelled".to_owned(),
        CallOutcome::Unavailable => "Unavailable".to_owned(),
        CallOutcome::Ongoing => "Ongoing".to_owned(),
        CallOutcome::Silenced => "Silenced".to_owned(),
    };
    let negative = matches!(
        outcome,
        CallOutcome::Missed
            | CallOutcome::Declined
            | CallOutcome::RejectedElsewhere
            | CallOutcome::Cancelled
            | CallOutcome::Unavailable
            | CallOutcome::Silenced
    );
    let (icon_bg, icon_fg) = if negative {
        (
            t.danger.alpha(if t.dark { 0.18 } else { 0.14 }),
            t.danger,
        )
    } else {
        (
            t.accent.alpha(if t.dark || msg.outgoing { 0.18 } else { 0.12 }),
            t.accent,
        )
    };
    let glyph = if *is_video {
        &VIDEO_CALL_ICON
    } else {
        &VOICE_CALL_ICON
    };
    let call_video = *is_video && !*is_group;
    let chat = msg.chat_id.clone();
    row()
        .key(format!("call-card/{}", msg.id))
        .min_w(210.0)
        .max_w(max_w.min(310.0))
        .gap(10.0)
        .center_y()
        .radius(CARD_RADIUS)
        .role("button")
        .label(format!("{title} — {subtitle}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.text.alpha(0.05))
        .press(t.text.alpha(0.09))
        .help("Click to call back")
        .on_press(move |s: &mut AppUiState| {
            let chat = chat.clone();
            if call_video {
                s.dispatch(UiCommand::StartVideoCall { chat });
            } else {
                s.dispatch(UiCommand::StartVoiceCall { chat });
            }
        })
        .child(
            el().size(36.0, 36.0)
                .radius(18.0)
                .center()
                .fill(icon_bg)
                .child(icon(glyph, 17.0).color(icon_fg)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title)
                        .font(typo::UI_STRONG)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .items_end()
                        .child(
                            text(subtitle)
                                .font(typo::CAPTION)
                                .color(t.text_secondary)
                                .truncate()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0),
                        )
                        .child(footer),
                ),
        )
}
