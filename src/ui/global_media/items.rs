use super::*;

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
    if let Some(media) = message.kind.media() {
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
                MessageKind::Video { .. } => {
                    let state = crate::ui::state::VideoLightboxState::for_message(&message, path);
                    s.open_video_lightbox(state);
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
        return;
    }
    if let Some(url) = message_urls(&message).into_iter().next() {
        open_link(&url);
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

pub(super) fn visual_tile(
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

pub(super) fn item_row(s: &AppUiState, t: &WhatsAppTheme, message: &MessageItem) -> El {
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

