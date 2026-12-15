use std::path::{Path, PathBuf};

use rune::tok::TextStyle;
use rune::{Color, El, Icon, Image, Key, LoopSpec, SurfaceFit, col, el, icon, row, text};
use rune_kit::{PreviewFrame, Progress, Spinner, glyphs};

use crate::domain::{MediaMeta, MediaStatus, MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    DOCUMENT_ICON, DOWNLOAD_ICON, IMAGE_ICON, MESSAGE_TEXT, PAUSE_ICON, PLAY_ICON, RETRY_ICON,
    SEND_ICON, format_duration, format_file_size, render_formatted_text,
};
use crate::ui::state::{AppUiState, LightboxState, VoiceRecordingAction};
use crate::ui::typo;
use crate::ui::widgets::{fnv1a, formatted_body, icon_disc, open_external};

pub const IMAGE_MAX: (f32, f32) = (340.0, 320.0);
pub const STICKER_MAX: f32 = 160.0;
const CARD_W: f32 = 300.0;
const WAVE_BARS: usize = 40;
const FRAME_RADIUS: f32 = 8.0;

const META: TextStyle = typo::META;
const PILL: TextStyle = typo::LABEL;
const FILE_NAME: TextStyle = typo::UI_STRONG;
const BADGE: TextStyle = TextStyle::new(8.5, 700.0);
const TIMER: TextStyle = TextStyle::new(15.0, 500.0);

pub const LIGHTBOX_KEY: &str = "lightbox";
pub const LIGHTBOX_CLOSE_KEY: &str = "lightbox-close";
pub const LIGHTBOX_OPEN_KEY: &str = "lightbox-open";
pub const VOICE_BAR_KEY: &str = "voice-bar";
pub const VOICE_CANCEL_KEY: &str = "voice-cancel";
pub const VOICE_SEND_KEY: &str = "voice-send";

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
    match &msg.kind {
        MessageKind::Image { media, caption } => with_caption(
            t,
            image_frame(msg, s, t, media, caption, scale, img_max),
            caption,
            img_max,
        ),
        MessageKind::Video {
            media,
            caption,
            duration_secs,
        } => with_caption(
            t,
            video_frame(msg, s, t, media, *duration_secs, scale, img_max),
            caption,
            img_max,
        ),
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
            card_w,
        ),
        MessageKind::Sticker { media } => sticker_frame(msg, s, t, media, scale, STICKER_MAX.min(media_w)),
        MessageKind::Text(body) | MessageKind::System(body) => formatted_body(t, body),
        MessageKind::Unavailable => row()
            .key(format!("unavailable/{}", msg.id))
            .gap(6.0)
            .center_y()
            .child(icon(&rune_kit::glyphs::CLOCK, 14.0).color(t.text_secondary))
            .child(
                text(crate::domain::UNAVAILABLE_TEXT)
                    .font(typo::BODY.italic())
                    .color(t.text_secondary)
                    .wrap(),
            ),
    }
}

fn with_caption(t: &WhatsAppTheme, body: El, caption: &Option<String>, max_w: f32) -> El {
    let mut c = col().gap(6.0).child(body);
    if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
        c = c.child(formatted_body(t, caption).max_w(max_w).px(2.0));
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

fn ready_path<'a>(s: &AppUiState, media: &'a MediaMeta) -> Option<&'a PathBuf> {
    match media.status {
        MediaStatus::Ready => media
            .local_path
            .as_ref()
            .filter(|p| s.bridge.is_none() || p.is_file()),
        _ => None,
    }
}

pub(crate) fn load_image_scaled(s: &AppUiState, path: &Path, size_pt: f32, scale: f32) -> Option<Image> {
    let cache = s.image_cache.as_ref()?;
    let image = cache.file_scaled(path, size_pt, scale);
    s.pin_image(&image);
    Some(image)
}

