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
use crate::ui::chat::FooterTone;
use crate::ui::format::{
    DOCUMENT_ICON, DOWNLOAD_ICON, EXPAND_ICON, IMAGE_ICON, MESSAGE_TEXT, MentionLabel, PAUSE_ICON,
    PLAY_ICON, RETRY_ICON, SEND_ICON, SPEAKER_ICON, SPEAKER_MUTE_ICON, VIDEO_ICON, format_duration,
    format_file_size,
};
use crate::ui::state::{
    AppUiState, AudioEvent, LightboxPreview, LightboxState, VideoLightboxState,
    VoiceRecordingAction,
};
use crate::ui::typo;
use crate::ui::widgets::{
    fnv1a, formatted_body_trailing, icon_disc, mention_labels, open_external, path_is_file_cached,
};

pub const IMAGE_MAX: (f32, f32) = (340.0, 320.0);
pub const STICKER_MAX: f32 = 190.0;
const CARD_W: f32 = 300.0;
pub(super) const IMAGE_MIN: (f32, f32) = (180.0, 96.0);
pub(super) const VIDEO_MIN: (f32, f32) = (180.0, 110.0);
const WAVE_BARS: usize = 54;
const WAVE_PITCH: f32 = 4.5;
const FRAME_RADIUS: f32 = 9.0;
const CAPTION_INSET: f32 = 7.0;
const MEDIA_FOOTER_INSET: f32 = 6.0;

const META: TextStyle = typo::META;
const PILL: TextStyle = typo::LABEL;
const FILE_NAME: TextStyle = typo::UI_STRONG;
const BADGE: TextStyle = TextStyle::new(8.5, 700.0);
const TIMER: TextStyle = TextStyle::new(15.0, 500.0);

pub(crate) fn spawn_media_copy(source: PathBuf, dest: PathBuf) {
    if let Err(error) = std::thread::Builder::new()
        .name("save-media-copy".into())
        .spawn(move || {
            if let Err(error) = std::fs::copy(&source, &dest) {
                tracing::warn!(
                    %error,
                    source = %source.display(),
                    dest = %dest.display(),
                    "could not save media file"
                );
            }
        })
    {
        tracing::warn!(%error, "could not spawn media save thread");
    }
}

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
pub const VOICE_VIEW_ONCE_KEY: &str = "voice-view-once";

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

