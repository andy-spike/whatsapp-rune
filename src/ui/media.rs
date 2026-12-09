//! Media bubbles, lightbox viewer and voice-recording bar (owned by Wave 2B).
//!
//! * [`rich_media_body`] renders every non-text [`MessageKind`]: decoded photos and stickers
//!   (through [`AppUiState::image_cache`]), video posters, voice notes with a waveform, and
//!   document cards. Every action goes through state or [`UiCommand`]s.
//! * [`lightbox_overlay`] pushes the full-window photo viewer onto an overlay layer.
//! * [`voice_recording_bar`] replaces the composer while [`AppUiState::recording_voice`] is set.
//!
//! The lightbox uses [`rune_kit::PreviewFrame`] (the stateless sibling of `ImageZoom`'s
//! `Preview`: same modal root, Escape, backdrop dismissal and zoom bar). `Preview` needs a lens to
//! an `ImageZoom` owned by state, and `AppUiState` has none, so the zoom level lives in a
//! thread-local cell keyed by the open message and resets whenever another photo opens.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::tok::TextStyle;
use rune::{Color, El, Icon, Image, Key, LoopSpec, SurfaceFit, col, el, icon, row, text};
use rune_kit::{PreviewFrame, Progress, Spinner, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    DOCUMENT_ICON, DOWNLOAD_ICON, IMAGE_ICON, MESSAGE_TEXT, PAUSE_ICON, PLAY_ICON, RETRY_ICON,
    SEND_ICON, format_duration, format_file_size, render_formatted_text,
};
use crate::ui::state::{AppUiState, LightboxState, VoiceRecordingAction};

/// Photo frames never exceed this box (points).
pub const IMAGE_MAX: (f32, f32) = (340.0, 320.0);
/// Stickers never exceed this square (points).
pub const STICKER_MAX: f32 = 160.0;
/// Width of audio and document cards.
const CARD_W: f32 = 300.0;
/// Bars in a voice-note waveform.
const WAVE_BARS: usize = 40;
const FRAME_RADIUS: f32 = 8.0;

const META: TextStyle = TextStyle::new(11.0, 400.0);
const PILL: TextStyle = TextStyle::new(12.0, 500.0);
const FILE_NAME: TextStyle = TextStyle::new(13.5, 500.0);
const BADGE: TextStyle = TextStyle::new(8.5, 700.0);
const TIMER: TextStyle = TextStyle::new(15.0, 500.0);

/// Key of the lightbox scrim.
pub const LIGHTBOX_KEY: &str = "lightbox";
/// Key of the lightbox's top-bar close button.
pub const LIGHTBOX_CLOSE_KEY: &str = "lightbox-close";
/// Key of the lightbox's "Open externally" button.
pub const LIGHTBOX_OPEN_KEY: &str = "lightbox-open";
/// Key of the voice-recording bar.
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

// ---------------------------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------------------------

/// The body of a media message: a decoded photo, sticker, video poster, voice note or document
/// card, plus its caption. Text and system kinds fall back to formatted text so the function is
/// total.
pub fn rich_media_body(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme) -> El {
    match &msg.kind {
        MessageKind::Image { media, caption } => with_caption(
            t,
            image_frame(msg, s, t, media, caption),
            caption,
            IMAGE_MAX.0,
        ),
        MessageKind::Video {
            media,
            caption,
            duration_secs,
        } => with_caption(
            t,
            video_frame(msg, s, t, media, *duration_secs),
            caption,
            IMAGE_MAX.0,
        ),
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => audio_card(msg, s, t, media, *duration_secs, *ptt, waveform),
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => with_caption(t, document_card(msg, t, media, file_name), caption, CARD_W),
        MessageKind::Sticker { media } => sticker_frame(msg, s, t, media),
        MessageKind::Text(body) | MessageKind::System(body) => formatted(t, body),
    }
}

fn formatted(t: &WhatsAppTheme, body: &str) -> El {
    render_formatted_text(body, t.text, t.link, t.text.alpha(0.09))
}

