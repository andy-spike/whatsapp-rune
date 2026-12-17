use std::path::{Path, PathBuf};

use rune::tok::TextStyle;
use rune::{
    Color, Cursor, El, FileDialogOptions, Icon, Image, Key, KeyEvent, LoopSpec, ScrollSpec,
    SurfaceFit, Tx, col, el, icon, row, text,
};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, Spinner, Stage, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    DOCUMENT_ICON, DOWNLOAD_ICON, EXPAND_ICON, IMAGE_ICON, MESSAGE_TEXT, MentionLabel, PAUSE_ICON,
    PLAY_ICON, RETRY_ICON, SEND_ICON, SPEAKER_ICON, SPEAKER_MUTE_ICON, VIDEO_ICON,
    format_duration, format_file_size,
};
use crate::ui::state::{
    AppUiState, LightboxPreview, LightboxState, VideoLightboxState, VoiceRecordingAction,
};
use crate::ui::typo;
use crate::ui::widgets::{fnv1a, formatted_body, icon_disc, mention_labels, open_external};

pub const IMAGE_MAX: (f32, f32) = (340.0, 320.0);
pub const STICKER_MAX: f32 = 190.0;
const CARD_W: f32 = 300.0;
const WAVE_BARS: usize = 40;
const FRAME_RADIUS: f32 = 8.0;

const META: TextStyle = typo::META;
const PILL: TextStyle = typo::LABEL;
const FILE_NAME: TextStyle = typo::UI_STRONG;
const BADGE: TextStyle = TextStyle::new(8.5, 700.0);
const TIMER: TextStyle = TextStyle::new(15.0, 500.0);

pub const LIGHTBOX_KEY: &str = "lightbox";
pub const LIGHTBOX_OPEN_KEY: &str = "lightbox-open";
pub const LIGHTBOX_SAVE_KEY: &str = "lightbox-save";
pub const LIGHTBOX_COPY_KEY: &str = "lightbox-copy";
pub const LIGHTBOX_PREV_KEY: &str = "lightbox-prev";
pub const LIGHTBOX_NEXT_KEY: &str = "lightbox-next";
pub const VOICE_BAR_KEY: &str = "voice-bar";
pub const VOICE_CANCEL_KEY: &str = "voice-cancel";
pub const VOICE_SEND_KEY: &str = "voice-send";
pub const VOICE_PAUSE_KEY: &str = "voice-pause";
pub const VOICE_RESUME_KEY: &str = "voice-resume";
pub const VOICE_PREVIEW_KEY: &str = "voice-preview";

pub static OPEN_EXTERNAL_ICON: Icon = Icon {
    name: "wa-open-external",
    view: 24.0,
    body: r#"<path d="M14 4.5h5.5V10M19.5 4.5 11 13M17.5 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8.5a2 2 0 0 1 2-2h4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TRASH_ICON: Icon = Icon {
    name: "wa-trash",
    view: 24.0,
    body: r#"<path d="M4.5 7h15M9.5 7V5a1.5 1.5 0 0 1 1.5-1.5h2A1.5 1.5 0 0 1 14.5 5v2M6.5 7l.8 11.6A2 2 0 0 0 9.3 20.5h5.4a2 2 0 0 0 2-1.9L17.5 7M10.2 11v5.5M13.8 11v5.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub fn rich_media_body(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme) -> El {
    rich_media_body_scaled(msg, s, t, 2.0, IMAGE_MAX.0)
}

pub fn rich_media_body_scaled(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    max_width: f32,
) -> El {
    let media_w = max_width.max(140.0);
    let img_max = IMAGE_MAX.0.min(media_w);
    let card_w = CARD_W.min(media_w);
    if msg.view_once && !msg.deleted {
        let card = view_once_card(msg, t, card_w);
        let caption = match &msg.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => caption,
            _ => &None,
        };
        return with_caption(t, card, caption, &mention_labels(s, msg), card_w);
    }
    match &msg.kind {
        MessageKind::Image { media, caption } => {
            let body = if media.mime_type == "image/gif" {
                gif_frame(msg, s, t, media, scale, img_max)
            } else {
                image_frame(msg, s, t, media, caption, scale, img_max)
            };
            with_caption(
                t,
                body,
                caption,
                &mention_labels(s, msg),
                img_max,
            )
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
            gif_playback,
        } => {
            let body = if *gif_playback || media.mime_type == "image/gif" {
                gif_frame(msg, s, t, media, scale, img_max)
            } else {
                video_frame(msg, s, t, media, *duration_secs, scale, img_max)
            };
            with_caption(
                t,
                body,
                caption,
                &mention_labels(s, msg),
                img_max,
            )
        }
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => audio_card(msg, s, t, media, *duration_secs, *ptt, waveform, card_w),
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => with_caption(
            t,
            document_card(s, msg, t, media, file_name, card_w),
            caption,
            &mention_labels(s, msg),
            card_w,
        ),
        MessageKind::Sticker { media, sound } => sticker_frame(
            msg,
            s,
            t,
            media,
            sound.is_some(),
            scale,
            STICKER_MAX.min(media_w),
        ),
        MessageKind::Text(body) | MessageKind::System(body) => {
            formatted_body(t, body, &mention_labels(s, msg))
        }
        MessageKind::Poll { .. } => {
            crate::ui::rich_cards::poll_card(msg, s, t, card_w)
        }
        MessageKind::Event { .. } => {
            crate::ui::rich_cards::event_card(msg, s, t, card_w)
        }
        MessageKind::Location { .. } => {
            crate::ui::rich_cards::location_card(msg, s, t, card_w)
        }
        MessageKind::ContactCard { .. } => {
            crate::ui::rich_cards::contact_card(msg, s, t, card_w)
        }
        MessageKind::GroupInvite { .. } => {
            crate::ui::rich_cards::group_invite_card(msg, s, t, card_w)
        }
        MessageKind::Unavailable => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            row()
                .key(format!("unavailable/{}", msg.id))
                .gap(6.0)
                .center_y()
                .child(icon(&rune_kit::glyphs::CLOCK, 14.0).color(t.text_secondary))
                .child(
                    text(crate::domain::UNAVAILABLE_TEXT)
                        .font(typo::BODY.italic())
                        .color(t.text_secondary)
                        .wrap(),
                )
                .child(
                    el().key(format!("unavailable-retry/{}", msg.id))
                        .px(6.0)
                        .py(2.0)
                        .radius(6.0)
                        .role("button")
                        .label("Retry")
                        .help("Ask your phone for this message again")
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .hover(t.tok.hover)
                        .press(t.tok.press)
                        .child(text("Retry").font(typo::CAPTION_STRONG).color(t.accent))
                        .on_press(move |s: &mut AppUiState| {
                            s.dispatch(UiCommand::RetryPlaceholder {
                                chat: chat.clone(),
                                message_id: message_id.clone(),
                            });
                        }),
                )
        }
    }
}

