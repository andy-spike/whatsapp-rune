use rune::{
    Color, Cursor, El, Icon, ScrollSpec, SurfaceFit, TextStyle, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, Spinner, glyphs};

use crate::domain::{
    ChatId, MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind, UserId, message_urls,
    security_code_groups,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    DOWNLOAD_ICON, format_date_divider, format_file_size, format_time, now_ts, open_link,
};
use crate::ui::state::{AppUiState, GalleryTab, LightboxState};
use crate::ui::typo;
use crate::ui::widgets::open_external;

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

fn truncate_chars(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        return input.to_owned();
    }
    let mut out: String = input.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn link_domain(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .rsplit('@')
        .next()
        .unwrap_or(rest);
    let host = host.split(':').next().unwrap_or(host);
    let host = host.trim_start_matches("www.");
    if host.is_empty() {
        url.to_owned()
    } else {
        host.to_owned()
    }
}

pub fn file_extension_badge(file_name: &str) -> String {
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or("");
    let badge: String = ext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(5)
        .collect::<String>()
        .to_uppercase();
    if badge.is_empty() { "FILE".to_owned() } else { badge }
}

fn urls_match(a: &str, b: &str) -> bool {
    let clean = |value: &str| {
        value
            .trim()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}'])
            .to_ascii_lowercase()
    };
    clean(a) == clean(b)
}

fn link_snippet(message: &MessageItem) -> String {
    let raw = message
        .kind
        .searchable_text()
        .unwrap_or_else(|| message.kind.preview());
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, 220)
}

fn sender_label(message: &MessageItem) -> String {
    if message.outgoing {
        "You".to_owned()
    } else {
        message.sender_name.trim().to_owned()
    }
}

pub fn collect_gallery_links(messages: &[MessageItem]) -> Vec<GalleryLink> {
    let mut out = Vec::new();
    for message in messages {
        if message.deleted {
            continue;
        }
        let urls = message_urls(message);
        for url in urls {
            let preview = message
                .link_preview
                .as_ref()
                .filter(|preview| {
                    urls_match(&preview.url, &url)
                        || preview
                            .canonical_url
                            .as_deref()
                            .is_some_and(|canonical| urls_match(canonical, &url))
                });
            let title = preview
                .and_then(|preview| preview.title.clone())
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty());
            let domain = link_domain(&url);
            out.push(GalleryLink {
                message_id: message.id.clone(),
                snippet: link_snippet(message),
                timestamp: message.timestamp,
                sender: sender_label(message),
                domain,
                title,
                url,
            });
        }
    }
    out
}

pub(crate) fn thumbnail_layer(
    s: &AppUiState,
    media: &MediaMeta,
    size: f32,
    scale: f32,
) -> Option<El> {
    for path in [
        media.thumbnail_path.as_ref(),
        media.local_path.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(image) = crate::ui::media::load_image_scaled(s, path, size, scale)
            && image.error().is_none()
        {
            return Some(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            );
        }
    }
    None
}

fn ready_local_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    if media.status != MediaStatus::Ready {
        return None;
    }
    let path = media.local_path.as_ref()?;
    (s.bridge.is_none() || path.is_file()).then(|| path.clone())
}

fn jump_to_message(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    s.close_gallery();
    crate::ui::search::open_search_hit(s, chat, message_id);
}

fn gallery_tile_size() -> f32 {
    ((GALLERY_WIDTH - 2.0 * GALLERY_PAD - 2.0 * GALLERY_GAP) / 3.0).floor()
}