pub(crate) fn rich_media_body_scaled(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    max_width: f32,
    footer: impl Fn(FooterTone) -> El,
) -> El {
    let media_w = max_width.max(140.0);
    let img_max = IMAGE_MAX.0.min(media_w);
    let card_w = CARD_W.min(media_w);
    if msg.is_view_once_placeholder() {
        return row()
            .key(format!("view-once-phone/{}", msg.id))
            .gap(6.0)
            .center_y()
            .child(icon(&rune_kit::glyphs::EYE, 14.0).color(t.text_secondary))
            .child(
                text(msg.preview())
                    .font(typo::BODY.italic())
                    .color(t.text_secondary)
                    .wrap()
                    .grow(1.0)
                    .shrink(),
            )
            .child(footer(FooterTone::Bubble).ml(4.0));
    }
    if msg.view_once && !msg.deleted {
        let card = view_once_card(msg, t, card_w);
        let caption = match &msg.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => caption,
            _ => &None,
        };
        return with_caption(t, card, caption, &mention_labels(s, msg), card_w, 0.0, footer(FooterTone::Bubble));
    }
    match &msg.kind {
        MessageKind::Image { media, caption } => {
            let body = if media.mime_type == "image/gif" {
                gif_frame(msg, s, t, media, scale, img_max)
            } else {
                image_frame(msg, s, t, media, caption, scale, img_max)
            };
            visual_body(s, t, msg, body, caption, img_max, footer)
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
            gif_playback,
            ptv,
        } => {
            let body = if *ptv {
                let side = img_max.clamp(150.0, 240.0);
                el().key(format!("video-note/{}", msg.id))
                    .size(side, side)
                    .radius(side / 2.0)
                    .clip_rounded(side / 2.0)
                    .child(video_frame(msg, s, t, media, *duration_secs, scale, side))
            } else if *gif_playback || media.mime_type == "image/gif" {
                gif_frame(msg, s, t, media, scale, img_max)
            } else {
                video_frame(msg, s, t, media, *duration_secs, scale, img_max)
            };
            visual_body(s, t, msg, body, caption, img_max, footer)
        }
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => audio_card(msg, s, t, media, *duration_secs, *ptt, waveform, card_w, footer(FooterTone::Bubble)),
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
            0.0,
            footer(FooterTone::Bubble),
        ),
        MessageKind::Sticker { media, sound } => col()
            .gap(4.0)
            .items_end()
            .child(sticker_frame(
                msg,
                s,
                t,
                media,
                sound.is_some(),
                scale,
                STICKER_MAX.min(media_w),
            ))
            .child(footer(FooterTone::Floating)),
        MessageKind::Text(body) | MessageKind::System(body) => {
            formatted_body_trailing(
                t,
                body,
                &mention_labels(s, msg),
                Some(footer(FooterTone::Bubble)),
            )
        }
        MessageKind::Poll { .. } => with_footer(
            crate::ui::rich_cards::poll_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
        MessageKind::Event { .. } => with_footer(
            crate::ui::rich_cards::event_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
        MessageKind::Location { .. } => with_footer(
            crate::ui::rich_cards::location_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
        MessageKind::ContactCard { .. } => with_footer(
            crate::ui::rich_cards::contact_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
        MessageKind::GroupInvite { .. } => {
            with_footer(
            crate::ui::rich_cards::group_invite_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        )
        }
        MessageKind::Call { .. } => crate::ui::chat::cards::call_card(msg, t, card_w, footer(FooterTone::Bubble)),
        MessageKind::Interactive { .. } => {
            with_footer(
            crate::ui::rich_cards::interactive_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        )
        }
        MessageKind::Product(_) => with_footer(
            crate::ui::rich_cards::product_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
        MessageKind::Order(_) => with_footer(
            crate::ui::rich_cards::order_card(msg, s, t, card_w),
            footer(FooterTone::Bubble),
        ),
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
                .child(footer(FooterTone::Bubble).ml(4.0))
        }
        MessageKind::Unsupported => row()
            .key(format!("unsupported/{}", msg.id))
            .gap(6.0)
            .center_y()
            .child(icon(&rune_kit::glyphs::INFO, 14.0).color(t.text_secondary))
            .child(
                text(crate::domain::UNSUPPORTED_TEXT)
                    .font(typo::BODY.italic())
                    .color(t.text_secondary)
                    .wrap()
                    .grow(1.0)
                    .shrink(),
            )
            .child(footer(FooterTone::Bubble).ml(4.0)),
    }
}

fn with_footer(body: El, footer: El) -> El {
    col()
        .min_w(0.0)
        .gap(6.0)
        .child(body)
        .child(footer.self_end())
}

fn visual_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    body: El,
    caption: &Option<String>,
    max_w: f32,
    footer: impl Fn(FooterTone) -> El,
) -> El {
    let captioned = caption
        .as_deref()
        .is_some_and(|caption| !caption.trim().is_empty());
    let playing = s
        .media
        .video_playback
        .is_active_for(&msg.chat_id, &msg.id);
    let note = matches!(msg.kind, MessageKind::Video { ptv: true, .. });
    let max_w = msg
        .kind
        .media()
        .and_then(|media| image::natural_size(media, None))
        .map_or(max_w, |natural| {
            let (natural, min) = if matches!(msg.kind, MessageKind::Video { .. }) {
                let k = max_w / natural.0;
                ((max_w, natural.1 * k), VIDEO_MIN)
            } else {
                (natural, IMAGE_MIN)
            };
            fit_box(Some(natural), (max_w, IMAGE_MAX.1), (min.0.min(max_w), min.1)).0
        });
    if captioned || playing || note {
        let inset = if note { 0.0 } else { CAPTION_INSET };
        return with_caption(
            t,
            body,
            caption,
            &mention_labels(s, msg),
            max_w,
            inset,
            footer(FooterTone::Bubble),
        );
    }
    el().child(body).child(footer(FooterTone::OnMedia).pin(
        None,
        None,
        Some(MEDIA_FOOTER_INSET),
        Some(MEDIA_FOOTER_INSET),
    ))
}

fn with_caption(
    t: &WhatsAppTheme,
    body: El,
    caption: &Option<String>,
    mentions: &[MentionLabel],
    max_w: f32,
    inset: f32,
    footer: El,
) -> El {
    let c = col().gap(6.0).child(body);
    match caption.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(caption) => c.child(
            formatted_body_trailing(t, caption, mentions, Some(footer))
                .max_w(max_w)
                .px(inset)
                .pb(if inset > 0.0 { 3.0 } else { 0.0 }),
        ),
        None => c.child(
            footer
                .self_end()
                .mr(inset)
                .mb(if inset > 0.0 { 3.0 } else { 0.0 }),
        ),
    }
}

fn ready_path<'a>(s: &AppUiState, media: &'a MediaMeta) -> Option<&'a PathBuf> {
    match media.status {
        MediaStatus::Ready => media
            .local_path
            .as_ref()
            .filter(|p| s.runtime.bridge.is_none() || path_is_file_cached(p)),
        _ => None,
    }
}

mod audio;
mod image;
mod lightbox;
mod video;

use audio::{audio_card, document_card};
use image::{
    blurred_layer, download, download_and_play, frame, gif_badge, image_frame, load_image_full,
    natural_size, photo_layer, status_overlay, sticker_frame, toggle_playback, view_once_card,
};
use video::{gif_frame, video_frame};

pub use audio::{extension_badge, voice_recording_bar, waveform_heights};
pub use image::fit_box;
pub(crate) use image::{album_tile, displayed_dimensions, load_image_scaled};
pub use lightbox::lightbox_overlay;
pub(crate) use lightbox::{close_lightbox, step_lightbox};