fn view_once_card(msg: &MessageItem, t: &WhatsAppTheme, card_w: f32) -> El {
    let kind_label = match &msg.kind {
        MessageKind::Image { .. } => "Photo",
        MessageKind::Video { .. } => "Video",
        MessageKind::Audio { ptt: true, .. } => "Voice message",
        MessageKind::Audio { .. } => "Audio",
        MessageKind::Document { .. } => "Document",
        _ => "Message",
    };
    let opened = msg.view_once_opened && !msg.outgoing;
    let label = if opened {
        "Opened".to_owned()
    } else if msg.outgoing {
        "Sent · View once".to_owned()
    } else {
        format!("{kind_label} · View once")
    };
    let subtitle = if opened {
        "This media can no longer be viewed".to_owned()
    } else if msg.outgoing {
        "Only visible once".to_owned()
    } else {
        match msg.kind.media().map(|media| &media.status) {
            Some(MediaStatus::Downloading(_)) => "Downloading…".to_owned(),
            Some(MediaStatus::Failed(_)) => "Tap to retry".to_owned(),
            _ => "Tap to view once".to_owned(),
        }
    };
    let ink = if opened || msg.outgoing {
        t.text_secondary
    } else {
        t.accent
    };
    let glyph = if opened { &glyphs::EYE_OFF } else { &glyphs::EYE };
    let card = row()
        .key(format!("view-once/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .padding(9.0)
        .radius(FRAME_RADIUS)
        .fill(t.text.alpha(if t.dark { 0.07 } else { 0.05 }))
        .border(1.0, t.bubble_border)
        .child(
            el().size(38.0, 38.0)
                .radius(19.0)
                .center()
                .fill(t.accent.alpha(if opened || msg.outgoing { 0.08 } else { 0.15 }))
                .child(icon(glyph, 18.0).color(ink)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(label.clone()).font(FILE_NAME).color(t.text).truncate())
                .child(
                    text(subtitle)
                        .font(META)
                        .color(t.bubble_meta)
                        .truncate(),
                ),
        );
    if opened || msg.outgoing {
        card
    } else {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        card.role("button")
            .label("View once media")
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                s.request_view_once_open(chat.clone(), message_id.clone());
            })
    }
}

fn with_caption(
    t: &WhatsAppTheme,
    body: El,
    caption: &Option<String>,
    mentions: &[MentionLabel],
    max_w: f32,
) -> El {
    let mut c = col().gap(6.0).child(body);
    if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
        c = c.child(formatted_body(t, caption, mentions).max_w(max_w).px(2.0));
    }
    c
}

fn download(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.request_media_download(chat.clone(), message_id.clone());
    }
}

fn download_and_play(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| s.download_and_play(chat.clone(), message_id.clone())
}

fn is_playing(s: &AppUiState, msg: &MessageItem) -> bool {
    s.playing_audio
        .as_ref()
        .is_some_and(|(c, m)| c == &msg.chat_id && m == &msg.id)
}

fn toggle_playback(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let this = (msg.chat_id.clone(), msg.id.clone());
    move |s: &mut AppUiState| {
        s.play_when_ready = None;
        if s.playing_audio.as_ref() == Some(&this) {
            s.audio_paused = !s.audio_paused;
        } else {
            s.start_playback(this.clone());
        }
    }
}

fn ready_path<'a>(s: &AppUiState, media: &'a MediaMeta) -> Option<&'a PathBuf> {
    match media.status {
        MediaStatus::Ready => media
            .local_path
            .as_ref()
            .filter(|p| s.bridge.is_none() || p.is_file()),
        _ => None,
    }
}

pub(crate) fn load_image_scaled(
    s: &AppUiState,
    path: &Path,
    size_pt: f32,
    scale: f32,
) -> Option<Image> {
    let cache = s.image_cache.as_ref()?;
    let image = cache.file_scaled(path, size_pt, scale);
    s.pin_image(&image);
    Some(image)
}

fn load_image_full(s: &AppUiState, path: &Path) -> Option<Image> {
    let cache = s.image_cache.as_ref()?;
    let image = cache.file_scaled(path, 1600.0, 2.0);
    s.pin_image(&image);
    Some(image)
}

fn natural_size(media: &MediaMeta, image: Option<&Image>) -> Option<(f32, f32)> {
    match (media.width, media.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as f32, h as f32)),
        _ => image
            .and_then(Image::size)
            .filter(|[w, h]| *w > 0 && *h > 0)
            .map(|[w, h]| (w as f32, h as f32)),
    }
}

pub fn fit_box(natural: Option<(f32, f32)>, max: (f32, f32), min: (f32, f32)) -> (f32, f32) {
    let Some((w, h)) = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0) else {
        return (max.0, (max.0 * 0.75).min(max.1));
    };
    let k = (max.0 / w).min(max.1 / h).min(1.0);
    ((w * k).clamp(min.0, max.0), (h * k).clamp(min.1, max.1))
}

fn media_disc(key: String) -> El {
    el().key(key)
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .fill(Color::BLACK.alpha(0.5))
}

fn status_overlay(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    on_dark: bool,
) -> Option<El> {
    let disc = match &media.status {
        MediaStatus::Ready if ready_path(s, media).is_some() => return None,
        MediaStatus::Downloading(_) => media_disc(format!("media-loading/{}", msg.id))
            .label("Downloading")
            .child(Spinner::new().size(18.0).color(Color::WHITE).build(&t.kit)),
        MediaStatus::Failed(_) => media_disc(format!("media-retry/{}", msg.id))
            .role("button")
            .label("Retry download")
            .cursor(rune::Cursor::Pointer)
            .child(icon(&RETRY_ICON, 18.0).color(Color::WHITE))
            .on_press(download(msg)),
        _ => media_disc(format!("media-download/{}", msg.id))
            .role("button")
            .label("Download")
            .cursor(rune::Cursor::Pointer)
            .child(icon(&DOWNLOAD_ICON, 18.0).color(Color::WHITE))
            .on_press(download(msg)),
    };
    let caption = match &media.status {
        MediaStatus::Failed(_) => Some("Couldn't download".to_string()),
        _ => None,
    };
    let label_color = if on_dark {
        Color::WHITE.alpha(0.9)
    } else {
        t.text_secondary
    };
    let mut stack = col().gap(6.0).center_y().child(disc);
    if let Some(caption) = caption {
        stack = stack.child(text(caption).font(META).color(label_color));
    }
    Some(stack)
}

fn frame(t: &WhatsAppTheme, key: String, (w, h): (f32, f32)) -> El {
    el().key(key)
        .size(w, h)
        .radius(FRAME_RADIUS)
        .clip_rounded(FRAME_RADIUS)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border)
}

const PREVIEW_BLUR: f32 = 22.0;

fn photo_layer(image: &Image, fit: SurfaceFit) -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels_fit(image.pixels(), fit)
}

fn blurred_layer(image: &Image, fit: SurfaceFit) -> El {
    photo_layer(image, fit).blur(PREVIEW_BLUR).scale(1.12)
}

pub(crate) fn displayed_dimensions(path: &Path) -> Option<[u32; 2]> {
    use image::ImageDecoder;
    use image::metadata::Orientation;
    let mut decoder = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = decoder.dimensions();
    let turned = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    (w > 0 && h > 0).then_some(if turned { [h, w] } else { [w, h] })
}

fn open_lightbox(
    msg: &MessageItem,
    path: PathBuf,
    caption: Option<String>,
    preview: LightboxPreview,
) -> impl Fn(&mut AppUiState) + 'static {
    let mut base = LightboxState::for_message(msg, path, caption);
    base.preview = Some(preview);
    move |s: &mut AppUiState| {
        let mut state = base.clone();
        if let Some(size) = displayed_dimensions(&state.path) {
            state.natural = Some(size);
        }
        s.open_lightbox(state);
    }
}

