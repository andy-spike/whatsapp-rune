use rune::{El, SurfaceFit, Tx, col, el, row, text};

use crate::domain::{ChatId, LinkPreview, MessageId, MessageItem, QuotedMessage};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{open_link, phone_display};
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::identity_color;

use super::timeline::jump_to_message;
use super::{META, SENDER};

fn link_domain(url: &str) -> String {
    let without = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest);
    let host = without
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without);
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
    width: f32,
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
        .filter(|path| path.is_file())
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
        .child(
            text(domain)
                .font(META)
                .color(t.text_secondary)
                .truncate(),
        );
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
        .w(width)
        .gap(10.0)
        .center_y()
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(t.text.alpha(if t.dark { 0.06 } else { 0.04 }))
        .border(1.0, t.bubble_border)
        .role("link")
        .label(format!("Open link {target}"))
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |_s: &mut AppUiState| open_link(&target));
    if let Some(image) = thumbnail {
        card = card.child(
            el().size(64.0, 64.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .child(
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
    let bar_color = identity_color(t, &quote.sender_name);
    let chat = chat_id.clone();
    let target = quote.message_id.clone();
    let thumbnail = quote
        .thumbnail_path
        .as_deref()
        .filter(|path| path.is_file())
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, 36.0, scale))
        .filter(|image| image.size().is_some());
    let mut card = row()
        .key(format!("quote/{msg_id}"))
        .min_w(0.0)
        .corners([6.0; 4])
        .clip_rounded(6.0)
        .fill(t.text.alpha(0.06))
        .hover(t.text.alpha(0.09))
        .press(t.text.alpha(0.12))
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| jump_to_message(s, tx, &chat, &target))
        .child(el().w(3.0).fill(bar_color))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .px(8.0)
                .py(5.0)
                .gap(1.0)
                .child(
                    text(phone_display(&quote.sender_name))
                        .font(SENDER)
                        .color(bar_color)
                        .truncate(),
                )
                .child(
                    text(quote.preview.clone())
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .max_lines(2),
                ),
        );
    if let Some(image) = thumbnail {
        card = card
            .child(el().grow(1.0))
            .child(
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