pub fn gallery_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(gallery) = s.gallery.as_ref() else {
        return;
    };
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

    let body = if gallery.loading && gallery.messages.is_empty() {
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

    let content = col()
        .key("gallery-content")
        .w_full()
        .child(el().w_full().px(GALLERY_PAD).py(12.0).child(tabs))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key("gallery-scroll")
                .w_full()
                .h(GALLERY_BODY_HEIGHT)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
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

fn media_grid(s: &AppUiState, t: &WhatsAppTheme, messages: &[MessageItem]) -> El {
    let visual: Vec<&MessageItem> = messages
        .iter()
        .filter(|message| {
            !message.deleted
                && matches!(
                    message.kind,
                    MessageKind::Image { .. } | MessageKind::Video { .. }
                )
        })
        .collect();
    if visual.is_empty() {
        return empty_panel(
            t,
            "gallery-media-empty",
            "No media yet",
            "Photos and videos shared in this chat will appear here.",
        );
    }
    let size = gallery_tile_size();
    let mut grid = col()
        .key("gallery-media-grid")
        .w_full()
        .px(GALLERY_PAD)
        .py(12.0)
        .gap(GALLERY_GAP)
        .items_start();
    for chunk in visual.chunks(3) {
        let mut line = row().gap(GALLERY_GAP).items_start();
        for message in chunk {
            line = line.child(media_tile(s, t, message, size, 2.0));
        }
        grid = grid.child(line);
    }
    grid
}

fn media_tile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    message: &MessageItem,
    size: f32,
    scale: f32,
) -> El {
    let video = matches!(message.kind, MessageKind::Video { .. });
    let media = message.kind.media();
    let ready = media.and_then(|media| ready_local_path(s, media));
    let thumbnail = media.and_then(|media| thumbnail_layer(s, media, size, scale));
    let has_thumbnail = thumbnail.is_some();
    let mut tile = el()
        .key(format!("gallery-media-{}", message.id))
        .size(size, size)
        .radius(10.0)
        .clip_rounded(10.0)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    match thumbnail {
        Some(layer) => tile = tile.child(layer),
        None if media.is_some() => {
            tile = tile.child(
                icon(
                    if video {
                        &glyphs::TRIANGLE_RIGHT
                    } else {
                        &crate::ui::format::IMAGE_ICON
                    },
                    28.0,
                )
                .color(t.text_secondary.alpha(0.55)),
            );
        }
        None => {}
    }
    if video && has_thumbnail {
        tile = tile.child(
            el().absolute((size - 34.0) / 2.0, (size - 34.0) / 2.0)
                .size(34.0, 34.0)
                .radius(17.0)
                .center()
                .fill(Color::BLACK.alpha(0.55))
                .child(icon(&glyphs::TRIANGLE_RIGHT, 16.0).color(Color::WHITE)),
        );
    }
    if let (Some(_), Some(path)) = (media, ready) {
        let caption = match &message.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        if video {
            tile = tile
                .role("button")
                .label("Play video")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| open_external(s, &path));
        } else {
            let base = LightboxState::for_message(message, path.clone(), caption);
            tile = tile
                .role("button")
                .label("View photo")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    let mut state = base.clone();
                    if let Some(natural) =
                        crate::ui::media::displayed_dimensions(&state.path)
                    {
                        state.natural = Some(natural);
                    }
                    s.open_lightbox(state);
                });
        }
    } else if let Some(media) = media {
        let downloading = matches!(media.status, MediaStatus::Downloading(_));
        if !downloading {
            let chat = message.chat_id.clone();
            let id = message.id.clone();
            tile = tile
                .role("button")
                .label(if video {
                    "Download video"
                } else {
                    "Download photo"
                })
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    let _ = s.request_gallery_download(&chat, &id);
                })
                .child(
                    el().absolute((size - 30.0) / 2.0, (size - 30.0) / 2.0)
                        .size(30.0, 30.0)
                        .radius(15.0)
                        .center()
                        .fill(Color::BLACK.alpha(0.5))
                        .child(icon(&DOWNLOAD_ICON, 15.0).color(Color::WHITE)),
                );
        } else {
            tile = tile.child(
                el().absolute((size - 30.0) / 2.0, (size - 30.0) / 2.0)
                    .size(30.0, 30.0)
                    .radius(15.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .child(Spinner::new().size(15.0).color(Color::WHITE).build(&t.kit)),
            );
        }
    }
    let chat = message.chat_id.clone();
    let id = message.id.clone();
    let jump = el()
        .key(format!("gallery-media-jump-{}", message.id))
        .pin(None, Some(6.0), Some(6.0), None)
        .size(26.0, 26.0)
        .radius(13.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .role("button")
        .label("Jump to message")
        .help("Jump to message")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::BLACK.alpha(0.72))
        .child(icon(&JUMP_ICON, 14.0).color(Color::WHITE))
        .on_press(move |s: &mut AppUiState| {
            jump_to_message(s, chat.clone(), id.clone());
        });
    el()
        .key(format!("gallery-media-cell-{}", message.id))
        .size(size, size)
        .child(tile)
        .child(jump)
}

