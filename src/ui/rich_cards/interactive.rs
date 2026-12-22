use super::*;
use crate::domain::{
    InteractiveAction, InteractiveCard, InteractiveHeader, MediaMeta, MediaStatus, MessageKind,
    safe_http_url, url_host,
};
use crate::ui::state::{CardAnswerPhase, InteractiveEvent};
use rune::SurfaceFit;
use rune_kit::Spinner;

pub(super) fn media_ready_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    match media.status {
        MediaStatus::Ready => media.local_path.clone().filter(|path| {
            s.runtime.bridge.is_none() || crate::ui::widgets::path_is_file_cached(path)
        }),
        _ => None,
    }
}

pub(super) fn open_header_image(
    msg: &MessageItem,
    path: std::path::PathBuf,
    media: &MediaMeta,
    scale: f32,
    size: f32,
) -> impl Fn(&mut AppUiState) + 'static {
    let mut state = LightboxState::for_message(msg, path.clone(), None);
    state.title = Some("Photo".to_owned());
    if let (Some(width), Some(height)) = (media.width, media.height) {
        state.natural = Some([width, height]);
    }
    state.preview = Some(LightboxPreview {
        path,
        size_pt: size,
        scale,
    });
    move |s: &mut AppUiState| {
        s.open_lightbox(state.clone());
    }
}

pub(super) fn media_download_button(msg: &MessageItem, t: &WhatsAppTheme, media: &MediaMeta) -> El {
    if matches!(media.status, MediaStatus::Downloading(_)) {
        return row()
            .gap(6.0)
            .center_y()
            .child(
                Spinner::new()
                    .size(16.0)
                    .color(t.text_secondary)
                    .build(&t.kit),
            )
            .child(
                text("Downloading…")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
    }
    if media.status == MediaStatus::DeletedPermanently {
        return row()
            .gap(6.0)
            .center_y()
            .child(
                text("Media deleted")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
    }
    let (label, glyph) = match media.status {
        MediaStatus::Failed(_) => ("Tap to retry", &crate::ui::format::RETRY_ICON),
        MediaStatus::Unavailable => (
            "Unavailable · View on phone",
            &crate::ui::format::RETRY_ICON,
        ),
        MediaStatus::Deleted => ("Download again", &crate::ui::format::DOWNLOAD_ICON),
        _ => ("Download", &crate::ui::format::DOWNLOAD_ICON),
    };
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    el().role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| {
            s.request_media_download(chat.clone(), message_id.clone());
        })
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(glyph, 16.0).color(t.accent))
                .child(text(label).font(typo::CAPTION_STRONG).color(t.accent)),
        )
}

#[allow(clippy::too_many_arguments)]
fn header_media(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    card_index: usize,
    media_card_index: Option<usize>,
    header: &InteractiveHeader,
    scale: f32,
    width: f32,
) -> El {
    let Some(media) = header.media() else {
        return el();
    };
    let active = media_card_index == Some(card_index);
    let ready = media_ready_path(s, media);
    let preview_source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let frame_w = width.clamp(180.0, 300.0);
    let frame_h = 150.0;
    let image = preview_source
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, frame_w, scale));
    let mut tile = el()
        .key(format!("interactive-media/{}/{}", msg.id, card_index))
        .w(frame_w)
        .h(frame_h)
        .radius(8.0)
        .clip_rounded(8.0)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    let mut overlay: Option<El> = None;
    match &image {
        Some(img) if ready.is_none() => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fill)
                    .blur(14.0)
                    .scale(1.1),
            );
        }
        Some(img) => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fill),
            );
        }
        None => {
            let glyph = match header {
                InteractiveHeader::Video { .. } => &crate::ui::format::VIDEO_ICON,
                _ => &crate::ui::format::IMAGE_ICON,
            };
            tile = tile.child(icon(glyph, 34.0).color(t.text_secondary.alpha(0.55)));
        }
    }
    if matches!(header, InteractiveHeader::Video { .. }) {
        tile = tile.child(
            el().absolute(0.0, 0.0).w_full().h_full().center().child(
                el().size(40.0, 40.0)
                    .radius(20.0)
                    .center()
                    .fill(rune::Color::BLACK.alpha(0.5))
                    .child(icon(&glyphs::TRIANGLE_RIGHT, 18.0).color(rune::Color::WHITE)),
            ),
        );
    }
    if image.is_some() && ready.is_none() {
        tile = tile.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(8.0)
                .fill(rune::Color::BLACK.alpha(0.25)),
        );
    }
    if active && ready.is_none() {
        overlay = Some(
            el().absolute(0.0, 0.0).w_full().h_full().center().child(
                el().px(10.0)
                    .py(6.0)
                    .radius(8.0)
                    .fill(rune::Color::BLACK.alpha(0.55))
                    .child(media_download_button(msg, t, media)),
            ),
        );
    }
    if let Some(overlay) = overlay {
        tile = tile.child(overlay);
    } else if active && let Some(path) = ready {
        if matches!(header, InteractiveHeader::Video { .. }) {
            let state = VideoLightboxState::for_message(msg, path);
            tile = tile
                .role("button")
                .label("Play video")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.open_video_lightbox(state.clone());
                });
        } else {
            tile = tile
                .role("button")
                .label("View photo")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(open_header_image(msg, path, media, scale, frame_w));
        }
    }
    tile
}