fn with_caption(t: &WhatsAppTheme, body: El, caption: &Option<String>, max_w: f32) -> El {
    let mut c = col().gap(6.0).child(body);
    if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
        c = c.child(formatted(t, caption).max_w(max_w).px(2.0));
    }
    c
}

// ---------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------

fn download(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.dispatch(UiCommand::DownloadMedia {
            chat: chat.clone(),
            message_id: message_id.clone(),
        })
    }
}

/// Opens a received file in its default app. Goes through
/// [`open_externally`](crate::media::open_externally), which refuses runnable files.
pub(crate) fn open_external(s: &mut AppUiState, path: &Path) {
    // Unit tests must not launch desktop apps.
    #[cfg(not(test))]
    if let Err(error) = crate::media::open_externally(path) {
        s.push_toast(format!("Couldn't open the file: {error}"), true);
    }
    #[cfg(test)]
    let _ = (s, path);
}

/// The local file when the media is downloaded.
fn ready_path(media: &MediaMeta) -> Option<&PathBuf> {
    match media.status {
        MediaStatus::Ready => media.local_path.as_ref(),
        _ => None,
    }
}

/// Reads a file only on a cache miss: [`rune::ImageCache::load_keyed`] calls `into()` lazily.
struct LazyFile(PathBuf);

impl From<LazyFile> for Arc<[u8]> {
    fn from(file: LazyFile) -> Self {
        std::fs::read(&file.0).unwrap_or_default().into()
    }
}

/// A stable 32-byte cache key for a media file path (WhatsApp media files are immutable once
/// written, so the path identifies the content).
fn path_key(path: &Path) -> [u8; 32] {
    let mut key = [0u8; 32];
    for (i, chunk) in key.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (i as u64, "wa-media", path).hash(&mut h);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    key
}

/// The decoded image for `path`, if a cache is attached. Decoding runs off-thread; the handle
/// paints nothing until ready.
fn load_image(s: &AppUiState, path: &Path) -> Option<Image> {
    let cache = s.image_cache.as_ref()?;
    Some(cache.load_keyed(path_key(path), LazyFile(path.to_path_buf())))
}

/// Natural pixel size: declared metadata first, then the decoded image.
fn natural_size(media: &MediaMeta, image: Option<&Image>) -> Option<(f32, f32)> {
    match (media.width, media.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as f32, h as f32)),
        _ => image
            .and_then(Image::size)
            .filter(|[w, h]| *w > 0 && *h > 0)
            .map(|[w, h]| (w as f32, h as f32)),
    }
}

/// Fits `natural` inside `max`, never upscaling past it, with a floor so tiny or extreme images
/// still make a tappable frame. Unknown sizes get a 4:3 box.
pub fn fit_box(natural: Option<(f32, f32)>, max: (f32, f32), min: (f32, f32)) -> (f32, f32) {
    let Some((w, h)) = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0) else {
        return (max.0, (max.0 * 0.75).min(max.1));
    };
    let k = (max.0 / w).min(max.1 / h).min(1.0);
    ((w * k).clamp(min.0, max.0), (h * k).clamp(min.1, max.1))
}

/// A translucent dark disc or pill that reads on any photo.
fn scrim_pill() -> El {
    row()
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(17.0)
        .fill(Color::BLACK.alpha(0.5))
}

/// The overlay control for a frame that isn't ready: download, progress or retry.
fn status_overlay(msg: &MessageItem, t: &WhatsAppTheme, media: &MediaMeta) -> Option<El> {
    match &media.status {
        MediaStatus::Ready if media.local_path.is_some() => None,
        MediaStatus::Downloading(p) => Some(
            col()
                .center()
                .gap(6.0)
                .child(
                    el().size(44.0, 44.0)
                        .radius(22.0)
                        .center()
                        .fill(Color::BLACK.alpha(0.5))
                        .child(Spinner::new().size(20.0).color(Color::WHITE).build(&t.kit)),
                )
                .child(
                    text(format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0))
                        .font(META)
                        .color(Color::WHITE),
                ),
        ),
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

/// A thin determinate bar along the bottom of a frame while downloading.
fn progress_strip(t: &WhatsAppTheme, media: &MediaMeta) -> Option<El> {
    let MediaStatus::Downloading(p) = media.status else {
        return None;
    };
    Some(
        el().pin(Some(10.0), None, Some(10.0), Some(8.0))
            .child(Progress::new(Some(p.clamp(0.0, 1.0))).build(&t.kit)),
    )
}

/// A rounded, softly tinted frame: the canvas every photo-like tile draws on.
fn frame(t: &WhatsAppTheme, key: String, (w, h): (f32, f32)) -> El {
    el().key(key)
        .size(w, h)
        .radius(FRAME_RADIUS)
        .clip_rounded(FRAME_RADIUS)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border)
}