fn gif_badge(msg_id: &MessageId) -> El {
    row()
        .key(format!("gif-badge/{msg_id}"))
        .pin(Some(8.0), Some(8.0), None, None)
        .h(20.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(Color::BLACK.alpha(0.62))
        .child(text("GIF").font(typo::BADGE).color(Color::WHITE))
}

pub(crate) fn album_tile(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    size: f32,
) -> El {
    let MessageKind::Image { media, caption } = &msg.kind else {
        return el().size(size, size);
    };
    let ready = ready_path(s, media).cloned();
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|p| load_image_scaled(s, p, size, scale));
    let mut tile = el()
        .key(format!("album-photo/{}", msg.id))
        .size(size, size)
        .radius(FRAME_RADIUS)
        .clip_rounded(FRAME_RADIUS)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    let overlay = status_overlay(s, msg, t, media, image.is_some());
    match &image {
        Some(img) if ready.is_none() => tile = tile.child(blurred_layer(img, SurfaceFit::Fill)),
        Some(img) => tile = tile.child(photo_layer(img, SurfaceFit::Fill)),
        None if overlay.is_none() => {
            tile = tile.child(icon(&IMAGE_ICON, 28.0).color(t.text_secondary.alpha(0.55)));
        }
        None => {}
    }
    if let Some(overlay) = overlay {
        if image.is_some() {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.28)),
            );
        }
        tile = tile.child(overlay);
    }
    if s.highlighted_message.as_ref() == Some(&msg.id) {
        tile = tile.outline(2.0, 2.0, t.accent);
    } else if s.highlight_fading.as_ref() == Some(&msg.id) {
        tile = tile.outline(2.0, 2.0, t.accent.alpha(0.0));
    }
    if media.mime_type == "image/gif" {
        tile = tile.child(gif_badge(&msg.id));
    }
    if let Some(path) = ready {
        tile = tile
            .role("button")
            .label("View photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(open_lightbox(
                msg,
                path.clone(),
                caption.clone(),
                LightboxPreview {
                    path,
                    size_pt: size,
                    scale,
                },
            ));
    } else if matches!(
        media.status,
        MediaStatus::NotDownloaded | MediaStatus::Failed(_)
    ) {
        tile = tile
            .role("button")
            .label("Download photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}

fn image_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    caption: &Option<String>,
    scale: f32,
    max_w: f32,
) -> El {
    let ready = ready_path(s, media).cloned();
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|p| load_image_scaled(s, p, max_w.max(IMAGE_MAX.1), scale));
    let natural = natural_size(media, image.as_ref());
    let fit = if natural.is_some() {
        SurfaceFit::Fill
    } else {
        SurfaceFit::Fit
    };
    let size = fit_box(natural, (max_w, IMAGE_MAX.1), (140.0f32.min(max_w), 96.0));
    let mut tile = frame(t, format!("media/{}", msg.id), size);
    let overlay = status_overlay(s, msg, t, media, image.is_some());
    match &image {
        Some(img) if ready.is_none() => tile = tile.child(blurred_layer(img, fit)),
        Some(img) => tile = tile.child(photo_layer(img, fit)),
        None if overlay.is_none() => {
            tile = tile.child(icon(&IMAGE_ICON, 40.0).color(t.text_secondary.alpha(0.55)));
        }
        None => {}
    }
    if let Some(overlay) = overlay {
        if image.is_some() {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.28)),
            );
        }
        tile = tile.child(overlay);
    }
    if media.mime_type == "image/gif" {
        tile = tile.child(gif_badge(&msg.id));
    }
    if let Some(path) = ready {
        tile = tile
            .role("button")
            .label("View photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(open_lightbox(
                msg,
                path.clone(),
                caption.clone(),
                LightboxPreview {
                    path,
                    size_pt: max_w.max(IMAGE_MAX.1),
                    scale,
                },
            ));
    } else if matches!(
        media.status,
        MediaStatus::NotDownloaded | MediaStatus::Failed(_)
    ) {
        tile = tile
            .role("button")
            .label("Download photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}

fn sticker_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    has_sound: bool,
    scale: f32,
    max_side: f32,
) -> El {
    let ready_file = ready_path(s, media).cloned();
    let ready = ready_file.is_some();
    let image = ready_file
        .or_else(|| media.thumbnail_path.clone())
        .and_then(|p| load_image_scaled(s, &p, max_side, scale));
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(max_side, max_side)
        .center();
    match &image {
        Some(img) => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
            );
        }
        None if ready => {
            tile = tile.child(text("Sticker").font(PILL).color(t.text_secondary));
        }
        None => {
            tile = tile
                .radius(18.0)
                .fill(t.text.alpha(0.05))
                .border(1.0, t.bubble_border);
        }
    }
    if let Some(overlay) = status_overlay(s, msg, t, media, image.is_some()) {
        tile = tile.child(overlay);
    }
    if ready && has_sound {
        let playing = is_playing(s, msg) && !s.audio_paused;
        tile = tile
            .child(
                el().pin(None, None, Some(6.0), Some(6.0))
                    .size(30.0, 30.0)
                    .radius(15.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.55))
                    .child(
                        icon(if playing { &PAUSE_ICON } else { &SPEAKER_ICON }, 16.0)
                            .color(Color::WHITE),
                    ),
            )
            .role("button")
            .label(if playing { "Pause sound" } else { "Play sound" })
            .cursor(rune::Cursor::Pointer)
            .on_press(toggle_playback(msg));
    } else if !ready
        && matches!(
            media.status,
            MediaStatus::NotDownloaded | MediaStatus::Failed(_)
        )
    {
        tile = tile
            .role("button")
            .label("Download sticker")
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}

fn overlay_button(
    key: String,
    label: impl Into<String>,
    glyph: &'static Icon,
    size: f32,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let glyph_size = (size * 0.5).round();
    let label = label.into();
    el().key(key)
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::BLACK.alpha(0.72))
        .press(Color::BLACK.alpha(0.84))
        .on_press(on_press)
        .child(icon(glyph, glyph_size).color(Color::WHITE))
}

fn toggle_video_action(
    msg: &MessageItem,
    path: PathBuf,
    is_gif: bool,
) -> impl Fn(&mut AppUiState) + 'static {
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.toggle_inline_video(chat_id.clone(), message_id.clone(), path.clone(), is_gif);
    }
}

fn open_video_lightbox_action(
    msg: &MessageItem,
    path: PathBuf,
) -> impl Fn(&mut AppUiState) + 'static {
    let msg = msg.clone();
    move |s: &mut AppUiState| {
        let state = VideoLightboxState::for_message(&msg, path.clone());
        s.open_video_lightbox(state);
    }
}

fn external_video_action(path: PathBuf) -> impl Fn(&mut AppUiState) + 'static {
    move |s: &mut AppUiState| open_external(s, &path)
}

fn video_poster_source(s: &AppUiState, media: &MediaMeta) -> Option<PathBuf> {
    if let Some(thumbnail) = media.thumbnail_path.as_ref() {
        return Some(thumbnail.clone());
    }
    let cache_dir = s.media_cache_dir.as_ref()?;
    let local = ready_path(s, media)?;
    let poster = crate::media::video_poster_cache_path(cache_dir, local);
    poster.is_file().then_some(poster)
}

fn video_display_size(
    media: &MediaMeta,
    image: Option<&Image>,
    max_w: f32,
) -> (f32, f32) {
    let known = natural_size(media, image);
    let natural = known.or(Some((16.0, 9.0)));
    fit_box(
        natural.map(|(w, h)| {
            let k = max_w / w;
            (w * k, h * k)
        }),
        (max_w, IMAGE_MAX.1),
        (180.0f32.min(max_w), 110.0),
    )
}