fn document_header(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    card_index: usize,
    media_card_index: Option<usize>,
    header: &InteractiveHeader,
) -> Option<El> {
    let InteractiveHeader::Document { media, file_name } = header else {
        return None;
    };
    let active = media_card_index == Some(card_index);
    let ready = media_ready_path(s, media);
    let mut chip = row()
        .key(format!("interactive-doc/{}/{}", msg.id, card_index))
        .w_full()
        .gap(8.0)
        .center_y()
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.05 }))
        .border(1.0, t.bubble_border)
        .child(icon(&crate::ui::format::DOCUMENT_ICON, 20.0).color(t.text_secondary))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(file_name.clone())
                        .font(typo::UI_STRONG)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(match &media.status {
                        MediaStatus::Ready => "Tap to open".to_owned(),
                        MediaStatus::Downloading(_) => "Downloading…".to_owned(),
                        MediaStatus::Failed(_) => "Tap to retry".to_owned(),
                        MediaStatus::Unavailable => "Unavailable".to_owned(),
                        MediaStatus::Deleted => "Download again".to_owned(),
                        MediaStatus::DeletedPermanently => "Media deleted".to_owned(),
                        MediaStatus::NotDownloaded => "Document".to_owned(),
                    })
                    .font(typo::META)
                    .color(t.text_secondary),
                ),
        );
    if active {
        if let Some(path) = ready {
            let path = path.clone();
            chip = chip
                .role("button")
                .label(format!("Open {file_name}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    crate::ui::widgets::open_external(s, &path);
                });
        } else {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            if media.status != MediaStatus::DeletedPermanently {
                chip = chip
                    .role("button")
                    .focusable(true)
                    .press_on_return()
                    .label(if media.status == MediaStatus::Deleted {
                        format!("Download again {file_name}")
                    } else {
                        format!("Download {file_name}")
                    })
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut AppUiState| {
                        s.request_media_download(chat.clone(), message_id.clone());
                    });
            }
        }
    }
    Some(chip)
}

fn action_icon(action: &InteractiveAction) -> Option<&'static Icon> {
    match action {
        InteractiveAction::OpenUrl { .. } => Some(&crate::ui::media::OPEN_EXTERNAL_ICON),
        InteractiveAction::CopyCode { .. } => Some(&glyphs::COPY),
        InteractiveAction::CallPhone { .. } => Some(&crate::ui::active_call::VOICE_CALL_ICON),
        InteractiveAction::SelectFromList { .. } => Some(&glyphs::CHEVRON_RIGHT),
        InteractiveAction::QuickReply { .. } => Some(&glyphs::ARROW_RIGHT),
        InteractiveAction::Unsupported { .. } => None,
    }
}