fn photo_layer(image: &Image) -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels_fit(image.pixels(), SurfaceFit::Fill)
}

fn open_lightbox(
    msg: &MessageItem,
    path: PathBuf,
    caption: Option<String>,
) -> impl Fn(&mut AppUiState) + 'static {
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.lightbox = Some(LightboxState {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path: path.clone(),
            caption: caption.clone(),
        });
    }
}

// ---------------------------------------------------------------------------------------------
// Image
// ---------------------------------------------------------------------------------------------

fn image_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    caption: &Option<String>,
) -> El {
    let ready = ready_path(media).cloned();
    // A downloaded photo decodes from its file; otherwise a thumbnail (if any) previews it.
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|p| load_image(s, p));
    let size = fit_box(
        natural_size(media, image.as_ref()),
        IMAGE_MAX,
        (140.0, 96.0),
    );
    let mut tile = frame(t, format!("media/{}", msg.id), size);
    match &image {
        Some(img) => tile = tile.child(photo_layer(img)),
        None => {
            tile = tile.child(icon(&IMAGE_ICON, 40.0).color(t.text_secondary.alpha(0.55)));
        }
    }
    if let Some(overlay) = status_overlay(msg, t, media) {
        if image.is_some() {
            // Dim the preview so the control reads.
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.28)),
            );
        }
        tile = tile.child(overlay);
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
    }
    tile
}

// ---------------------------------------------------------------------------------------------
// Sticker
// ---------------------------------------------------------------------------------------------

fn sticker_frame(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, media: &MediaMeta) -> El {
    let image = ready_path(media)
        .or(media.thumbnail_path.as_ref())
        .and_then(|p| load_image(s, p));
    let size = fit_box(
        natural_size(media, image.as_ref()),
        (STICKER_MAX, STICKER_MAX),
        (64.0, 64.0),
    );
    // No card chrome: stickers are transparent artwork that sits straight on the bubble.
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(size.0, size.1)
        .center();
    let ready = ready_path(media).is_some();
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
    if let Some(overlay) = status_overlay(msg, t, media) {
        tile = tile.child(overlay);
    }
    tile
}

// ---------------------------------------------------------------------------------------------
// Video
// ---------------------------------------------------------------------------------------------

fn video_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
) -> El {
    let poster = media.thumbnail_path.as_ref().and_then(|p| load_image(s, p));
    // Video posters keep the clip's shape, 16:9 when unknown.
    let natural = natural_size(media, poster.as_ref()).or(Some((16.0, 9.0)));
    let size = fit_box(
        natural.map(|(w, h)| {
            let k = IMAGE_MAX.0 / w;
            (w * k, h * k)
        }),
        IMAGE_MAX,
        (180.0, 110.0),
    );
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(img) = &poster {
        tile = tile.child(photo_layer(img)).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(0.18)),
        );
    }
    let ready = ready_path(media).cloned();
    tile = match status_overlay(msg, t, media) {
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
        None if matches!(media.status, MediaStatus::NotDownloaded) => tile
            .role("button")
            .label("Download video")
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg)),
        None => tile,
    }
}

// ---------------------------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------------------------

fn hash(seed: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut h);
    h.finish()
}

