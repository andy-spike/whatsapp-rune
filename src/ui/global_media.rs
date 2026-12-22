use rune::{Color, Cursor, Cx, El, Icon, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ScrollBar, Spinner, glyphs};

use crate::domain::{
    ChatId, MediaMeta, MediaStatus, MediaViewFilter, MediaViewSort, MessageId, MessageItem,
    MessageKind, message_urls,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    format_file_size, format_month, format_time, open_link, phone_display,
};
use crate::ui::gallery::{file_extension_badge, link_domain, thumbnail_layer};
use crate::ui::media_actions::{
    go_to_media_message, request_global_media_download, selection_checkbox, selection_toolbar,
};
use crate::ui::root::{NAV_RAIL_WIDTH, sidebar_width};
use crate::ui::state::{AppUiState, GlobalMediaEvent, GlobalMediaPhase, NavSection};
use crate::ui::typo;
use crate::ui::widgets::open_external;

const PAD: f32 = 16.0;
const TILE_GAP: f32 = 6.0;

static LINK_ICON: Icon = Icon {
    name: "wa-global-media-link",
    view: 16.0,
    body: r#"<path d="M6.7 9.3L9.3 6.7M5.2 8.1L3.9 9.4A2.6 2.6 0 0 0 7.6 13.1L8.9 11.8M10.8 7.9L12.1 6.6A2.6 2.6 0 0 1 15.8 10.3L14.5 11.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static JUMP_ICON: Icon = Icon {
    name: "wa-global-media-jump",
    view: 16.0,
    body: r#"<path d="M8 2.5C11.04 2.5 13.5 4.69 13.5 7.4C13.5 10.1 11.04 12.3 8 12.3C7.3 12.3 6.64 12.19 6.03 11.98L3 13.5L3.6 10.83C2.92 9.85 2.5 8.67 2.5 7.4C2.5 4.69 4.96 2.5 8 2.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M5.5 7.4H10.25M8.5 5.65L10.25 7.4L8.5 9.15" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn chat_title(s: &AppUiState, chat: &ChatId) -> String {
    s.chat_by_id(chat)
        .map(|summary| phone_display(&summary.title))
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| {
            chat.as_str()
                .split('@')
                .next()
                .unwrap_or("Chat")
                .to_owned()
        })
}

fn ready_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    if media.status != MediaStatus::Ready {
        return None;
    }
    let path = media.local_path.as_ref()?;
    (s.runtime.bridge.is_none() || crate::ui::widgets::path_is_file_cached(path))
        .then(|| path.clone())
}

fn open_item(s: &mut AppUiState, chat: ChatId, id: MessageId) {
    let Some(message) = s
        .media_view
        .messages
        .iter()
        .find(|m| m.chat_id == chat && m.id == id)
        .cloned()
    else {
        return;
    };
    if let Some(url) = message_urls(&message).into_iter().next() {
        open_link(&url);
        return;
    }
    let Some(media) = message.kind.media() else {
        return;
    };
    if let Some(path) = ready_path(s, media) {
        match &message.kind {
            MessageKind::Image { caption, .. } => {
                let mut state = crate::ui::state::LightboxState::for_message(
                    &message,
                    path.clone(),
                    caption.clone(),
                );
                if let Some(natural) = crate::ui::media::displayed_dimensions(&state.path) {
                    state.natural = Some(natural);
                }
                s.open_lightbox(state);
            }
            _ => open_external(s, &path),
        }
        return;
    }
    if media.status != MediaStatus::DeletedPermanently
        && !matches!(media.status, MediaStatus::Downloading(_))
    {
        request_global_media_download(s, &chat, &id);
    }
}

fn jump_button(t: &WhatsAppTheme, key: String, chat: ChatId, id: MessageId) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .role("button")
        .label("Go to message")
        .help("Go to message")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(icon(&JUMP_ICON, 14.0).color(t.text_secondary))
        .on_press(move |s: &mut AppUiState| {
            go_to_media_message(s, chat.clone(), id.clone());
        })
}

fn checkbox_button(
    s: &AppUiState,
    t: &WhatsAppTheme,
    message: &MessageItem,
    key_prefix: &str,
    on_dark: bool,
) -> El {
    let selected = s.media_view.is_selected(&message.chat_id, &message.id);
    let chat = message.chat_id.clone();
    let id = message.id.clone();
    selection_checkbox(
        format!("{key_prefix}/select/{}/{}", message.chat_id, message.id),
        selected,
        &format!("Select message from {}", chat_title(s, &message.chat_id)),
        t,
        on_dark,
        move |s: &mut AppUiState| {
            s.toggle_global_media_selection(&chat, &id);
        },
    )
}