fn action_detail(action: &InteractiveAction) -> Option<String> {
    match action {
        InteractiveAction::OpenUrl { url, .. } => Some(url_host(url)),
        InteractiveAction::CopyCode { code, .. } => Some(code.clone()),
        InteractiveAction::CallPhone { phone, .. } => Some(phone_display(phone)),
        InteractiveAction::SelectFromList { sections, .. } => {
            let rows: usize = sections.iter().map(|section| section.rows.len()).sum();
            Some(if rows == 1 {
                "1 option".to_owned()
            } else {
                format!("{rows} options")
            })
        }
        InteractiveAction::QuickReply { .. } | InteractiveAction::Unsupported { .. } => None,
    }
}

fn action_label(action: &InteractiveAction) -> String {
    match action {
        InteractiveAction::CallPhone { .. } => "Copy number".to_owned(),
        _ => action.label().to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn action_row(
    msg: &MessageItem,
    card_index: usize,
    action_index: usize,
    action: &InteractiveAction,
    answer: &CardAnswerPhase,
    t: &WhatsAppTheme,
) -> El {
    let key = format!("iaction/{}/{}/{}", msg.id, card_index, action_index);
    let is_reply = matches!(
        action,
        InteractiveAction::QuickReply { .. } | InteractiveAction::SelectFromList { .. }
    );
    let locked = is_reply && answer.is_locked();
    let chosen = is_reply && answer.action_index() == Some(action_index);
    let sending = chosen && answer.is_sending();
    let callable = match action {
        InteractiveAction::CallPhone { phone, .. } => !phone.trim().is_empty(),
        _ => true,
    };
    let clickable = action.is_clickable() && !locked && callable;
    let accent = clickable || chosen;
    let label = action_label(action);
    let mut detail = action_detail(action);
    if matches!(action, InteractiveAction::OpenUrl { .. }) && detail.as_deref() == Some("") {
        detail = None;
    }
    if chosen && sending {
        detail = Some(match detail.filter(|text| !text.trim().is_empty()) {
            Some(detail) => format!("{detail} · Sending…"),
            None => "Sending…".to_owned(),
        });
    } else if chosen && matches!(answer, CardAnswerPhase::Answered { .. }) {
        detail = Some(match detail.filter(|text| !text.trim().is_empty()) {
            Some(detail) => format!("{detail} · Answered"),
            None => "Answered".to_owned(),
        });
    }
    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(
        text(label.clone())
            .font(typo::UI_STRONG)
            .color(if accent { t.accent_ink } else { t.text_secondary })
            .wrap(),
    );
    if let Some(detail) = detail.filter(|detail| !detail.trim().is_empty()) {
        body = body.child(
            text(detail)
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    let mut row_el = row()
        .key(key)
        .w_full()
        .gap(8.0)
        .center_y()
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(if accent {
            t.accent.alpha(if t.dark { 0.10 } else { 0.06 })
        } else {
            t.text.alpha(if t.dark { 0.05 } else { 0.035 })
        })
        .border(
            1.0,
            if accent {
                t.accent.alpha(0.55)
            } else {
                t.separator
            },
        )
        .child(body);
    if sending {
        row_el = row_el.child(
            Spinner::new()
                .size(14.0)
                .color(t.text_secondary)
                .build(&t.kit),
        );
    } else if chosen && matches!(answer, CardAnswerPhase::Answered { .. }) {
        row_el = row_el.child(icon(&glyphs::CHECK_SMALL, 15.0).color(t.accent));
    } else if let Some(glyph) = action_icon(action).filter(|_| clickable) {
        row_el = row_el.child(icon(glyph, 15.0).color(t.accent));
    }
    if !clickable {
        return row_el.role("text").label(label);
    }
    row_el = row_el
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press);
    match action {
        InteractiveAction::QuickReply { label, .. } => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            let label = label.clone();
            row_el = row_el.on_press(move |s: &mut AppUiState| {
                s.interactive_step(InteractiveEvent::ClickQuickReply {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    card_index,
                    action_index,
                    label: label.clone(),
                });
            })
        }
        InteractiveAction::OpenUrl { url, .. } => {
            let target = safe_http_url(url);
            row_el = row_el.on_press(move |_s: &mut AppUiState| {
                if let Some(target) = target.as_deref() {
                    open_link(target);
                }
            })
        }
        InteractiveAction::CallPhone { phone, .. } => {
            let phone = phone.trim().to_owned();
            row_el = row_el.on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                tx.copy(phone.clone());
                s.push_toast("Number copied", false);
            })
        }
        InteractiveAction::CopyCode { code, .. } => {
            let code = code.clone();
            row_el = row_el.on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                tx.copy(code.clone());
                s.push_toast("Copied", false);
            })
        }
        InteractiveAction::SelectFromList { label, sections } => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            let label = label.clone();
            let sections = sections.clone();
            row_el = row_el.on_press(move |s: &mut AppUiState| {
                s.open_list_picker(
                    chat.clone(),
                    message_id.clone(),
                    card_index,
                    action_index,
                    label.clone(),
                    sections.clone(),
                );
            })
        }
        InteractiveAction::Unsupported { .. } => {}
    }
    row_el
}