fn jump_button(
    t: &WhatsAppTheme,
    key: String,
    chat: ChatId,
    message_id: MessageId,
) -> El {
    el()
        .key(key)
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

fn timestamp_meta(message: &MessageItem, now: i64) -> String {
    let date = format_date_divider(message.timestamp, now);
    let time = format_time(message.timestamp);
    let sender = sender_label(message);
    if sender.is_empty() {
        format!("{date} · {time}")
    } else {
        format!("{sender} · {date} · {time}")
    }
}

fn links_list(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    messages: &[MessageItem],
    now: i64,
) -> El {
    let links = collect_gallery_links(messages);
    if links.is_empty() {
        return empty_panel(
            t,
            "gallery-links-empty",
            "No links yet",
            "Links shared in this chat will appear here.",
        );
    }
    let mut list = col()
        .key("gallery-links")
        .w_full()
        .px(GALLERY_PAD)
        .py(8.0)
        .gap(2.0);
    for (index, link) in links.iter().enumerate() {
        list = list.child(link_row(s, t, chat, link, index, now));
    }
    list
}

fn link_row(
    _s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    link: &GalleryLink,
    index: usize,
    now: i64,
) -> El {
    let url = link.url.clone();
    let title = link
        .title
        .clone()
        .unwrap_or_else(|| link.domain.clone());
    let mut top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icon(&LINK_ICON, 14.0).color(t.link))
        .child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if link.title.is_some() {
        top = top.child(
            text(link.domain.clone())
                .font(typo::META)
                .color(t.link)
                .shrink(),
        );
    }
    let main = col()
        .key(format!("gallery-link-{}-{index}", link.message_id))
        .role("link")
        .label(link.url.clone())
        .help(link.url.clone())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .on_press(move |_s: &mut AppUiState| open_link(&url))
        .child(top);
    let mut body = main.child(
        text(link.url.clone())
            .font(typo::META)
            .color(t.link)
            .truncate(),
    );
    if !link.snippet.is_empty() {
        body = body.child(
            text(link.snippet.clone())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap_anywhere()
                .max_lines(2)
                .w_full(),
        );
    }
    body = body.child(
        text(format!(
            "{} · {}",
            link.sender,
            {
                let date = format_date_divider(link.timestamp, now);
                let time = format_time(link.timestamp);
                format!("{date} · {time}")
            }
        ))
        .font(typo::META)
        .color(t.text_secondary)
        .truncate(),
    );
    row()
        .key(format!("gallery-link-row-{index}"))
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(body)
        .child(jump_button(
            t,
            format!("gallery-link-jump-{}-{index}", link.message_id),
            chat.clone(),
            link.message_id.clone(),
        ))
}

fn docs_list(
    s: &AppUiState,
    t: &WhatsAppTheme,
    messages: &[MessageItem],
    now: i64,
) -> El {
    let docs: Vec<&MessageItem> = messages
        .iter()
        .filter(|message| !message.deleted && matches!(message.kind, MessageKind::Document { .. }))
        .collect();
    if docs.is_empty() {
        return empty_panel(
            t,
            "gallery-docs-empty",
            "No documents yet",
            "Documents shared in this chat will appear here.",
        );
    }
    let mut list = col()
        .key("gallery-docs")
        .w_full()
        .px(GALLERY_PAD)
        .py(8.0)
        .gap(2.0);
    for message in docs {
        list = list.child(doc_row(s, t, message, now));
    }
    list
}