fn action_button(
    t: &WhatsAppTheme,
    label: &str,
    key: String,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label.to_owned())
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
        .on_press(on_press)
        .child(text(label.to_owned()).font(typo::LABEL).color(t.accent))
}

fn visual_tile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    message: &MessageItem,
    size: f32,
    scale: f32,
) -> El {
    let video = matches!(message.kind, MessageKind::Video { .. });
    let media = message.kind.media();
    let thumbnail = media.and_then(|media| thumbnail_layer(s, media, size, scale));
    let ready = media.and_then(|media| ready_path(s, media)).is_some();
    let downloading = media.is_some_and(|media| matches!(media.status, MediaStatus::Downloading(_)));
    let chat = message.chat_id.clone();
    let id = message.id.clone();
    let mut tile = el()
        .key(format!("global-media-tile/{}/{}", message.chat_id, message.id))
        .size(size, size)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    match thumbnail {
        Some(layer) => tile = tile.child(layer),
        None => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .center()
                    .child(
                        icon(
                            if video {
                                &glyphs::TRIANGLE_RIGHT
                            } else {
                                &crate::ui::format::IMAGE_ICON
                            },
                            26.0,
                        )
                        .color(t.text_secondary.alpha(0.55)),
                    ),
            );
        }
    }
    if video {
        tile = tile.child(
            el().absolute((size - 32.0) / 2.0, (size - 32.0) / 2.0)
                .size(32.0, 32.0)
                .radius(16.0)
                .center()
                .fill(Color::BLACK.alpha(0.55))
                .child(icon(&glyphs::TRIANGLE_RIGHT, 15.0).color(Color::WHITE)),
        );
    }
    let status = media.map(|media| media.status.clone());
    if downloading {
        tile = tile.child(
            el().absolute((size - 30.0) / 2.0, (size - 30.0) / 2.0)
                .size(30.0, 30.0)
                .radius(15.0)
                .center()
                .fill(Color::BLACK.alpha(0.5))
                .child(Spinner::new().size(15.0).color(Color::WHITE).build(&t.kit)),
        );
    } else if status == Some(MediaStatus::DeletedPermanently) {
        tile = tile.child(
            el().absolute((size - 92.0) / 2.0, (size - 22.0) / 2.0)
                .h(22.0)
                .px(8.0)
                .center()
                .radius(11.0)
                .fill(Color::BLACK.alpha(0.58))
                .child(
                    text("Media deleted")
                        .font(typo::META)
                        .color(Color::WHITE),
                ),
        );
    } else if !ready {
        let (c, i) = (chat.clone(), id.clone());
        tile = tile
            .role("button")
            .label(if status == Some(MediaStatus::Deleted) {
                "Download again".to_owned()
            } else if video {
                "Download video".to_owned()
            } else {
                "Download photo".to_owned()
            })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                let _ = request_global_media_download(s, &c, &i);
            });
    } else {
        let (c, i) = (chat.clone(), id.clone());
        tile = tile
            .role("button")
            .label(if video { "Play video" } else { "View photo" })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                open_item(s, c.clone(), i.clone());
            });
    }
    let label = chat_title(s, &message.chat_id);
    let short_label = if label.chars().count() > 18 {
        let mut short: String = label.chars().take(17).collect();
        short.push('…');
        short
    } else {
        label
    };
    let meta = format_time(message.timestamp);
    tile = tile
        .child(
            el().pin(Some(6.0), None, None, Some(6.0))
                .h(22.0)
                .px(7.0)
                .center_y()
                .gap(4.0)
                .radius(11.0)
                .fill(Color::BLACK.alpha(0.55))
                .child(
                    text(short_label)
                        .font(typo::META)
                        .color(Color::WHITE)
                        .truncate(),
                )
                .child(text(meta).font(typo::META).color(Color::WHITE.alpha(0.75))),
        )
        .child(
            el().pin(None, None, Some(4.0), Some(4.0))
                .child(jump_button(
                    t,
                    format!("global-media-jump/{}/{}", message.chat_id, message.id),
                    chat,
                    id,
                )),
        );
    let checkbox = el()
        .pin(Some(6.0), Some(6.0), None, None)
        .child(checkbox_button(s, t, message, "global-media", true));
    tile.child(checkbox)
}