#[allow(clippy::too_many_arguments)]
fn card_tile(
    msg: &MessageItem,
    card: &InteractiveCard,
    card_index: usize,
    media_card_index: Option<usize>,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    width: f32,
) -> El {
    let answer = s
        .interactive
        .card_answer(&msg.chat_id, &msg.id, card_index);
    let mut tile = col()
        .key(format!("icard/{}/{}", msg.id, card_index))
        .w_full()
        .gap(6.0);
    if let Some(doc) = document_header(msg, s, t, card_index, media_card_index, &card.header) {
        tile = tile.child(doc);
    } else if card.header.media().is_some() {
        tile = tile.child(header_media(
            msg,
            s,
            t,
            card_index,
            media_card_index,
            &card.header,
            scale,
            width,
        ));
    } else if let InteractiveHeader::Text(title) = &card.header
        && !title.trim().is_empty()
    {
        tile = tile.child(
            text(title.clone())
                .font(typo::UI_STRONG)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    }
    if let Some(body) = card.body.as_deref().filter(|body| !body.trim().is_empty()) {
        tile = tile.child(crate::ui::widgets::formatted_body(t, body, &[]).w_full());
    }
    if let Some(footer) = card
        .footer
        .as_deref()
        .filter(|footer| !footer.trim().is_empty())
    {
        tile = tile.child(
            text(footer.to_owned())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    if answer.is_failed() {
        tile = tile.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(icon(&glyphs::WARNING, 13.0).color(t.danger))
                .child(
                    text("Couldn't send. Tap an option to try again.")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    if !card.actions.is_empty() {
        let mut actions = col().w_full().gap(6.0).pt(2.0);
        for (action_index, action) in card.actions.iter().enumerate() {
            actions = actions.child(action_row(
                msg,
                card_index,
                action_index,
                action,
                &answer,
                t,
            ));
        }
        tile = tile.child(actions);
    }
    tile
}

pub fn interactive_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Interactive { cards } = &msg.kind else {
        return el();
    };
    let scale = 2.0;
    let media_card_index = cards.iter().position(|card| card.header.media().is_some());
    let card_w = (max_w - 10.0).clamp(180.0, 330.0);
    let mut root = col()
        .key(format!("interactive/{}", msg.id))
        .w(card_w)
        .gap(8.0);
    let carousel = cards.len() > 1;
    for (index, card) in cards.iter().enumerate() {
        let tile = card_tile(
            msg,
            card,
            index,
            media_card_index,
            s,
            t,
            scale,
            card_w - 16.0,
        );
        if carousel {
            root = root.child(
                col()
                    .key(format!("icarousel/{}", index))
                    .w_full()
                    .px(8.0)
                    .py(8.0)
                    .radius(8.0)
                    .fill(t.text.alpha(if t.dark { 0.05 } else { 0.035 }))
                    .border(1.0, t.bubble_border)
                    .child(tile),
            );
        } else {
            root = root.child(tile);
        }
    }
    root
}