/// Resamples `waveform` (0..=100) to `bars` peak heights in `0.1..=1.0`. An empty waveform gets
/// a deterministic, speech-like pattern seeded by `seed` (two blended sines plus jitter), so the
/// same message always draws the same shape.
pub fn waveform_heights(waveform: &[u8], bars: usize, seed: &str) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    if waveform.is_empty() {
        let h = hash(seed);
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

fn audio_card(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    ptt: bool,
    waveform: &[u8],
) -> El {
    let playing = s
        .playing_audio
        .as_ref()
        .is_some_and(|(c, m)| c == &msg.chat_id && m == &msg.id);
    let ready = ready_path(media).is_some();
    let button = el()
        .key(format!("audio-play/{}", msg.id))
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .role("button")
        .cursor(rune::Cursor::Pointer);
    let button =
        match &media.status {
            MediaStatus::Downloading(_) => button
                .label("Downloading")
                .child(Spinner::new().size(18.0).build(&t.kit)),
            _ if ready => {
                let chat = msg.chat_id.clone();
                let id = msg.id.clone();
                button
                    .label(if playing { "Pause" } else { "Play" })
                    .fill(t.accent.alpha(if playing { 0.22 } else { 0.0 }))
                    .child(
                        icon(if playing { &PAUSE_ICON } else { &PLAY_ICON }, 22.0)
                            .color(if playing { t.accent } else { t.text_secondary }),
                    )
                    .on_press(move |s: &mut AppUiState| {
                        let this = (chat.clone(), id.clone());
                        s.playing_audio = if s.playing_audio.as_ref() == Some(&this) {
                            None
                        } else {
                            Some(this)
                        };
                    })
            }
            MediaStatus::Failed(_) => button
                .label("Retry download")
                .border(1.5, t.danger.alpha(0.7))
                .child(icon(&RETRY_ICON, 17.0).color(t.danger))
                .on_press(download(msg)),
            _ => button
                .label("Download")
                .border(1.5, t.text_secondary.alpha(0.6))
                .child(icon(&DOWNLOAD_ICON, 17.0).color(t.text_secondary))
                .on_press(download(msg)),
        };

    let tint = if playing {
        t.accent
    } else if ready {
        t.text_secondary.alpha(0.8)
    } else {
        t.text_secondary.alpha(0.45)
    };
    let mut wave = row()
        .key(format!("audio-wave/{}", msg.id))
        .h(28.0)
        .gap(2.0)
        .center_y();
    for (i, amp) in waveform_heights(waveform, WAVE_BARS, msg.id.as_str())
        .into_iter()
        .enumerate()
    {
        let mut bar = el().w(2.5).h(3.0 + 23.0 * amp).radius(1.25).fill(tint);
        if playing {
            // A soft shimmer that sweeps left to right while the note plays.
            bar = bar.looping(LoopSpec::opacity(1.1, i as f64 * 0.03, 0.45, 1.0));
        }
        wave = wave.child(bar);
    }
    let length = duration
        .map(format_duration)
        .unwrap_or_else(|| "--:--".into());
    let mut meta = row()
        .gap(6.0)
        .center_y()
        .child(text(length).font(META).color(t.bubble_meta));
    if !ready && let Some(size) = media.size_bytes {
        meta = meta.child(
            text(format!("· {}", format_file_size(size)))
                .font(META)
                .color(t.bubble_meta),
        );
    }

    let mut card = row()
        .key(format!("audio/{}", msg.id))
        .w(CARD_W)
        .gap(10.0)
        .center_y()
        .py(3.0);
    if ptt {
        // Voice notes carry a mic avatar; the dot turns accent while playing.
        card = card.child(
            el().size(44.0, 44.0)
                .radius(22.0)
                .center()
                .fill(t.accent.alpha(if playing { 0.28 } else { 0.16 }))
                .child(icon(&glyphs::MIC, 20.0).color(t.accent)),
        );
    } else {
        card = card.child(
            el().size(44.0, 44.0)
                .radius(8.0)
                .center()
                .fill(t.warning.alpha(0.18))
                .child(icon(&PLAY_ICON, 18.0).color(t.warning)),
        );
    }
    card.child(button)
        .child(col().grow(1.0).shrink().gap(3.0).child(wave).child(meta))
}

// ---------------------------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------------------------

/// Upper-case extension (max 4 chars) from the file name, else from the MIME subtype.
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

fn document_card(msg: &MessageItem, t: &WhatsAppTheme, media: &MediaMeta, file_name: &str) -> El {
    let ext = extension_badge(file_name, &media.mime_type);
    let mut meta = Vec::new();
    if let Some(size) = media.size_bytes {
        meta.push(format_file_size(size));
    }
    meta.push(ext.clone());
    let ready = ready_path(media).cloned();
    let action_btn = |key: String, label: &str, glyph: &'static Icon, color: Color| {
        el().key(key)
            .size(34.0, 34.0)
            .radius(17.0)
            .center()
            .border(1.5, color.alpha(0.55))
            .role("button")
            .label(label)
            .cursor(rune::Cursor::Pointer)
            .child(icon(glyph, 16.0).color(color))
    };
    let trailing = match &media.status {
        MediaStatus::Downloading(p) => col()
            .w(44.0)
            .center()
            .gap(3.0)
            .child(Spinner::new().size(16.0).build(&t.kit))
            .child(
                text(format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0))
                    .font(META)
                    .color(t.text_secondary),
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
    let mut card = row()
        .key(format!("document/{}", msg.id))
        .w(CARD_W)
        .gap(10.0)
        .center_y()
        .padding(9.0)
        .radius(FRAME_RADIUS)
        .fill(t.text.alpha(if t.dark { 0.07 } else { 0.05 }))
        .border(1.0, t.bubble_border)
        .child(badge)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(3.0)
                .child(
                    text(file_name.to_owned())
                        .font(FILE_NAME)
                        .color(t.text)
                        .truncate_middle(),
                )
                .child(text(meta.join(" · ")).font(META).color(t.bubble_meta)),
        )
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

// ---------------------------------------------------------------------------------------------
// Lightbox
// ---------------------------------------------------------------------------------------------

const ZOOM_STEP: f32 = std::f32::consts::SQRT_2;
const ZOOM_MAX: f32 = 8.0;

thread_local! {
    /// `(open message, zoom)`: the lightbox's zoom, reset when another photo opens.
    static LIGHTBOX_ZOOM: Cell<(Option<u64>, f32)> = const { Cell::new((None, 1.0)) };
}

fn zoom_for(id: &MessageId) -> f32 {
    let h = hash(id.as_str());
    LIGHTBOX_ZOOM.with(|z| match z.get() {
        (Some(open), zoom) if open == h => zoom,
        _ => {
            z.set((Some(h), 1.0));
            1.0
        }
    })
}

fn set_zoom(f: impl Fn(f32) -> f32) {
    LIGHTBOX_ZOOM.with(|z| {
        let (id, zoom) = z.get();
        z.set((id, f(zoom).clamp(1.0, ZOOM_MAX)));
    });
}

pub(crate) fn close_lightbox(s: &mut AppUiState) {
    s.lightbox = None;
    LIGHTBOX_ZOOM.with(|z| z.set((None, 1.0)));
}

/// Pushes the full-window photo viewer onto `layer` while [`AppUiState::lightbox`] is set: a
/// dark scrim, a top bar (file name, open externally, close), the photo fitted and zoomable
/// (⌘ +/−/0 and the kit's zoom pill), and the caption. Escape, the close buttons or a click
/// on the backdrop close it.
pub fn lightbox_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(lb) = &s.lightbox else {
        return;
    };
    let zoom = zoom_for(&lb.message_id);
    let k = &t.kit;
    let file_name = lb
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let top_btn = |key: &str, label: &str, glyph: &'static Icon| {
        el().key(key)
            .size(36.0, 36.0)
            .radius(18.0)
            .center()
            .fill(Color::WHITE.alpha(0.10))
            .role("button")
            .label(label)
            .cursor(rune::Cursor::Pointer)
            .child(icon(glyph, 18.0).color(Color::WHITE))
    };
    let open_path = lb.path.clone();
    let top_bar = row()
        .key("lightbox-top")
        .w_full()
        .h(48.0)
        .gap(10.0)
        .center_y()
        .child(icon(&IMAGE_ICON, 18.0).color(Color::WHITE.alpha(0.7)))
        .child(
            text(file_name)
                .font(TextStyle::new(14.0, 500.0))
                .color(Color::WHITE.alpha(0.92))
                .truncate_middle()
                .grow(1.0)
                .shrink(),
        )
        .child(
            top_btn(LIGHTBOX_OPEN_KEY, "Open externally", &OPEN_EXTERNAL_ICON)
                .on_press(move |s: &mut AppUiState| open_external(s, &open_path)),
        )
        .child(top_btn(LIGHTBOX_CLOSE_KEY, "Close", &glyphs::CLOSE).on_press(close_lightbox));

    // The photo, letterboxed into a clipped viewport and scaled about its centre.
    let mut viewport = el()
        .key("lightbox-viewport")
        .w_full()
        .grow(1.0)
        .shrink()
        .clip_soft(0.0)
        .center();
    viewport = match load_image(s, &lb.path) {
        Some(img) => viewport.child(
            el().key("lightbox-image")
                .w_full()
                .h_full()
                .pixels_fit(img.pixels(), SurfaceFit::Fit)
                .scale(zoom),
        ),
        None => viewport.child(
            col()
                .key("lightbox-image")
                .center()
                .gap(10.0)
                .child(icon(&IMAGE_ICON, 64.0).color(Color::WHITE.alpha(0.35)))
                .child(
                    text("Preview unavailable")
                        .font(MESSAGE_TEXT)
                        .color(Color::WHITE.alpha(0.6)),
                ),
        ),
    };

    let mut content = col()
        .key("lightbox-content")
        .w_full()
        .h_full()
        .gap(12.0)
        .child(top_bar)
        .child(viewport);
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
                |_: &mut AppUiState, _| set_zoom(|z| z / ZOOM_STEP),
                |_: &mut AppUiState, _| set_zoom(|_| 1.0),
                |_: &mut AppUiState, _| set_zoom(|z| z * ZOOM_STEP),
            )
            .icons(&glyphs::MINUS, &glyphs::PLUS)
            .labels("Zoom out", "Fit to window", "Zoom in", "Close")
            .on_key(|_: &mut AppUiState, ev, _| {
                // Bare 0 fits, like the kit's Preview.
                let m = ev.mods;
                if matches!(&ev.key, Key::Text(c) if c == "0") && !m.cmd && !m.ctrl && !m.alt {
                    set_zoom(|_| 1.0);
                    return true;
                }
                false
            })
            .on_close(|s: &mut AppUiState, _| close_lightbox(s))
            .build(k),
    );
}