fn link_preview_title(message: &MessageItem, url: &str) -> (String, String) {
    let title = message
        .link_preview
        .as_ref()
        .and_then(|preview| preview.title.clone())
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| link_domain(url));
    (title, link_domain(url))
}

fn item_row(s: &AppUiState, t: &WhatsAppTheme, message: &MessageItem) -> El {
    let chat_name = chat_title(s, &message.chat_id);
    let time = format_time(message.timestamp);
    let mut meta_lines: Vec<String> = Vec::new();
    let (leading, title, action): (El, String, El) = match &message.kind {
        MessageKind::Document { media, file_name, .. } => {
            let badge = file_extension_badge(file_name);
            let leading = el()
                .size(44.0, 44.0)
                .radius(8.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(
                    text(badge)
                        .font(TextStyle::new(10.0, 700.0))
                        .color(t.accent_ink),
                );
            let mut parts = Vec::new();
            if let Some(size) = media.size_bytes {
                parts.push(format_file_size(size));
            }
            parts.push(chat_name);
            parts.push(time);
            meta_lines.push(parts.join(" · "));
            let action = if ready_path(s, media).is_some() {
                let (chat, id) = (message.chat_id.clone(), message.id.clone());
                action_button(
                    t,
                    "Open",
                    format!("global-media-open/{}/{}", message.chat_id, message.id),
                    move |s| {
                        open_item(s, chat.clone(), id.clone());
                    },
                )
            } else if media.status == MediaStatus::DeletedPermanently {
                el().h(28.0)
                    .px(10.0)
                    .center()
                    .child(text("Media deleted").font(typo::LABEL).color(t.text_secondary))
            } else if matches!(media.status, MediaStatus::Downloading(_)) {
                el().h(28.0)
                    .px(10.0)
                    .center()
                    .child(text("Downloading…").font(typo::LABEL).color(t.text_secondary))
            } else {
                let (chat, id) = (message.chat_id.clone(), message.id.clone());
                action_button(
                    t,
                    if media.status == MediaStatus::Deleted {
                        "Download again"
                    } else {
                        "Download"
                    },
                    format!("global-media-download/{}/{}", message.chat_id, message.id),
                    move |s| {
                        let _ = request_global_media_download(s, &chat, &id);
                    },
                )
            };
            (leading, file_name.clone(), action)
        }
        MessageKind::Image { .. } | MessageKind::Video { .. } | MessageKind::Audio { .. } => {
            let media = message.kind.media();
            let mut parts = Vec::new();
            if let Some(size) = media.and_then(|media| media.size_bytes) {
                parts.push(format_file_size(size));
            }
            parts.push(chat_name);
            parts.push(time);
            meta_lines.push(parts.join(" · "));
            let leading = el()
                .size(44.0, 44.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .center()
                .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
                .border(1.0, t.bubble_border)
                .child(
                    media
                        .and_then(|media| thumbnail_layer(s, media, 44.0, 2.0))
                        .unwrap_or_else(|| {
                            icon(&crate::ui::format::IMAGE_ICON, 18.0)
                                .color(t.text_secondary)
                        }),
                );
            let (ready, downloading, deleted_permanently) = match media {
                Some(media) => (
                    ready_path(s, media).is_some(),
                    matches!(media.status, MediaStatus::Downloading(_)),
                    media.status == MediaStatus::DeletedPermanently,
                ),
                None => (false, false, false),
            };
            let action = if downloading {
                el().h(28.0)
                    .px(10.0)
                    .center()
                    .child(text("Downloading…").font(typo::LABEL).color(t.text_secondary))
            } else if deleted_permanently {
                el().h(28.0)
                    .px(10.0)
                    .center()
                    .child(text("Media deleted").font(typo::LABEL).color(t.text_secondary))
            } else if ready {
                let (chat, id) = (message.chat_id.clone(), message.id.clone());
                action_button(
                    t,
                    "Open",
                    format!("global-media-open/{}/{}", message.chat_id, message.id),
                    move |s| {
                        open_item(s, chat.clone(), id.clone());
                    },
                )
            } else {
                let (chat, id) = (message.chat_id.clone(), message.id.clone());
                action_button(
                    t,
                    if media.is_some_and(|media| media.status == MediaStatus::Deleted) {
                        "Download again"
                    } else {
                        "Download"
                    },
                    format!("global-media-download/{}/{}", message.chat_id, message.id),
                    move |s| {
                        let _ = request_global_media_download(s, &chat, &id);
                    },
                )
            };
            let title = match &message.kind {
                MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
                    caption
                        .clone()
                        .filter(|caption| !caption.trim().is_empty())
                        .unwrap_or_else(|| {
                            if matches!(message.kind, MessageKind::Video { .. }) {
                                "Video".to_owned()
                            } else {
                                "Photo".to_owned()
                            }
                        })
                }
                _ => "Audio".to_owned(),
            };
            (leading, title, action)
        }
        _ => {
            let url = message_urls(message).into_iter().next().unwrap_or_default();
            let (title, domain) = link_preview_title(message, &url);
            let snippet = message
                .kind
                .searchable_text()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !snippet.is_empty() && snippet != title && snippet != url {
                meta_lines.push(snippet);
            }
            meta_lines.push(format!("{domain} · {chat_name} · {time}"));
            let leading = el()
                .size(44.0, 44.0)
                .radius(8.0)
                .center()
                .fill(t.link.alpha(0.12))
                .child(icon(&LINK_ICON, 20.0).color(t.link));
            let open_url = url.clone();
            let action = action_button(
                t,
                "Open",
                format!("global-media-open-link/{}/{}", message.chat_id, message.id),
                move |_s| open_link(&open_url),
            );
            (leading, title, action)
        }
    };
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .truncate(),
        );
    for line in meta_lines {
        copy = copy.child(
            text(line)
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    row()
        .key(format!("global-media-row/{}/{}", message.chat_id, message.id))
        .w_full()
        .py(7.0)
        .px(4.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(checkbox_button(s, t, message, "global-media-row", false))
        .child(leading)
        .child(copy)
        .child(action)
        .child(jump_button(
            t,
            format!("global-media-row-jump/{}/{}", message.chat_id, message.id),
            message.chat_id.clone(),
            message.id.clone(),
        ))
}

fn is_visual(message: &MessageItem) -> bool {
    matches!(
        message.kind,
        MessageKind::Image { .. } | MessageKind::Video { .. }
    )
}

fn group_by_month<'a>(messages: &'a [MessageItem]) -> Vec<(String, Vec<&'a MessageItem>)> {
    let mut groups: Vec<(String, Vec<&MessageItem>)> = Vec::new();
    for message in messages {
        let month = format_month(message.timestamp);
        match groups.last_mut() {
            Some((existing, list)) if existing == &month => list.push(message),
            _ => groups.push((month, vec![message])),
        }
    }
    groups
}

fn month_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    label: &str,
    messages: &[&MessageItem],
    tile: f32,
) -> El {
    let mut section = col()
        .key(format!("global-media-month/{label}"))
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(label.to_owned())
                        .font(typo::SECTION)
                        .color(t.text_secondary)
                        .grow(1.0),
                )
                .child(
                    text(messages.len().to_string())
                        .font(typo::META)
                        .color(t.text_secondary),
                ),
        );
    let visuals: Vec<&MessageItem> = messages
        .iter()
        .copied()
        .filter(|message| is_visual(message))
        .collect();
    if !visuals.is_empty() {
        let mut grid = col().w_full().gap(TILE_GAP);
        for chunk in visuals.chunks(3) {
            let mut line = row().gap(TILE_GAP);
            for message in chunk {
                line = line.child(visual_tile(s, t, message, tile, 2.0));
            }
            grid = grid.child(line);
        }
        section = section.child(grid);
    }
    for message in messages.iter().copied().filter(|m| !is_visual(m)) {
        section = section.child(item_row(s, t, message));
    }
    section
}