fn gif_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    scale: f32,
    max_w: f32,
) -> El {
    let media_w = max_w.max(140.0);
    let ready = ready_path(s, media).cloned();
    let active = s
        .video_playback
        .status()
        .filter(|status| status.chat_id == msg.chat_id && status.message_id == msg.id);
    let playing = active.as_ref().is_some_and(|status| status.playing);
    let loading = s.video_is_loading(&msg.chat_id, &msg.id);
    let frame_image = if active.is_some() {
        s.video_playback.current_frame_image()
    } else {
        s.inline_gif_cache.preview_image(&msg.chat_id, &msg.id)
    };
    if let Some(image) = &frame_image {
        s.pin_image(image);
    }
    let thumbnail = if frame_image.is_none() {
        media
            .thumbnail_path
            .as_ref()
            .and_then(|path| load_image_scaled(s, path, media_w.max(IMAGE_MAX.1), scale))
    } else {
        None
    };
    let displayed = frame_image.as_ref().or(thumbnail.as_ref());
    let size = video_display_size(media, displayed, max_w);
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(image) = displayed {
        let layer = if ready.is_some() {
            photo_layer(image, SurfaceFit::Fit)
        } else {
            blurred_layer(image, SurfaceFit::Fit)
        };
        tile = tile.child(layer).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(if ready.is_some() { 0.10 } else { 0.28 })),
        );
    } else if ready.is_some() {
        tile = tile.child(icon(&IMAGE_ICON, 36.0).color(Color::WHITE.alpha(0.7)));
    }
    if let Some(path) = ready {
        let toggle = toggle_video_action(msg, path.clone(), true);
        tile = tile.child(
            el().key(format!("video-play-{}", msg.id))
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .role("button")
                .label(if playing { "Pause GIF" } else { "Play GIF" })
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(toggle),
        );
        tile = tile.child(gif_badge(&msg.id));
        if loading {
            tile = tile.child(
                el().absolute(0.0, 0.0).w_full().h_full().center().child(
                    el().size(40.0, 40.0)
                        .radius(20.0)
                        .center()
                        .fill(Color::BLACK.alpha(0.5))
                        .child(Spinner::new().size(18.0).color(Color::WHITE).build(&t.kit)),
                ),
            );
        }
        let lightbox = open_video_lightbox_action(msg, path.clone());
        tile = tile.child(
            overlay_button(
                format!("video-expand-{}", msg.id),
                "Open GIF in player",
                &EXPAND_ICON,
                30.0,
                lightbox,
            )
            .pin(None, Some(8.0), Some(8.0), None),
        );
        let external = external_video_action(path);
        tile = tile.child(
            overlay_button(
                format!("video-external-{}", msg.id),
                "Open GIF externally",
                &OPEN_EXTERNAL_ICON,
                30.0,
                external,
            )
            .pin(None, None, Some(8.0), Some(8.0)),
        );
    } else {
        if let Some(overlay) = status_overlay(s, msg, t, media, displayed.is_some()) {
            if displayed.is_some() {
                tile = tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.28)),
                );
            }
            tile = tile.child(overlay);
        }
        if matches!(
            media.status,
            MediaStatus::NotDownloaded | MediaStatus::Failed(_)
        ) {
            tile = tile
                .role("button")
                .label("Download GIF")
                .cursor(Cursor::Pointer)
                .on_press(download(msg));
        }
    }
    tile
}

fn video_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    scale: f32,
    max_w: f32,
) -> El {
    let media_w = max_w.max(140.0);
    let ready = ready_path(s, media).cloned();
    let active = s
        .video_playback
        .status()
        .filter(|status| status.chat_id == msg.chat_id && status.message_id == msg.id);
    let playing = active.as_ref().is_some_and(|status| status.playing);
    let muted = active.as_ref().is_some_and(|status| status.muted);
    let loading = s.video_is_loading(&msg.chat_id, &msg.id);
    let frame_image = if active.is_some() {
        s.video_playback.current_frame_image()
    } else {
        None
    };
    if let Some(image) = &frame_image {
        s.pin_image(image);
    }
    let poster = if frame_image.is_none() {
        video_poster_source(s, media)
            .as_ref()
            .and_then(|path| load_image_scaled(s, path, media_w.max(IMAGE_MAX.1), scale))
    } else {
        None
    };
    let displayed = frame_image.as_ref().or(poster.as_ref());
    let size = video_display_size(media, displayed, max_w);
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(image) = displayed {
        let layer = if ready.is_some() {
            photo_layer(image, SurfaceFit::Fit)
        } else {
            blurred_layer(image, SurfaceFit::Fit)
        };
        tile = tile.child(layer).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(if ready.is_some() { 0.16 } else { 0.28 })),
        );
    } else if ready.is_some() {
        tile = tile.child(icon(&VIDEO_ICON, 38.0).color(Color::WHITE.alpha(0.72)));
    }
    let Some(path) = ready else {
        if let Some(overlay) = status_overlay(s, msg, t, media, displayed.is_some()) {
            if displayed.is_some() {
                tile = tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.28)),
                );
            }
            tile = tile.child(overlay);
        }
        return if matches!(
            media.status,
            MediaStatus::NotDownloaded | MediaStatus::Failed(_)
        ) {
            tile.role("button")
                .label("Download video")
                .cursor(Cursor::Pointer)
                .on_press(download(msg))
        } else {
            tile
        };
    };
    let toggle = toggle_video_action(msg, path.clone(), false);
    let lightbox = open_video_lightbox_action(msg, path.clone());
    let external = external_video_action(path.clone());
    match &active {
        None => {
            let center = if loading {
                el().key(format!("video-play-{}", msg.id))
                    .size(52.0, 52.0)
                    .radius(26.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .border(1.5, Color::WHITE.alpha(0.85))
                    .role("button")
                    .label("Preparing video")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .on_press(toggle)
                    .child(Spinner::new().size(20.0).color(Color::WHITE).build(&t.kit))
            } else {
                el().key(format!("video-play-{}", msg.id))
                    .size(52.0, 52.0)
                    .radius(26.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .border(1.5, Color::WHITE.alpha(0.85))
                    .role("button")
                    .label("Play video")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(Color::BLACK.alpha(0.72))
                    .press(Color::BLACK.alpha(0.84))
                    .on_press(toggle)
                    .child(icon(&PLAY_ICON, 24.0).color(Color::WHITE).ml(3.0))
            };
            tile = tile.child(center);
            if let Some(secs) = duration {
                tile = tile.child(
                    row()
                        .pin(Some(8.0), None, None, Some(8.0))
                        .h(20.0)
                        .px(7.0)
                        .gap(4.0)
                        .center_y()
                        .radius(10.0)
                        .fill(Color::BLACK.alpha(0.55))
                        .child(icon(&PLAY_ICON, 9.0).color(Color::WHITE))
                        .child(text(format_duration(secs)).font(META).color(Color::WHITE)),
                );
            }
            tile = tile.child(
                overlay_button(
                    format!("video-expand-{}", msg.id),
                    "Open in video player",
                    &EXPAND_ICON,
                    30.0,
                    lightbox,
                )
                .pin(None, Some(8.0), Some(8.0), None),
            );
            tile = tile.child(
                overlay_button(
                    format!("video-external-{}", msg.id),
                    "Open video externally",
                    &OPEN_EXTERNAL_ICON,
                    30.0,
                    external,
                )
                .pin(None, None, Some(8.0), Some(8.0)),
            );
        }
        Some(status) => {
            let progress = status.progress.clamp(0.0, 1.0);
            let mut bar = row()
                .key(format!("video-progress-{}", msg.id))
                .pin(Some(8.0), Some(8.0), Some(8.0), None)
                .h(3.0)
                .radius(1.5)
                .clip_rounded(1.5)
                .fill(Color::WHITE.alpha(0.28));
            if progress > 0.0 {
                bar = bar.child(el().h_full().w_frac(progress).fill(Color::WHITE));
            }
            tile = tile.child(bar);
            let controls = row()
                .key(format!("video-controls-{}", msg.id))
                .pin(None, None, Some(8.0), Some(8.0))
                .gap(4.0)
                .center_y()
                .padding(4.0)
                .radius(20.0)
                .fill(Color::BLACK.alpha(0.55))
                .child(overlay_button(
                    format!("video-play-{}", msg.id),
                    if playing { "Pause video" } else { "Play video" },
                    if playing { &PAUSE_ICON } else { &PLAY_ICON },
                    28.0,
                    toggle_video_action(msg, path.clone(), false),
                ))
                .child(overlay_button(
                    format!("video-mute-{}", msg.id),
                    if muted { "Unmute" } else { "Mute" },
                    if muted {
                        &SPEAKER_MUTE_ICON
                    } else {
                        &SPEAKER_ICON
                    },
                    28.0,
                    |s: &mut AppUiState| s.toggle_video_mute(),
                ))
                .child(overlay_button(
                    format!("video-expand-{}", msg.id),
                    "Open in video player",
                    &EXPAND_ICON,
                    28.0,
                    lightbox,
                ))
                .child(overlay_button(
                    format!("video-external-{}", msg.id),
                    "Open video externally",
                    &OPEN_EXTERNAL_ICON,
                    28.0,
                    external,
                ));
            tile = tile.child(controls);
        }
    }
    tile
}

pub fn waveform_heights(waveform: &[u8], bars: usize, seed: &str) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    if waveform.is_empty() {
        let h = fnv1a(seed);
        let phase = (h % 628) as f32 / 100.0;
        return (0..bars)
            .map(|i| {
                let x = i as f32;
                let jitter = ((h.rotate_left(i as u32 * 7) & 0xff) as f32) / 255.0;
                let wave =
                    0.5 + 0.3 * (x * 0.45 + phase).sin() + 0.2 * (x * 1.3 + phase * 2.0).sin();
                (0.18 + 0.62 * wave.clamp(0.0, 1.0) * (0.55 + 0.45 * jitter)).clamp(0.12, 1.0)
            })
            .collect();
    }
    (0..bars)
        .map(|i| {
            let a = i * waveform.len() / bars;
            let b = ((i + 1) * waveform.len() / bars)
                .max(a + 1)
                .min(waveform.len());
            let peak = waveform[a..b].iter().copied().max().unwrap_or(0);
            (f32::from(peak.min(100)) / 100.0).max(0.1)
        })
        .collect()
}