// ---------------------------------------------------------------------------------------------
// Voice-recording bar
// ---------------------------------------------------------------------------------------------

fn end_recording(s: &mut AppUiState, action: VoiceRecordingAction) {
    s.voice_recording_action = action;
    s.recording_voice = false;
    s.recording_elapsed_secs = 0.0;
    s.recording_level.set(0.0);
}

/// Replaces the composer while recording: cancel, a pulsing red dot with the elapsed time, a
/// live input-level meter bound to [`AppUiState::recording_level`] (no rebuilds), and send.
/// Both buttons end the recording and record a [`VoiceRecordingAction`] for the runtime, which
/// finishes (and sends) or cancels the recorder.
pub fn voice_recording_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let cancel = el()
        .key(VOICE_CANCEL_KEY)
        .size(40.0, 40.0)
        .radius(20.0)
        .center()
        .role("button")
        .label("Cancel recording")
        .cursor(rune::Cursor::Pointer)
        .child(icon(&TRASH_ICON, 20.0).color(t.danger))
        .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Cancel));

    // The halo breathes with the input level; the dot pulses on its own.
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

    let send = el()
        .key(VOICE_SEND_KEY)
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .fill(t.accent)
        .role("button")
        .label("Send voice message")
        .cursor(rune::Cursor::Pointer)
        .child(icon(&SEND_ICON, 20.0).color(t.on_accent))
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

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use rune::{Env, KeyEvent, Runtime};

    use super::*;
    use crate::domain::{ChatId, ReceiptState, UserId};

    const CHAT: &str = "1555@s.whatsapp.net";

    fn msg(id: &str, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(CHAT),
            sender_id: UserId::new(CHAT),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_000,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
        }
    }

    fn meta(status: MediaStatus, path: Option<&str>) -> MediaMeta {
        MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(240_000),
            width: Some(1600),
            height: Some(1200),
            local_path: path.map(PathBuf::from),
            thumbnail_path: None,
            status,
            remote_ref: None,
        }
    }

    /// Renders every message in the active chat through `rich_media_body`, plus overlays.
    fn view(s: &AppUiState, _cx: &mut rune::Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(true);
        let mut layer = Vec::new();
        let mut body = col().w_full().gap(12.0).padding(16.0);
        if let Some(list) = s.messages.get(&ChatId::new(CHAT)) {
            for m in list {
                body = body.child(rich_media_body(m, s, &t));
            }
        }
        lightbox_overlay(s, &t, &mut layer);
        let mut root = col().w_full().h_full().child(body.grow(1.0));
        if s.recording_voice {
            root = root.child(voice_recording_bar(s, &t));
        }
        root.children(layer)
    }

    fn runtime(messages: Vec<MessageItem>) -> Runtime<AppUiState> {
        let mut s = AppUiState::default();
        s.messages.insert(ChatId::new(CHAT), messages);
        let mut rt = Runtime::new(s, view, (1000.0, 1800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.find(key).is_some()
    }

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
        // Small images never upscale past their pixels, but keep a tappable floor.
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

    #[test]
    fn renders_every_media_kind() {
        let rt = runtime(vec![
            msg(
                "img-ready",
                MessageKind::Image {
                    media: meta(MediaStatus::Ready, Some("/nonexistent/photo.jpg")),
                    caption: Some("*Sunset*".into()),
                },
            ),
            msg(
                "img-dl",
                MessageKind::Image {
                    media: meta(MediaStatus::NotDownloaded, None),
                    caption: None,
                },
            ),
            msg(
                "img-progress",
                MessageKind::Image {
                    media: meta(MediaStatus::Downloading(0.4), None),
                    caption: None,
                },
            ),
            msg(
                "img-failed",
                MessageKind::Image {
                    media: meta(MediaStatus::Failed("boom".into()), None),
                    caption: None,
                },
            ),
            msg(
                "voice",
                MessageKind::Audio {
                    media: meta(MediaStatus::Ready, Some("/nonexistent/voice.ogg")),
                    duration_secs: Some(83),
                    ptt: true,
                    waveform: vec![10, 40, 90, 60, 30],
                },
            ),
            msg(
                "doc",
                MessageKind::Document {
                    media: meta(MediaStatus::NotDownloaded, None),
                    file_name: "Quarterly report.pdf".into(),
                    caption: Some("Numbers".into()),
                },
            ),
            msg(
                "vid",
                MessageKind::Video {
                    media: meta(MediaStatus::Ready, Some("/nonexistent/clip.mp4")),
                    caption: None,
                    duration_secs: Some(65),
                },
            ),
            msg(
                "stk",
                MessageKind::Sticker {
                    media: meta(MediaStatus::NotDownloaded, None),
                },
            ),
        ]);
        for key in [
            "media/img-ready",
            "media/img-dl",
            "media-download/img-dl",
            "media/img-progress",
            "media-retry/img-failed",
            "audio/voice",
            "audio-play/voice",
            "audio-wave/voice",
            "document/doc",
            "media-download/doc",
            "media/vid",
            "media/stk",
            "media-download/stk",
        ] {
            assert!(has(&rt, key), "missing {key}");
        }
        let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        for want in [
            "Sunset",
            "1:23",
            "1:05",
            "Quarterly report.pdf",
            "40%",
            "Retry",
        ] {
            assert!(
                texts.iter().any(|t| t.contains(want)),
                "missing text {want}"
            );
        }
    }

    #[test]
    fn clicks_open_lightbox_download_and_toggle_audio() {
        let mut rt = runtime(vec![
            msg(
                "img-ready",
                MessageKind::Image {
                    media: meta(MediaStatus::Ready, Some("/nonexistent/photo.jpg")),
                    caption: Some("hi".into()),
                },
            ),
            msg(
                "img-dl",
                MessageKind::Image {
                    media: meta(MediaStatus::NotDownloaded, None),
                    caption: None,
                },
            ),
            msg(
                "voice",
                MessageKind::Audio {
                    media: meta(MediaStatus::Ready, Some("/nonexistent/voice.ogg")),
                    duration_secs: Some(5),
                    ptt: true,
                    waveform: Vec::new(),
                },
            ),
        ]);

        rt.click("media-download/img-dl");
        assert!(matches!(
            rt.state.dispatched_commands.as_slice(),
            [UiCommand::DownloadMedia { message_id, .. }] if message_id.as_str() == "img-dl"
        ));

        rt.click("audio-play/voice");
        assert_eq!(
            rt.state.playing_audio,
            Some((ChatId::new(CHAT), MessageId::new("voice")))
        );
        rt.frame(0.1);
        rt.click("audio-play/voice");
        assert_eq!(rt.state.playing_audio, None);

        rt.click("media/img-ready");
        let lb = rt.state.lightbox.clone().expect("lightbox opens");
        assert_eq!(lb.message_id.as_str(), "img-ready");
        assert_eq!(lb.path, PathBuf::from("/nonexistent/photo.jpg"));
        assert_eq!(lb.caption.as_deref(), Some("hi"));
    }

    #[test]
    fn lightbox_opens_and_closes() {
        let mut rt = runtime(Vec::new());
        assert!(!has(&rt, LIGHTBOX_KEY));
        let open = |rt: &mut Runtime<AppUiState>| {
            rt.update(|s, _| {
                s.lightbox = Some(LightboxState {
                    chat_id: ChatId::new(CHAT),
                    message_id: MessageId::new("img"),
                    path: PathBuf::from("/nonexistent/photo.jpg"),
                    caption: Some("Beach day".into()),
                })
            });
            rt.frame(0.2);
        };

        open(&mut rt);
        assert!(has(&rt, LIGHTBOX_KEY));
        assert!(has(&rt, LIGHTBOX_OPEN_KEY));
        assert!(has(&rt, "lightbox-caption"));
        let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(texts.iter().any(|t| t == "photo.jpg"));
        assert!(texts.iter().any(|t| t == "100%"));

        rt.click(LIGHTBOX_CLOSE_KEY);
        assert!(rt.state.lightbox.is_none());

        open(&mut rt);
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(0.3);
        assert!(rt.state.lightbox.is_none());
    }

    #[test]
    fn decodes_through_the_image_cache_without_panicking() {
        let mut rt = runtime(vec![msg(
            "img",
            MessageKind::Image {
                media: meta(MediaStatus::Ready, Some("/nonexistent/photo.jpg")),
                caption: None,
            },
        )]);
        rt.update(|s, _| s.image_cache = Some(rune::ImageCache::new(Arc::new(|| {}))));
        rt.frame(0.1);
        assert!(has(&rt, "media/img"));
        rt.click("media/img");
        rt.frame(0.2);
        assert!(has(&rt, "lightbox-image"));
    }

    #[test]
    fn voice_bar_renders_and_cancel_resets() {
        let mut rt = runtime(Vec::new());
        rt.update(|s, _| {
            s.recording_voice = true;
            s.recording_elapsed_secs = 7.4;
            s.recording_level.set(0.6);
        });
        rt.frame(0.1);
        assert!(has(&rt, VOICE_BAR_KEY));
        assert!(has(&rt, "voice-level"));
        assert!(has(&rt, VOICE_SEND_KEY));
        let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(texts.iter().any(|t| t == "0:07"));

        rt.click(VOICE_CANCEL_KEY);
        assert!(!rt.state.recording_voice);
        assert_eq!(rt.state.voice_recording_action, VoiceRecordingAction::Cancel);
        assert_eq!(rt.state.recording_level.get(), 0.0);
    }
}