fn media_content(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let (win_w, _) = cx.window_size();
    let side_w = sidebar_width(s.settings.sidebar_width, win_w);
    let center_w = (win_w - NAV_RAIL_WIDTH - side_w - 3.0).max(280.0);
    let tile = ((center_w - 2.0 * PAD - 2.0 * TILE_GAP) / 3.0)
        .clamp(84.0, 190.0)
        .floor();
    let view = &s.media_view;
    if view.phase == GlobalMediaPhase::Loading && view.messages.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(12.0)
            .child(Spinner::new().size(24.0).color(t.accent).build(&t.kit))
            .child(text("Loading media…").font(typo::UI).color(t.text_secondary));
    }
    if view.messages.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(6.0)
            .padding(32.0)
            .child(
                text("No media yet")
                    .font(typo::HEADING)
                    .color(t.text),
            )
            .child(
                text("Photos, videos, documents and links from your chats will appear here.")
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .align(rune::Align::Center)
                    .max_w(340.0),
            );
    }
    let mut body = col()
        .key("global-media-body")
        .w_full()
        .px(PAD)
        .py(12.0)
        .gap(14.0);
    if view.sort == MediaViewSort::Largest {
        body = body.child(
            text("Largest first".to_owned())
                .font(typo::SECTION)
                .color(t.text_secondary),
        );
        for message in &view.messages {
            body = body.child(item_row(s, t, message));
        }
    } else {
        for (month, messages) in group_by_month(&view.messages) {
            body = body.child(month_section(s, t, &month, &messages, tile));
        }
    }
    if view.has_more {
        let more = if view.loading_more {
            el().w_full().py(12.0).center().child(
                Spinner::new().size(20.0).color(t.accent).build(&t.kit),
            )
        } else {
            el().w_full().py(8.0).center().child(
                Button::new("Load more")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.media_view_step(GlobalMediaEvent::LoadMore);
                    })
                    .build(&t.kit),
            )
        };
        body = body.child(more);
    }
    body
}