fn audio_play_button(
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    ready: bool,
    playing: bool,
    ptt: bool,
) -> El {
    let key = format!("audio-play/{}", msg.id);
    let ink = if ptt { t.accent } else { t.warning };
    let fill = ink.alpha(if playing { 0.28 } else { 0.16 });
    match &media.status {
        MediaStatus::Downloading(_) => el()
            .key(key)
            .size(44.0, 44.0)
            .radius(22.0)
            .center()
            .fill(fill)
            .label("Downloading")
            .child(Spinner::new().size(18.0).color(ink).build(&t.kit)),
        _ if ready => {
            let glyph = if playing { &PAUSE_ICON } else { &PLAY_ICON };
            icon_disc(
                key,
                44.0,
                if playing { "Pause" } else { "Play" },
                glyph,
                22.0,
                ink,
            )
            .fill(fill)
            .on_press(toggle_playback(msg))
        }
        MediaStatus::Failed(_) => {
            icon_disc(key, 44.0, "Retry download", &RETRY_ICON, 18.0, t.danger)
                .fill(t.danger.alpha(0.14))
                .on_press(download_and_play(msg))
        }
        _ if ptt => icon_disc(key, 44.0, "Play", &PLAY_ICON, 22.0, ink)
            .fill(fill)
            .on_press(download_and_play(msg)),
        _ => icon_disc(key, 44.0, "Download and play", &DOWNLOAD_ICON, 18.0, ink)
            .fill(fill)
            .on_press(download_and_play(msg)),
    }
}

#[allow(clippy::too_many_arguments)]
fn audio_card(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    ptt: bool,
    waveform: &[u8],
    card_w: f32,
) -> El {
    let is_active = s
        .playing_audio
        .as_ref()
        .is_some_and(|(c, m)| c == &msg.chat_id && m == &msg.id);
    let playing = is_active && !s.audio_paused;
    let ready = ready_path(s, media).is_some();
    let button = audio_play_button(msg, t, media, ready, playing, ptt);

    let tint = if is_active {
        t.accent
    } else if ready {
        t.text_secondary.alpha(0.8)
    } else {
        t.text_secondary.alpha(0.45)
    };
    let bars = (((card_w - 104.0).max(40.0)) / 4.5).floor() as usize;
    let bars = bars.clamp(12, WAVE_BARS);
    let filled_bars = if is_active {
        ((s.audio_progress.clamp(0.0, 1.0)) * bars as f32).round() as usize
    } else {
        0
    };
    let mut wave = row()
        .key(format!("audio-wave/{}", msg.id))
        .h(28.0)
        .gap(2.0)
        .center_y();
    for (i, amp) in waveform_heights(waveform, bars, msg.id.as_str())
        .into_iter()
        .enumerate()
    {
        let bar_fill = if is_active && i < filled_bars {
            t.accent
        } else if is_active {
            t.text_secondary.alpha(0.35)
        } else {
            tint
        };
        wave = wave.child(el().w(2.5).h(3.0 + 23.0 * amp).radius(1.25).fill(bar_fill));
    }
    if ready {
        let wave_chat = msg.chat_id.clone();
        let wave_id = msg.id.clone();
        wave = wave
            .role("slider")
            .label("Seek audio")
            .cursor(rune::Cursor::Pointer)
            .on_drag(move |s: &mut AppUiState, d: &mut rune::Drag, _tx: &mut Tx| {
                if d.w <= 0.0 || matches!(d.phase, rune::Phase::Up) {
                    return;
                }
                let fraction = (d.x / d.w).clamp(0.0, 1.0);
                let target = (wave_chat.clone(), wave_id.clone());
                if s.playing_audio.as_ref() == Some(&target) {
                    s.seek_audio(fraction);
                } else if s
                    .message(&target.0, &target.1)
                    .is_some_and(|m| {
                        m.kind
                            .media()
                            .is_some_and(|media| media.status == MediaStatus::Ready)
                    })
                {
                    s.start_playback(target);
                    s.seek_audio(fraction);
                }
            });
    }

    let length = if is_active {
        let elapsed = format_duration(s.audio_position_secs as u32);
        match duration {
            Some(total) => format!("{elapsed} / {}", format_duration(total)),
            None => elapsed,
        }
    } else {
        duration
            .map(format_duration)
            .unwrap_or_else(|| "--:--".into())
    };
    let meta_label = match media.size_bytes {
        Some(size) if !ready && !ptt => format!("{length} · {}", format_file_size(size)),
        _ => length,
    };
    let meta = text(meta_label).font(META).color(t.bubble_meta);

    let mut meta_row = row().gap(4.0).center_y();
    if ptt {
        meta_row = meta_row.child(icon(&glyphs::MIC, 12.0).color(t.accent));
    }
    let mut meta_row = meta_row.child(meta);
    if is_active {
        meta_row = meta_row.child(
            el().key(format!("audio-speed/{}", msg.id))
                .role("button")
                .label("Playback speed")
                .cursor(rune::Cursor::Pointer)
                .h(18.0)
                .px(6.0)
                .radius(9.0)
                .center()
                .fill(t.accent.alpha(0.14))
                .on_press(|s: &mut AppUiState| s.cycle_audio_speed())
                .child(
                    text(format!("{}x", s.audio_speed))
                        .font(META)
                        .color(t.accent),
                ),
        );
    }

    row()
        .key(format!("audio/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .py(3.0)
        .child(button)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(wave)
                .child(meta_row),
        )
}

pub fn extension_badge(file_name: &str, mime: &str) -> String {
    let from_name = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());
    let from_mime = mime
        .split('/')
        .nth(1)
        .filter(|sub| *sub != "octet-stream")
        .map(|sub| sub.rsplit(['.', '-', '+']).next().unwrap_or(sub))
        .filter(|e| !e.is_empty());
    from_name
        .or(from_mime)
        .map(|e| e.chars().take(4).collect::<String>().to_ascii_uppercase())
        .unwrap_or_else(|| "FILE".into())
}

