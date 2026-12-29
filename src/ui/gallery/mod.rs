use rune::{Color, Cursor, El, Icon, ScrollSpec, SurfaceFit, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, Spinner, glyphs};

use crate::domain::{
    ChatId, MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind, UserId, message_urls,
    security_code_groups,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    DOWNLOAD_ICON, format_date_divider, format_file_size, format_time, now_ts, open_link,
    phone_display,
};
use crate::ui::media_actions::{selection_checkbox, selection_toolbar};
use crate::ui::state::{AppUiState, GalleryTab, LightboxState};
use crate::ui::typo;
use crate::ui::widgets::{open_external, path_is_file_cached};

pub const GALLERY_LIMIT: usize = 200;
const GALLERY_WIDTH: f32 = 640.0;
const GALLERY_PAD: f32 = 18.0;
const GALLERY_GAP: f32 = 6.0;
const GALLERY_BODY_HEIGHT: f32 = 480.0;
const QR_QUIET_ZONE: usize = 4;
const QR_TARGET: f32 = 188.0;

static LINK_ICON: Icon = Icon {
    name: "wa-gallery-link",
    view: 16.0,
    body: r#"<path d="M6.7 9.3L9.3 6.7M5.2 8.1L3.9 9.4A2.6 2.6 0 0 0 7.6 13.1L8.9 11.8M10.8 7.9L12.1 6.6A2.6 2.6 0 0 1 15.8 10.3L14.5 11.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static JUMP_ICON: Icon = Icon {
    name: "wa-gallery-jump",
    view: 16.0,
    body: r#"<path d="M8 2.5C11.04 2.5 13.5 4.69 13.5 7.4C13.5 10.1 11.04 12.3 8 12.3C7.3 12.3 6.64 12.19 6.03 11.98L3 13.5L3.6 10.83C2.92 9.85 2.5 8.67 2.5 7.4C2.5 4.69 4.96 2.5 8 2.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M5.5 7.4H10.25M8.5 5.65L10.25 7.4L8.5 9.15" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryLink {
    pub message_id: MessageId,
    pub url: String,
    pub title: Option<String>,
    pub domain: String,
    pub snippet: String,
    pub timestamp: i64,
    pub sender: String,
}

pub fn open_gallery(s: &mut AppUiState, chat: ChatId) {
    s.open_gallery(chat);
}

pub fn close_gallery(s: &mut AppUiState) {
    s.close_gallery();
}

pub fn open_security_code(s: &mut AppUiState, user: UserId, name: String) {
    s.open_security_code(user, name);
}

pub fn close_security_code(s: &mut AppUiState) {
    s.close_security_code();
}

fn sender_label(message: &MessageItem) -> String {
    if message.outgoing {
        "You".to_owned()
    } else {
        phone_display(&message.sender_name)
    }
}

fn ready_local_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    if media.status != MediaStatus::Ready {
        return None;
    }
    let path = media.local_path.as_ref()?;
    (s.runtime.bridge.is_none() || path_is_file_cached(path)).then(|| path.clone())
}

fn jump_to_message(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    s.close_gallery();
    crate::ui::search::open_search_hit(s, chat, message_id);
}

pub fn gallery_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(gallery) = s.media.gallery.state() else {
        return;
    };
    if s.chat_by_id(&gallery.chat).is_some_and(|c| c.locked) && !s.locked_chats_accessible() {
        return;
    }
    let k = &t.kit;
    let now = now_ts();
    let media_count = gallery
        .messages
        .iter()
        .filter(|m| {
            !m.deleted
                && matches!(
                    m.kind,
                    MessageKind::Image { .. } | MessageKind::Video { .. }
                )
        })
        .count();
    let link_count = collect_gallery_links(&gallery.messages).len();
    let doc_count = gallery
        .messages
        .iter()
        .filter(|m| !m.deleted && matches!(m.kind, MessageKind::Document { .. }))
        .count();

    let mut tabs = row()
        .key("gallery-tabs")
        .role("tablist")
        .label("Media, links and docs")
        .w_full()
        .gap(6.0);
    for (tab, label, count, key) in [
        (GalleryTab::Media, "Media", media_count, "gallery-tab-media"),
        (GalleryTab::Links, "Links", link_count, "gallery-tab-links"),
        (GalleryTab::Docs, "Docs", doc_count, "gallery-tab-docs"),
    ] {
        let selected = gallery.tab == tab;
        let fill = if selected {
            t.accent.alpha(0.14)
        } else {
            t.text.alpha(0.05)
        };
        let ink = if selected { t.accent } else { t.text_secondary };
        tabs = tabs.child(
            row()
                .key(key)
                .role("tab")
                .label(format!("{label} {count}"))
                .a11y_selected(selected)
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(Cursor::Pointer)
                .h(30.0)
                .px(12.0)
                .gap(5.0)
                .center_y()
                .radius(15.0)
                .fill(fill)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| s.select_gallery_tab(tab))
                .child(text(label).font(typo::LABEL).color(ink))
                .child(text(count.to_string()).font(typo::META).color(ink)),
        );
    }

    let body = if gallery.is_loading() && gallery.messages.is_empty() {
        col()
            .key("gallery-loading")
            .w_full()
            .py(64.0)
            .gap(12.0)
            .center()
            .child(Spinner::new().size(24.0).color(t.accent).build(k))
            .child(
                text("Loading media…")
                    .font(typo::UI)
                    .color(t.text_secondary),
            )
    } else {
        match gallery.tab {
            GalleryTab::Media => media_grid(s, t, &gallery.messages),
            GalleryTab::Links => links_list(s, t, &gallery.chat, &gallery.messages, now),
            GalleryTab::Docs => docs_list(s, t, &gallery.messages, now),
        }
    };

    let mut content = col()
        .key("gallery-content")
        .w_full()
        .child(el().w_full().px(GALLERY_PAD).py(12.0).child(tabs));
    if let Some(toolbar) = selection_toolbar(s, t) {
        content = content.child(toolbar);
    }
    let content = content
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key("gallery-scroll")
                .w_full()
                .h(if s.media
                    .gallery
                    .state()
                    .is_some_and(|gallery| !gallery.selected.is_empty())
                {
                    GALLERY_BODY_HEIGHT - 40.0
                } else {
                    GALLERY_BODY_HEIGHT
                })
                .min_h(0.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(body)
                .scroll_bar(k),
        );

    Dialog::new("gallery", "Media, links and docs")
        .open(true)
        .width(GALLERY_WIDTH)
        .fit()
        .body_padded(false)
        .child(content)
        .on_close(close_gallery)
        .build(k, layer);
}

fn empty_panel(t: &WhatsAppTheme, key: &str, title: &str, detail: &str) -> El {
    col()
        .key(key)
        .w_full()
        .py(56.0)
        .px(GALLERY_PAD)
        .gap(6.0)
        .center()
        .child(text(title).font(typo::HEADING).color(t.text))
        .child(
            text(detail)
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center),
        )
}

fn jump_button(t: &WhatsAppTheme, key: String, chat: ChatId, message_id: MessageId) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .role("button")
        .label("Jump to message")
        .help("Jump to message")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(icon(&JUMP_ICON, 14.0).color(t.text_secondary))
        .on_press(move |s: &mut AppUiState| {
            jump_to_message(s, chat.clone(), message_id.clone());
        })
}

mod docs;
mod links;
mod media;
mod security;

use docs::docs_list;
use links::links_list;
use media::media_grid;

pub use docs::file_extension_badge;
pub use links::{collect_gallery_links, link_domain};
pub(crate) use media::thumbnail_layer;
pub use security::security_code_overlay;