pub(crate) fn image_decode_state(
    s: &AppUiState,
    msg: &MessageItem,
    media_max_w: f32,
    scale: f32,
) -> u8 {
    let Some(cache) = s.image_cache.as_ref() else {
        return 0;
    };
    let (media, size_pt) = match &msg.kind {
        MessageKind::Image { media, .. } => (
            media,
            IMAGE_MAX.0.min(media_max_w.max(140.0)).max(IMAGE_MAX.1),
        ),
        MessageKind::Sticker { media } => (media, STICKER_MAX.min(media_max_w.max(140.0))),
        _ => return 0,
    };
    if media.status != MediaStatus::Ready {
        return 0;
    }
    let Some(path) = ready_path(s, media) else {
        return 0;
    };
    let image = cache.file_scaled(path, size_pt, scale);
    s.pin_image(&image);
    if image.size().is_some() {
        2
    } else if image.error().is_some() {
        3
    } else {
        1
    }
}

fn load_image_full(s: &AppUiState, path: &Path) -> Option<Image> {
    let cache = s.image_cache.as_ref()?;
    let image = cache.file(path, 1024.0, 2.0);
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

fn scrim_pill() -> El {
    row()
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(17.0)
        .fill(Color::BLACK.alpha(0.5))
}

fn decode_spinner(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    el().key(format!("media-decoding/{}", msg.id))
        .size(36.0, 36.0)
        .radius(18.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .child(Spinner::new().size(16.0).color(Color::WHITE).build(&t.kit))
}

fn status_overlay(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
) -> Option<El> {
    match &media.status {
        MediaStatus::Ready if ready_path(s, media).is_some() => None,
        MediaStatus::Downloading(p) => {
            let label = if *p > 0.005 {
                format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0)
            } else {
                "Downloading".to_owned()
            };
            Some(
                scrim_pill()
                    .key(format!("media-loading/{}", msg.id))
                    .fill(Color::BLACK.alpha(0.60))
                    .px(14.0)
                    .gap(8.0)
                    .child(Spinner::new().size(16.0).color(Color::WHITE).build(&t.kit))
                    .child(text(label).font(PILL).color(Color::WHITE)),
            )
        }
        MediaStatus::Failed(_) => Some(
            scrim_pill()
                .key(format!("media-retry/{}", msg.id))
                .role("button")
                .label("Retry download")
                .cursor(rune::Cursor::Pointer)
                .child(icon(&RETRY_ICON, 16.0).color(Color::WHITE))
                .child(text("Retry").font(PILL).color(Color::WHITE))
                .on_press(download(msg)),
        ),
        _ => {
            let mut pill = scrim_pill()
                .key(format!("media-download/{}", msg.id))
                .role("button")
                .label("Download")
                .cursor(rune::Cursor::Pointer)
                .child(icon(&DOWNLOAD_ICON, 16.0).color(Color::WHITE));
            if let Some(size) = media.size_bytes {
                pill = pill.child(text(format_file_size(size)).font(PILL).color(Color::WHITE));
            }
            Some(pill.on_press(download(msg)))
        }
    }
}

fn progress_strip(t: &WhatsAppTheme, media: &MediaMeta) -> Option<El> {
    let MediaStatus::Downloading(p) = media.status else {
        return None;
    };
    let value = if p > 0.005 {
        Some(p.clamp(0.0, 1.0))
    } else {
        None
    };
    Some(
        el().pin(Some(10.0), None, Some(10.0), Some(8.0))
            .child(Progress::new(value).build(&t.kit)),
    )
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

fn photo_layer(image: &Image, fit: SurfaceFit) -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels_fit(image.pixels(), fit)
}

fn open_lightbox(
    msg: &MessageItem,
    path: PathBuf,
    caption: Option<String>,
) -> impl Fn(&mut AppUiState) + 'static {
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.open_lightbox(LightboxState {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path: path.clone(),
            caption: caption.clone(),
        });
    }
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
    match &image {
        Some(img) => tile = tile.child(photo_layer(img, fit)),
        None => {
            tile = tile.child(icon(&IMAGE_ICON, 40.0).color(t.text_secondary.alpha(0.55)));
        }
    }
    if let Some(overlay) = status_overlay(s, msg, t, media) {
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
    if ready.is_some()
        && image
            .as_ref()
            .is_some_and(|img| img.size().is_none() && img.error().is_none())
    {
        tile = tile.child(decode_spinner(t, msg));
    }
    if let Some(strip) = progress_strip(t, media) {
        tile = tile.child(strip);
    }
    if let Some(path) = ready {
        tile = tile
            .role("button")
            .label("View photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(open_lightbox(msg, path, caption.clone()));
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
    scale: f32,
    max_side: f32,
) -> El {
    let ready_file = ready_path(s, media).cloned();
    let ready = ready_file.is_some();
    let image = ready_file
        .or_else(|| media.thumbnail_path.clone())
        .and_then(|p| load_image_scaled(s, &p, max_side, scale));
    let size = fit_box(
        natural_size(media, image.as_ref()),
        (max_side, max_side),
        (64.0, 64.0),
    );
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(size.0, size.1)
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
    if ready
        && image
            .as_ref()
            .is_some_and(|img| img.size().is_none() && img.error().is_none())
    {
        tile = tile.child(decode_spinner(t, msg));
    }
    if let Some(overlay) = status_overlay(s, msg, t, media) {
        tile = tile.child(overlay);
    }
    if let Some(strip) = progress_strip(t, media) {
        tile = tile.child(strip);
    }
    if !ready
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

fn video_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    scale: f32,
    max_w: f32,
) -> El {
    let poster = media
        .thumbnail_path
        .as_ref()
        .and_then(|p| load_image_scaled(s, p, max_w.max(IMAGE_MAX.1), scale));
    let known = natural_size(media, poster.as_ref());
    let fit = if known.is_some() {
        SurfaceFit::Fill
    } else {
        SurfaceFit::Fit
    };
    let natural = known.or(Some((16.0, 9.0)));
    let size = fit_box(
        natural.map(|(w, h)| {
            let k = max_w / w;
            (w * k, h * k)
        }),
        (max_w, IMAGE_MAX.1),
        (180.0f32.min(max_w), 110.0),
    );
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(img) = &poster {
        tile = tile.child(photo_layer(img, fit)).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(0.18)),
        );
    }
    let ready = ready_path(s, media).cloned();
    tile = match status_overlay(s, msg, t, media) {
        Some(overlay) => tile.child(overlay),
        None => tile.child(
            el().size(52.0, 52.0)
                .radius(26.0)
                .center()
                .fill(Color::BLACK.alpha(0.5))
                .border(1.5, Color::WHITE.alpha(0.85))
                .child(icon(&PLAY_ICON, 24.0).color(Color::WHITE).ml(3.0)),
        ),
    };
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
    if let Some(strip) = progress_strip(t, media) {
        tile = tile.child(strip);
    }
    match ready {
        Some(path) => tile
            .role("button")
            .label("Play video")
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut AppUiState| open_external(s, &path)),
        None if matches!(
            media.status,
            MediaStatus::NotDownloaded | MediaStatus::Failed(_)
        ) => tile
            .role("button")
            .label("Download video")
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg)),
        None => tile,
    }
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
) -> El {
    let key = format!("audio-play/{}", msg.id);
    match &media.status {
        MediaStatus::Downloading(_) => el()
            .key(key)
            .size(38.0, 38.0)
            .radius(19.0)
            .center()
            .role("button")
            .label("Downloading")
            .child(Spinner::new().size(18.0).build(&t.kit)),
        _ if ready => {
            let chat = msg.chat_id.clone();
            let id = msg.id.clone();
            let glyph = if playing { &PAUSE_ICON } else { &PLAY_ICON };
            let ink = if playing { t.accent } else { t.text_secondary };
            icon_disc(key, 38.0, if playing { "Pause" } else { "Play" }, glyph, 22.0, ink)
                .fill(t.accent.alpha(if playing { 0.22 } else { 0.0 }))
                .on_press(move |s: &mut AppUiState| {
                    let this = (chat.clone(), id.clone());
                    if s.playing_audio.as_ref() == Some(&this) {
                        s.audio_paused = !s.audio_paused;
                    } else {
                        s.playing_audio = Some(this);
                        s.audio_paused = false;
                        s.audio_position_secs = 0.0;
                        s.audio_progress = 0.0;
                    }
                })
        }
        MediaStatus::Failed(_) => icon_disc(key, 38.0, "Retry download", &RETRY_ICON, 17.0, t.danger)
            .border(1.5, t.danger.alpha(0.7))
            .on_press(download(msg)),
        _ => icon_disc(key, 38.0, "Download", &DOWNLOAD_ICON, 17.0, t.text_secondary)
            .border(1.5, t.text_secondary.alpha(0.6))
            .on_press(download(msg)),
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
    let button = audio_play_button(msg, t, media, ready, playing);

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
    let meta_label = match &media.status {
        MediaStatus::Downloading(p) => {
            if *p > 0.005 {
                format!("Downloading {:.0}%", p.clamp(0.0, 1.0) * 100.0)
            } else {
                "Downloading…".to_owned()
            }
        }
        _ => match media.size_bytes {
            Some(size) if !ready => format!("{length} · {}", format_file_size(size)),
            _ => length,
        },
    };
    let meta = text(meta_label).font(META).color(t.bubble_meta);

    let leading = if ptt {
        el().size(44.0, 44.0)
            .radius(22.0)
            .center()
            .fill(t.accent.alpha(if playing { 0.28 } else { 0.16 }))
            .child(icon(&glyphs::MIC, 20.0).color(t.accent))
    } else {
        el().size(44.0, 44.0)
            .radius(8.0)
            .center()
            .fill(t.warning.alpha(0.18))
            .child(icon(&PLAY_ICON, 18.0).color(t.warning))
    };

    row()
        .key(format!("audio/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .py(3.0)
        .child(leading)
        .child(button)
        .child(col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(wave).child(meta))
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
        MediaStatus::Downloading(p) => {
            let mut busy = col().w(44.0).center().gap(3.0).child(
                Spinner::new()
                    .size(16.0)
                    .build(&t.kit)
                    .key(format!("media-loading/{}", msg.id)),
            );
            if *p > 0.005 {
                busy = busy.child(
                    text(format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0))
                        .font(META)
                        .color(t.text_secondary),
                );
            }
            busy
        }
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
    let meta_label = match &media.status {
        MediaStatus::Downloading(p) => {
            if *p > 0.005 {
                format!("Downloading {:.0}%", p.clamp(0.0, 1.0) * 100.0)
            } else {
                "Downloading…".to_owned()
            }
        }
        _ => meta.join(" · "),
    };
    let progress_value = match &media.status {
        MediaStatus::Downloading(p) => Some(if *p > 0.005 {
            Some(p.clamp(0.0, 1.0))
        } else {
            None
        }),
        _ => None,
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
    let mut info = col()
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
        .child(text(meta_label).font(META).color(t.bubble_meta));
    if let Some(value) = progress_value {
        info = info.child(
            Progress::new(value)
                .build(&t.kit)
                .key(format!("media-progress/{}", msg.id)),
        );
    }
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

const ZOOM_STEP: f32 = std::f32::consts::SQRT_2;
const ZOOM_MAX: f32 = 8.0;

fn adjust_zoom(s: &mut AppUiState, f: impl FnOnce(f32) -> f32) {
    s.lightbox_zoom = f(s.lightbox_zoom).clamp(1.0, ZOOM_MAX);
}

pub(crate) fn close_lightbox(s: &mut AppUiState) {
    s.close_lightbox();
}

fn lightbox_top_bar(path: &Path) -> El {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let top_btn = |key: &str, label: &str, glyph: &'static Icon| {
        icon_disc(key, 36.0, label, glyph, 18.0, Color::WHITE).fill(Color::WHITE.alpha(0.10))
    };
    let open_path = path.to_path_buf();
    row()
        .key("lightbox-top")
        .w_full()
        .h(48.0)
        .gap(10.0)
        .center_y()
        .child(icon(&IMAGE_ICON, 18.0).color(Color::WHITE.alpha(0.7)))
        .child(
            text(file_name)
                .font(typo::BODY_STRONG)
                .color(Color::WHITE.alpha(0.92))
                .truncate_middle()
                .grow(1.0)
                .shrink(),
        )
        .child(
            top_btn(LIGHTBOX_OPEN_KEY, "Open externally", &OPEN_EXTERNAL_ICON)
                .on_press(move |s: &mut AppUiState| open_external(s, &open_path)),
        )
        .child(top_btn(LIGHTBOX_CLOSE_KEY, "Close", &glyphs::CLOSE).on_press(close_lightbox))
}

fn lightbox_viewport(s: &AppUiState, path: &Path, zoom: f32) -> El {
    let child = match load_image_full(s, path) {
        Some(img) => el()
            .key("lightbox-image")
            .w_full()
            .h_full()
            .pixels_fit(img.pixels(), SurfaceFit::Fit)
            .scale(zoom),
        None => col()
            .key("lightbox-image")
            .center()
            .gap(10.0)
            .child(icon(&IMAGE_ICON, 64.0).color(Color::WHITE.alpha(0.35)))
            .child(
                text("Preview unavailable")
                    .font(MESSAGE_TEXT)
                    .color(Color::WHITE.alpha(0.6)),
            ),
    };
    el().key("lightbox-viewport")
        .w_full()
        .grow(1.0)
        .shrink()
        .clip_soft(0.0)
        .center()
        .child(child)
}

pub fn lightbox_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(lb) = &s.lightbox else {
        return;
    };
    let zoom = s.lightbox_zoom.clamp(1.0, ZOOM_MAX);
    let mut content = col()
        .key("lightbox-content")
        .w_full()
        .h_full()
        .gap(12.0)
        .child(lightbox_top_bar(&lb.path))
        .child(lightbox_viewport(s, &lb.path, zoom));
    if let Some(caption) = lb.caption.as_deref().filter(|c| !c.trim().is_empty()) {
        content = content.child(
            row().key("lightbox-caption").w_full().center().child(
                render_formatted_text(
                    caption,
                    Color::WHITE.alpha(0.92),
                    t.link,
                    Color::WHITE.alpha(0.12),
                )
                .max_w(720.0),
            ),
        );
    }

    layer.push(
        el().key(LIGHTBOX_KEY)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(Color::BLACK.alpha(0.88)),
    );
    layer.push(
        PreviewFrame::new(content)
            .zoom(
                format!("{:.0}%", zoom * 100.0),
                |s: &mut AppUiState, _| adjust_zoom(s, |z| z / ZOOM_STEP),
                |s: &mut AppUiState, _| s.lightbox_zoom = 1.0,
                |s: &mut AppUiState, _| adjust_zoom(s, |z| z * ZOOM_STEP),
            )
            .icons(&glyphs::MINUS, &glyphs::PLUS)
            .labels("Zoom out", "Fit to window", "Zoom in", "Close")
            .on_key(|s: &mut AppUiState, ev, _| {
                let m = ev.mods;
                if matches!(&ev.key, Key::Text(c) if c == "0") && !m.cmd && !m.ctrl && !m.alt {
                    s.lightbox_zoom = 1.0;
                    return true;
                }
                false
            })
            .on_close(|s: &mut AppUiState, _| close_lightbox(s))
            .build(&t.kit),
    );
}

fn end_recording(s: &mut AppUiState, action: VoiceRecordingAction) {
    s.voice_recording_action = action;
    s.recording_voice = false;
    s.recording_elapsed_secs = 0.0;
    s.recording_level.set(0.0);
}

pub fn voice_recording_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let cancel = icon_disc(VOICE_CANCEL_KEY, 40.0, "Cancel recording", &TRASH_ICON, 20.0, t.danger)
        .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Cancel));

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
    let timer = text(format_duration(s.recording_elapsed_secs.max(0.0) as u32))
        .key("voice-time")
        .font(TIMER)
        .color(t.text);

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

    row()
        .key(VOICE_BAR_KEY)
        .w_full()
        .h(62.0)
        .px(14.0)
        .gap(14.0)
        .center_y()
        .fill(t.header)
        .child(cancel)
        .child(row().gap(8.0).center_y().child(dot).child(timer))
        .child(meter)
        .child(send)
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