fn doc_row(s: &AppUiState, t: &WhatsAppTheme, message: &MessageItem, now: i64) -> El {
    let MessageKind::Document {
        media,
        file_name,
        caption: _,
    } = &message.kind
    else {
        return el();
    };
    let badge = file_extension_badge(file_name);
    let ready = ready_local_path(s, media);
    let mut meta_parts = Vec::new();
    if let Some(size) = media.size_bytes {
        meta_parts.push(format_file_size(size));
    }
    meta_parts.push(timestamp_meta(message, now));
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(file_name.clone())
                .font(typo::UI_STRONG)
                .color(t.text)
                .wrap_anywhere()
                .max_lines(2)
                .w_full(),
        )
        .child(
            text(meta_parts.join(" · "))
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    let action = if let Some(path) = ready {
        el()
            .key(format!("gallery-doc-action-{}", message.id))
            .role("button")
            .label(format!("Open {file_name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(
                text("Open")
                    .font(typo::LABEL)
                    .color(t.accent),
            )
            .on_press(move |s: &mut AppUiState| open_external(s, &path))
    } else if matches!(media.status, MediaStatus::Downloading(_)) {
        el()
            .key(format!("gallery-doc-action-{}", message.id))
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .child(text("Downloading…").font(typo::LABEL).color(t.text_secondary))
    } else {
        let chat = message.chat_id.clone();
        let id = message.id.clone();
        el()
            .key(format!("gallery-doc-action-{}", message.id))
            .role("button")
            .label(format!("Download {file_name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(
                text("Download")
                    .font(typo::LABEL)
                    .color(t.accent),
            )
            .on_press(move |s: &mut AppUiState| {
                    let _ = s.request_gallery_download(&chat, &id);
                })
    };
    row()
        .key(format!("gallery-doc-{}", message.id))
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(
            el().size(40.0, 40.0)
                .radius(8.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(
                    text(badge)
                        .font(TextStyle::new(10.0, 700.0))
                        .color(t.accent),
                ),
        )
        .child(info)
        .child(action)
        .child(jump_button(
            t,
            format!("gallery-doc-jump-{}", message.id),
            message.chat_id.clone(),
            message.id.clone(),
        ))
}

fn qr_card(width: usize, runs: &[(usize, usize, usize)]) -> El {
    let modules = width + QR_QUIET_ZONE * 2;
    let module = (QR_TARGET / modules as f32).floor().max(2.0);
    let side = module * modules as f32;
    let mut canvas = el().size(side, side);
    for &(y, x, len) in runs {
        canvas = canvas.child(
            el().pin(
                Some((x + QR_QUIET_ZONE) as f32 * module),
                Some((y + QR_QUIET_ZONE) as f32 * module),
                None,
                None,
            )
            .size(len as f32 * module, module)
            .fill(Color::BLACK),
        );
    }
    el().key("security-qr")
        .role("image")
        .label("Security code QR")
        .size(QR_TARGET, QR_TARGET)
        .radius(12.0)
        .center()
        .fill(Color::WHITE)
        .child(canvas)
}

pub fn security_code_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(state) = s.security_code.as_ref() else {
        return;
    };
    let k = &t.kit;
    let target = if state.name.trim().is_empty() {
        state.user.to_string()
    } else {
        state.name.clone()
    };
    let mut body = col()
        .key("security-code-body")
        .w_full()
        .gap(14.0)
        .items_center()
        .child(
            text(format!(
                "Compare this 60-digit code with {target}. It should match on both devices.",
            ))
            .font(typo::UI)
            .color(t.text_secondary)
            .wrap()
            .w_full()
            .align(rune::Align::Center),
        );
    let groups = security_code_groups(&state.digits);
    if state.loading {
        body = body.child(
            col()
                .key("security-code-loading")
                .py(32.0)
                .gap(12.0)
                .center()
                .child(Spinner::new().size(24.0).color(t.accent).build(k))
                .child(
                    text("Loading security code…")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else if groups.len() == 12 {
        let mut grid = col()
            .key("security-code-grid")
            .w_full()
            .gap(10.0)
            .py(4.0);
        let code_font = TextStyle::new(18.0, 500.0).mono().tracking(0.6);
        for (row_index, chunk) in groups.chunks(3).enumerate() {
            let mut line = row().w_full().gap(8.0);
            for (column, group) in chunk.iter().enumerate() {
                let index = row_index * 3 + column;
                line = line.child(
                    el().key(format!("security-group-{index}"))
                        .grow(1.0)
                        .center()
                        .child(text(group.clone()).font(code_font).color(t.text)),
                );
            }
            grid = grid.child(line);
        }
        body = body.child(grid);
        if let Some(data) = state.qr_data.as_deref().filter(|data| !data.is_empty())
            && let Some((width, runs)) = crate::ui::linking::qr_runs(data)
        {
            body = body.child(qr_card(width, &runs));
        }
    } else {
        body = body.child(
            text("Couldn't load the security code.")
                .font(typo::UI)
                .color(t.danger),
        );
        let user = state.user.clone();
        let name = state.name.clone();
        body = body.child(
            el().key("security-retry").child(
                Button::new("Try again")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.open_security_code(user.clone(), name.clone());
                    })
                    .build(k),
            ),
        );
    }
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("security-close").child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_security_code)
                    .build(k),
            ),
        );
    Dialog::new("verify-security-code", "Verify security code")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_security_code)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::LinkPreview;

    #[test]
    fn link_domains_and_document_badges_are_clean() {
        assert_eq!(
            link_domain("https://www.example.com:443/path?q=1#top"),
            "example.com"
        );
        assert_eq!(link_domain("http://sub.example.org/a"), "sub.example.org");
        assert_eq!(link_domain("example.com/x"), "example.com");
        assert_eq!(file_extension_badge("report.final.pdf"), "PDF");
        assert_eq!(file_extension_badge("archive.tar.gz"), "GZ");
        assert_eq!(file_extension_badge("README"), "FILE");
        assert_eq!(file_extension_badge("weird.mp4?"), "MP4");
    }

    #[test]
    fn links_extract_preview_titles_and_skip_deleted_messages() {
        let mut with_preview = MessageItem {
            id: MessageId::new("m1"),
            chat_id: ChatId::new("c"),
            sender_id: UserId::new("u"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 100,
            kind: MessageKind::Text("Read https://example.com/post today".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: crate::domain::ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: Some(LinkPreview {
                url: "https://example.com/post".into(),
                title: Some("Great post".into()),
                description: None,
                canonical_url: None,
                thumbnail_path: None,
            }),
        };
        let mut deleted = with_preview.clone();
        deleted.id = MessageId::new("m2");
        deleted.deleted = true;
        with_preview.timestamp = 200;
        let links = collect_gallery_links(&[with_preview, deleted]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "https://example.com/post");
        assert_eq!(links[0].title.as_deref(), Some("Great post"));
        assert_eq!(links[0].domain, "example.com");
        assert_eq!(links[0].sender, "Ana");
        assert!(links[0].snippet.contains("Read https://example.com/post"));
    }
}