pub fn global_media_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let filter = s.media_view.filter;
    let sort = s.media_view.sort;
    let mut pane = col()
        .key("global-media")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
        .child(
            row()
                .key("global-media-header")
                .w_full()
                .min_h(60.0)
                .px(PAD)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .fill(t.header)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text("Media".to_owned())
                                .font(typo::TITLE)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} · {} · All chats",
                                filter.label(),
                                sort.label()
                            ))
                            .font(typo::CAPTION)
                            .color(t.text_secondary)
                            .truncate(),
                        ),
                )
                .child(
                    el().key("global-media-refresh").child(
                        Button::new("Refresh")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppUiState| {
                                s.open_global_media();
                            })
                            .build(&t.kit),
                    ),
                ),
        );
    if let Some(toolbar) = selection_toolbar(s, t) {
        pane = pane.child(toolbar);
    }
    pane.child(
        el().key("global-media-scroll-host")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                el().key("global-media-scroll")
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .on_at_bottom(|s: &mut AppUiState, at: bool| {
                        if at {
                            s.media_view_step(GlobalMediaEvent::LoadMore);
                        }
                    })
                    .child(media_content(s, t, cx))
                    .scroll_bar(&t.kit),
            ),
    )
}

fn sidebar_choice(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    selected: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .h(32.0)
        .px(10.0)
        .center_y()
        .gap(8.0)
        .radius(8.0)
        .role("button")
        .label(label.to_owned())
        .a11y_selected(selected)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(typo::UI)
                .color(if selected { t.accent } else { t.text })
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .child(
            icon(&glyphs::CHECK_SMALL, 14.0)
                .color(if selected { t.accent } else { Color::default() }),
        )
}

pub fn media_sidebar_view(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let filter = s.media_view.filter;
    let sort = s.media_view.sort;
    let mut list = col().w_full().gap(2.0).child(
        el().px(8.0)
            .pt(4.0)
            .pb(4.0)
            .child(text("Type").font(typo::SECTION).color(t.text_secondary)),
    );
    for option in MediaViewFilter::ALL {
        list = list.child(sidebar_choice(
            t,
            &format!("media-filter-{}", option.label().to_lowercase()),
            option.label(),
            filter == option,
            move |s: &mut AppUiState| {
                s.media_view_step(GlobalMediaEvent::SetFilter(option));
            },
        ));
    }
    list = list.child(
        el().px(8.0)
            .pt(12.0)
            .pb(4.0)
            .child(text("Sort").font(typo::SECTION).color(t.text_secondary)),
    );
    for option in MediaViewSort::ALL {
        list = list.child(sidebar_choice(
            t,
            &format!("media-sort-{}", option.label().to_lowercase()),
            option.label(),
            sort == option,
            move |s: &mut AppUiState| {
                s.media_view_step(GlobalMediaEvent::SetSort(option));
            },
        ));
    }
    list = list.child(
        el().px(12.0)
            .pt(14.0)
            .child(
                text("Media from locked chats stays hidden here.")
                    .font(typo::META)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
            ),
    );
    col()
        .key("media-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(
            row()
                .key("media-sidebar-header")
                .w_full()
                .h(56.0)
                .px(18.0)
                .center_y()
                .child(
                    text("Media")
                        .font(typo::TITLE)
                        .color(t.text),
                ),
        )
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            el().w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(el().w_full().px(8.0).py(10.0).child(list))
                .scroll_bar(&t.kit),
        )
}

pub fn ensure_global_media_open(s: &mut AppUiState) {
    if s.chat_list.nav_section == NavSection::Media && !s.media_view.is_open() {
        s.open_global_media();
    }
}