fn document_card(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    file_name: &str,
    card_w: f32,
) -> El {
    let ext = extension_badge(file_name, &media.mime_type);
    let mut meta = Vec::new();
    if let Some(size) = media.size_bytes {
        meta.push(format_file_size(size));
    }
    meta.push(ext.clone());
    let ready = ready_path(s, media).cloned();
    let action_btn = |key: String, label: &str, glyph: &'static Icon, color: Color| {
        icon_disc(key, 34.0, label, glyph, 16.0, color).border(1.5, color.alpha(0.55))
    };
    let trailing = match &media.status {
        MediaStatus::Downloading(_) => el()
            .key(format!("media-loading/{}", msg.id))
            .size(34.0, 34.0)
            .radius(17.0)
            .center()
            .border(1.5, t.text_secondary.alpha(0.55))
            .label("Downloading")
            .child(
                Spinner::new()
                    .size(14.0)
                    .color(t.text_secondary)
                    .build(&t.kit),
            ),
        _ if ready.is_some() => row()
            .key(format!("document-open/{}", msg.id))
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(14.0)
            .fill(t.accent.alpha(0.16))
            .child(text("Open").font(PILL).color(t.accent)),
        MediaStatus::Failed(_) => action_btn(
            format!("media-retry/{}", msg.id),
            "Retry download",
            &RETRY_ICON,
            t.danger,
        )
        .on_press(download(msg)),
        _ => action_btn(
            format!("media-download/{}", msg.id),
            "Download",
            &DOWNLOAD_ICON,
            t.text_secondary,
        )
        .on_press(download(msg)),
    };
    let badge = col()
        .size(38.0, 46.0)
        .radius(6.0)
        .center()
        .gap(2.0)
        .fill(t.accent.alpha(0.14))
        .border(1.0, t.accent.alpha(0.22))
        .child(icon(&DOCUMENT_ICON, 18.0).color(t.accent))
        .child(text(ext).font(BADGE).color(t.accent));
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(file_name.to_owned())
                .font(FILE_NAME)
                .color(t.text)
                .truncate_middle(),
        )
        .child(text(meta.join(" · ")).font(META).color(t.bubble_meta));
    let mut card = row()
        .key(format!("document/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .padding(9.0)
        .radius(FRAME_RADIUS)
        .fill(t.text.alpha(if t.dark { 0.07 } else { 0.05 }))
        .border(1.0, t.bubble_border)
        .child(badge)
        .child(info)
        .child(trailing);
    if let Some(path) = ready {
        card = card
            .role("button")
            .label(format!("Open {file_name}"))
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut AppUiState| open_external(s, &path));
    }
    card
}

pub(crate) fn close_lightbox(s: &mut AppUiState) {
    s.close_lightbox();
}

const AVATAR_FULL_SIDE: f32 = 640.0;

enum LightboxImage {
    Ready(Image),
    Placeholder(Image),
    Loading,
    Failed,
}

fn lightbox_image(s: &AppUiState, lb: &LightboxState) -> LightboxImage {
    let decoded = |path: &Path| {
        if !path.is_file() {
            return None;
        }
        load_image_full(s, path)
    };
    let full = decoded(&lb.path);
    if let Some(image) = full.as_ref().filter(|i| i.size().is_some()) {
        return LightboxImage::Ready(image.clone());
    }
    let bubble = lb
        .preview
        .as_ref()
        .and_then(|p| load_image_scaled(s, &p.path, p.size_pt, p.scale))
        .filter(|i| i.size().is_some());
    if let Some(image) = bubble {
        return LightboxImage::Placeholder(image);
    }
    let fallback = lb.fallback.as_deref().and_then(decoded);
    if let Some(image) = fallback.as_ref().filter(|i| i.size().is_some()) {
        return LightboxImage::Placeholder(image.clone());
    }
    let pending = |image: &Option<Image>| image.as_ref().is_some_and(|i| i.error().is_none());
    if pending(&full) || pending(&fallback) || (s.image_cache.is_none() && lb.path.is_file()) {
        LightboxImage::Loading
    } else {
        LightboxImage::Failed
    }
}

const LIGHTBOX_CAPTION_MAX_H: f32 = 168.0;
const LIGHTBOX_CAPTION_PAD: f32 = 16.0;

fn lightbox_caption_height(caption: &str, width: f32) -> f32 {
    let per_line = ((width - 2.0 * LIGHTBOX_CAPTION_PAD) / 7.6).max(8.0);
    let lines: f32 = caption
        .lines()
        .map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0))
        .sum();
    (lines * 21.0).min(LIGHTBOX_CAPTION_MAX_H) + 2.0 * 12.0 + 1.0
}

fn lightbox_stage_size(natural: [f32; 2], window: [f32; 2], caption: Option<&str>) -> [f32; 2] {
    const SPARE: f32 = 48.0;
    const CHROME: f32 = 64.0 + 76.0 + 56.0;
    let max_w = (window[0] - 96.0).clamp(320.0, 1080.0);
    let [nw, nh] = natural.map(|v| v.max(1.0));
    let fit = |caption_h: f32| {
        let max_h = (window[1] - CHROME - caption_h).max(200.0);
        let k = ((max_w - SPARE) / nw).min((max_h - SPARE) / nh).min(1.0);
        [
            (nw * k + SPARE).clamp(420.0, max_w),
            (nh * k + SPARE).clamp(200.0, max_h),
        ]
    };
    let Some(caption) = caption else {
        return fit(0.0);
    };
    let first = fit(lightbox_caption_height(caption, max_w));
    fit(lightbox_caption_height(caption, first[0]))
}

fn lightbox_caption_section(t: &WhatsAppTheme, caption: &str, width: f32) -> El {
    col()
        .key("lightbox-caption")
        .w(width)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key("lightbox-caption-scroll")
                .w_full()
                .max_h(LIGHTBOX_CAPTION_MAX_H + 24.0)
                .px(LIGHTBOX_CAPTION_PAD)
                .py(12.0)
                .scroll(ScrollSpec::default())
                .child(formatted_body(t, caption, &[]).w_full().min_w(0.0)),
        )
}

fn lightbox_status(t: &WhatsAppTheme, size: [f32; 2], label: &str, busy: bool) -> El {
    let mut status = col()
        .key("lightbox-status")
        .size(size[0], size[1])
        .center()
        .gap(12.0)
        .fill(t.kit.c.layer_01);
    status = if busy {
        status.child(
            Spinner::new()
                .size(26.0)
                .color(t.text_secondary)
                .build(&t.kit),
        )
    } else {
        status.child(icon(&IMAGE_ICON, 48.0).color(t.text_secondary.alpha(0.6)))
    };
    status.child(
        text(label.to_owned())
            .font(MESSAGE_TEXT)
            .color(t.text_secondary),
    )
}

fn gallery_entry(
    s: &AppUiState,
    msg: &MessageItem,
) -> Option<(MessageId, PathBuf, Option<String>)> {
    if msg.deleted || msg.view_once {
        return None;
    }
    let MessageKind::Image { media, caption } = &msg.kind else {
        return None;
    };
    let path = ready_path(s, media)?.clone();
    Some((msg.id.clone(), path, caption.clone()))
}

fn gallery_entries(s: &AppUiState, chat_id: &ChatId) -> Vec<(MessageId, PathBuf, Option<String>)> {
    s.messages
        .get(chat_id)
        .map(|list| list.iter().filter_map(|msg| gallery_entry(s, msg)).collect())
        .unwrap_or_default()
}

pub(crate) fn lightbox_gallery_position(
    s: &AppUiState,
    lb: &LightboxState,
) -> Option<(usize, usize)> {
    let id = lb.message_id.as_ref()?;
    let entries = gallery_entries(s, &lb.chat_id);
    let index = entries.iter().position(|(message_id, _, _)| message_id == id)?;
    Some((index + 1, entries.len()))
}

pub(crate) fn step_lightbox(s: &mut AppUiState, delta: isize) -> bool {
    let Some((chat_id, current_id)) = s.lightbox.as_ref().and_then(|lb| {
        let message_id = lb.message_id.clone()?;
        Some((lb.chat_id.clone(), message_id))
    }) else {
        return false;
    };
    let entries = gallery_entries(s, &chat_id);
    if entries.len() < 2 {
        return false;
    }
    let Some(index) = entries
        .iter()
        .position(|(message_id, _, _)| message_id == &current_id)
    else {
        return false;
    };
    let target = (index as isize + delta).rem_euclid(entries.len() as isize) as usize;
    let Some((next_id, path, caption)) = entries.into_iter().nth(target) else {
        return false;
    };
    let Some(msg) = s.message(&chat_id, &next_id).cloned() else {
        return false;
    };
    let mut state = LightboxState::for_message(&msg, path, caption);
    if let Some(size) = displayed_dimensions(&state.path) {
        state.natural = Some(size);
    }
    s.open_lightbox(state);
    true
}

fn lightbox_key_nav(s: &mut AppUiState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let m = ev.mods;
    if m.cmd || m.ctrl || m.alt {
        return false;
    }
    match ev.key {
        Key::Left => {
            let _ = step_lightbox(s, -1);
            true
        }
        Key::Right => {
            let _ = step_lightbox(s, 1);
            true
        }
        _ => false,
    }
}

fn lightbox_footer(
    t: &WhatsAppTheme,
    path: &Path,
    copy_image: Option<Image>,
    position: Option<(usize, usize)>,
) -> El {
    let open_path = path.to_path_buf();
    let copy_button = Button::new("Copy image")
        .variant(ButtonVariant::Ghost)
        .on_press_tx(move |s: &mut AppUiState, tx: &mut Tx| {
            let Some(image) = copy_image.clone() else {
                s.push_toast("This photo isn't ready to copy yet", true);
                return;
            };
            tx.copy_image_then(&image, |s: &mut AppUiState, result, _tx| match result {
                Ok(()) => s.push_toast("Image copied", false),
                Err(error) => s.push_toast(format!("Couldn't copy image: {error}"), true),
            });
        })
        .build(&t.kit);
    let save_source = path.to_path_buf();
    let save_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "photo".to_owned());
    let save_button = Button::new("Save as…")
        .variant(ButtonVariant::Ghost)
        .on_press_tx(move |s: &mut AppUiState, tx: &mut Tx| {
            let source = save_source.clone();
            let options = FileDialogOptions {
                title: "Save image".into(),
                directory: s.settings.download_dir.clone(),
                file_name: Some(save_name.clone()),
                ..FileDialogOptions::default()
            }
            .filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]);
            tx.save_file(options, move |s: &mut AppUiState, result, _tx| match result {
                Ok(Some(dest)) => {
                    if dest == source {
                        s.push_toast("Choose a different file name or folder", true);
                        return;
                    }
                    match std::fs::copy(&source, &dest) {
                        Ok(_) => s.push_toast("Image saved", false),
                        Err(error) => {
                            s.push_toast(format!("Couldn't save image: {error}"), true);
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => s.push_toast(format!("Couldn't save image: {error}"), true),
            });
        })
        .build(&t.kit);
    let open_button = Button::new("Open in app")
        .variant(ButtonVariant::Ghost)
        .icon(&OPEN_EXTERNAL_ICON)
        .on_press(move |s: &mut AppUiState| open_external(s, &open_path))
        .build(&t.kit);

    let mut footer = row()
        .key("lightbox-footer")
        .w_full()
        .center_y()
        .gap(6.0);
    if let Some((index, total)) = position.filter(|(_, total)| *total > 1) {
        footer = footer
            .child(
                el().key("lightbox-counter").px(8.0).child(
                    text(format!("{index} / {total}"))
                        .font(META)
                        .color(t.text_secondary),
                ),
            )
            .child(el().grow(1.0))
            .child(
                el().key(LIGHTBOX_PREV_KEY).child(
                    IconButton::new(&glyphs::CHEVRON_LEFT)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Previous photo")
                        .help("Previous photo")
                        .on_press(|s: &mut AppUiState| {
                            let _ = step_lightbox(s, -1);
                        })
                        .build(&t.kit),
                ),
            )
            .child(
                el().key(LIGHTBOX_NEXT_KEY).child(
                    IconButton::new(&glyphs::CHEVRON_RIGHT)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Next photo")
                        .help("Next photo")
                        .on_press(|s: &mut AppUiState| {
                            let _ = step_lightbox(s, 1);
                        })
                        .build(&t.kit),
                ),
            );
    } else {
        footer = footer.child(el().grow(1.0));
    }
    footer
        .child(el().key(LIGHTBOX_COPY_KEY).child(copy_button))
        .child(el().key(LIGHTBOX_SAVE_KEY).child(save_button))
        .child(el().key(LIGHTBOX_OPEN_KEY).child(open_button))
        .on_key_preview(lightbox_key_nav)
}

pub fn lightbox_overlay(s: &AppUiState, t: &WhatsAppTheme, window: [f32; 2], layer: &mut Vec<El>) {
    let Some(lb) = &s.lightbox else {
        s.lightbox_waiting.set(false);
        return;
    };
    let shown_path = match &lb.fallback {
        Some(fallback) if !lb.path.is_file() => fallback.as_path(),
        _ => lb.path.as_path(),
    };
    let caption = lb.caption.as_deref().filter(|c| !c.trim().is_empty());
    let title = lb.title.clone().unwrap_or_else(|| {
        shown_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let image = lightbox_image(s, lb);
    s.lightbox_waiting.set(match &image {
        LightboxImage::Loading => true,
        LightboxImage::Placeholder(_) => lb.path.is_file(),
        LightboxImage::Ready(_) | LightboxImage::Failed => false,
    });
    let natural = match (lb.natural, &image) {
        (Some([w, h]), _) => [w as f32, h as f32],
        (None, LightboxImage::Ready(image)) => image
            .size()
            .map_or([1.0, 1.0], |[w, h]| [w as f32, h as f32]),
        (None, LightboxImage::Placeholder(image)) => {
            image
                .size()
                .map_or([AVATAR_FULL_SIDE, AVATAR_FULL_SIDE], |[w, h]| {
                    let k = AVATAR_FULL_SIDE / w.max(h).max(1) as f32;
                    [w as f32 * k, h as f32 * k]
                })
        }
        (None, _) => [640.0, 480.0],
    };
    let size = lightbox_stage_size(natural, window, caption);
    let copy_image = match &image {
        LightboxImage::Ready(image) | LightboxImage::Placeholder(image) => Some(image.clone()),
        LightboxImage::Loading | LightboxImage::Failed => None,
    };
    let position = lightbox_gallery_position(s, lb);
    let body = match image {
        LightboxImage::Ready(image) | LightboxImage::Placeholder(image) => Stage::new(
            |s: &mut AppUiState| &mut s.lightbox_zoom,
            natural,
            el().key("lightbox-image")
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        )
        .icons(&glyphs::PLUS, &glyphs::MINUS, &glyphs::FIT)
        .labels("Zoom in", "Zoom out", "Fit", "Zoom controls")
        .build(&s.lightbox_zoom, &t.kit, size),
        LightboxImage::Loading => el()
            .key("lightbox-status")
            .size(size[0], size[1])
            .fill(t.kit.c.layer_01),
        LightboxImage::Failed => lightbox_status(t, size, "Can't show this photo", false),
    };
    let mut dialog = Dialog::new(LIGHTBOX_KEY, title)
        .open(true)
        .width(size[0])
        .fit()
        .layer_margin(32.0)
        .child(
            el().key("lightbox-body")
                .size(size[0], size[1])
                .focusable(true)
                .autofocus()
                .on_key_preview(lightbox_key_nav)
                .child(body),
        )
        .footer(lightbox_footer(t, shown_path, copy_image, position))
        .on_close(close_lightbox);
    if let Some(caption) = caption {
        dialog = dialog.child(lightbox_caption_section(t, caption, size[0]));
    }
    if let Some(subtitle) = lb.subtitle.clone() {
        dialog = dialog.description(subtitle);
    }
    dialog.build(&t.kit, layer);
}

fn end_recording(s: &mut AppUiState, action: VoiceRecordingAction) {
    s.voice_recording_action = action;
    s.recording_voice = false;
    s.recording_elapsed_secs = 0.0;
    s.recording_level.set(0.0);
    s.reset_recording_state();
}

pub fn voice_recording_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let paused = s.recording_paused;
    let cancel = icon_disc(
        VOICE_CANCEL_KEY,
        40.0,
        "Cancel recording",
        &TRASH_ICON,
        20.0,
        t.danger,
    )
    .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Cancel));

    let timer = text(format_duration(s.recording_elapsed_secs.max(0.0) as u32))
        .key("voice-time")
        .font(TIMER)
        .color(t.text);

    let send = icon_disc(
        VOICE_SEND_KEY,
        44.0,
        "Send voice message",
        &SEND_ICON,
        20.0,
        t.on_accent,
    )
    .fill(t.accent)
    .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Send));

    let mut bar = row()
        .key(VOICE_BAR_KEY)
        .w_full()
        .h(62.0)
        .px(14.0)
        .gap(14.0)
        .center_y()
        .fill(t.header)
        .child(cancel);
    if paused {
        let preview_playing = s.recording_preview_playing;
        let preview = icon_disc(
            VOICE_PREVIEW_KEY,
            40.0,
            if preview_playing {
                "Pause preview"
            } else {
                "Play preview"
            },
            if preview_playing {
                &PAUSE_ICON
            } else {
                &PLAY_ICON
            },
            18.0,
            t.accent,
        )
        .fill(t.accent.alpha(0.16))
        .on_press(|s: &mut AppUiState| {
            if s.recording_preview_playing {
                s.recording_preview_playing = false;
            } else {
                if s.recording_preview_progress >= 0.999 {
                    s.recording_preview_progress = 0.0;
                    s.recording_preview_position_secs = 0.0;
                }
                s.recording_preview_playing = true;
            }
        });
        let progress = el()
            .key("voice-preview-progress")
            .grow(1.0)
            .shrink()
            .h(6.0)
            .radius(3.0)
            .fill(t.text.alpha(0.10))
            .child(
                el().w_frac(s.recording_preview_progress.clamp(0.0, 1.0))
                    .h_full()
                    .radius(3.0)
                    .fill(t.accent),
            );
        let resume = icon_disc(
            VOICE_RESUME_KEY,
            40.0,
            "Resume recording",
            &glyphs::MIC,
            18.0,
            t.accent,
        )
        .fill(t.accent.alpha(0.16))
        .on_press(|s: &mut AppUiState| {
            s.recording_paused = false;
            s.recording_preview_playing = false;
        });
        bar = bar
            .child(preview)
            .child(row().gap(8.0).center_y().child(timer))
            .child(progress)
            .child(resume)
            .child(send);
    } else {
        let dot = el()
            .size(22.0, 22.0)
            .center()
            .child(
                el().absolute(0.0, 0.0)
                    .size(22.0, 22.0)
                    .radius(11.0)
                    .fill(t.danger.alpha(0.28))
                    .live_scale(&s.recording_level),
            )
            .child(
                el().key("voice-dot")
                    .size(10.0, 10.0)
                    .radius(5.0)
                    .fill(t.danger)
                    .looping(LoopSpec::opacity(1.2, 0.0, 0.3, 1.0)),
            );
        let meter = el()
            .key("voice-level")
            .grow(1.0)
            .shrink()
            .h(6.0)
            .radius(3.0)
            .fill(t.text.alpha(0.10))
            .child(
                el().w_full()
                    .h_full()
                    .radius(3.0)
                    .fill(t.accent)
                    .origin(0.0, 0.5)
                    .live_w_frac(&s.recording_level),
            );
        let pause = icon_disc(
            VOICE_PAUSE_KEY,
            40.0,
            "Pause recording",
            &PAUSE_ICON,
            18.0,
            t.text_secondary,
        )
        .fill(t.text.alpha(0.10))
        .on_press(|s: &mut AppUiState| {
            s.recording_paused = true;
            s.recording_preview_playing = false;
            s.recording_preview_position_secs = 0.0;
            s.recording_preview_progress = 0.0;
        });
        bar = bar
            .child(row().gap(8.0).center_y().child(dot).child(timer))
            .child(meter)
            .child(pause)
            .child(send);
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_box_respects_bounds_and_aspect() {
        assert_eq!(
            fit_box(Some((1600.0, 1200.0)), IMAGE_MAX, (140.0, 96.0)),
            (340.0, 255.0)
        );
        let (w, h) = fit_box(Some((600.0, 1200.0)), IMAGE_MAX, (140.0, 96.0));
        assert!(
            (w - 160.0).abs() < 0.01 && (h - 320.0).abs() < 0.01,
            "{w}x{h}"
        );
        assert_eq!(
            fit_box(Some((50.0, 40.0)), IMAGE_MAX, (140.0, 96.0)),
            (140.0, 96.0)
        );
        assert_eq!(fit_box(None, IMAGE_MAX, (140.0, 96.0)), (340.0, 255.0));
    }

    #[test]
    fn waveform_resamples_and_falls_back_deterministically() {
        let bars = waveform_heights(&[0, 50, 100, 25], 2, "x");
        assert_eq!(bars, vec![0.5, 1.0]);
        let a = waveform_heights(&[], WAVE_BARS, "msg-1");
        assert_eq!(a.len(), WAVE_BARS);
        assert_eq!(a, waveform_heights(&[], WAVE_BARS, "msg-1"));
        assert!(a.iter().all(|h| (0.1..=1.0).contains(h)));
        assert!(waveform_heights(&[], 0, "x").is_empty());
    }

    #[test]
    fn extension_badge_prefers_name_then_mime() {
        assert_eq!(
            extension_badge("report.final.pdf", "application/pdf"),
            "PDF"
        );
        assert_eq!(extension_badge("notes", "text/plain"), "PLAI");
        assert_eq!(
            extension_badge("archive", "application/octet-stream"),
            "FILE"
        );
        assert_eq!(extension_badge("slides.pptx", ""), "PPTX");
    }
}
