use std::path::Path;

use rune::{
    Color, Cursor, El, FileDialogOptions, Icon, Key, KeyEvent, ScrollSpec, SurfaceFit, Tx, col, el,
    icon, row, text,
};
use rune_kit::glyphs;

use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    EXPAND_ICON, MESSAGE_TEXT, PAUSE_ICON, PLAY_ICON, SPEAKER_ICON, SPEAKER_MUTE_ICON, VIDEO_ICON,
    format_duration,
};
use crate::ui::media::{load_image_scaled, spawn_media_copy};
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{open_external, path_is_file_cached};

pub const VIDEO_LIGHTBOX_KEY: &str = "video-lightbox";
pub const VIDEO_LB_TOGGLE_KEY: &str = "video-lb-toggle";
pub const VIDEO_LB_SEEK_KEY: &str = "video-lb-seek";
pub const VIDEO_LB_MUTE_KEY: &str = "video-lb-mute";
pub const VIDEO_LB_SAVE_KEY: &str = "video-lb-save";
pub const VIDEO_LB_OPEN_KEY: &str = "video-lb-open";
pub const VIDEO_LB_CLOSE_KEY: &str = "video-lb-close";
pub const VIDEO_LB_TIME_KEY: &str = "video-lb-time";

const GLASS: Color = Color::WHITE;
const GLASS_BG: Color = Color::WHITE;

fn glass_text(
    key: &str,
    label: &str,
    glyph: Option<&'static Icon>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut button = row()
        .key(key)
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(17.0)
        .fill(GLASS_BG.alpha(0.14))
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(GLASS_BG.alpha(0.22))
        .press(GLASS_BG.alpha(0.3))
        .on_press(on_press);
    if let Some(glyph) = glyph {
        button = button.child(icon(glyph, 16.0).color(GLASS));
    }
    button.child(
        text(label.to_owned())
            .font(typo::CAPTION_STRONG)
            .color(GLASS),
    )
}

fn glass_text_tx(
    key: &str,
    label: &str,
    glyph: Option<&'static Icon>,
    on_press: impl Fn(&mut AppUiState, &mut Tx) + 'static,
) -> El {
    let mut button = row()
        .key(key)
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(17.0)
        .fill(GLASS_BG.alpha(0.14))
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(GLASS_BG.alpha(0.22))
        .press(GLASS_BG.alpha(0.3))
        .on_press(on_press);
    if let Some(glyph) = glyph {
        button = button.child(icon(glyph, 16.0).color(GLASS));
    }
    button.child(
        text(label.to_owned())
            .font(typo::CAPTION_STRONG)
            .color(GLASS),
    )
}

fn glass_icon(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .size(36.0, 36.0)
        .radius(18.0)
        .center()
        .fill(GLASS_BG.alpha(0.14))
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(GLASS_BG.alpha(0.22))
        .press(GLASS_BG.alpha(0.3))
        .on_press(on_press)
        .child(icon(glyph, 18.0).color(GLASS))
}

pub fn close_video_lightbox(s: &mut AppUiState) {
    s.close_video_lightbox();
}

pub fn video_lightbox_key_nav(s: &mut AppUiState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let mods = ev.mods;
    if mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    match &ev.key {
        Key::Escape => {
            close_video_lightbox(s);
            true
        }
        Key::Text(value) if value == " " => {
            s.toggle_video_lightbox_playback();
            true
        }
        _ => false,
    }
}

fn poster_for_lightbox(
    s: &AppUiState,
    chat_id: &crate::domain::ChatId,
    message_id: &crate::domain::MessageId,
    max_w: f32,
) -> Option<rune::Image> {
    let msg = s.message(chat_id, message_id)?;
    if msg.view_once {
        return None;
    }
    let media = msg.kind.media()?;
    if let Some(path) = media.thumbnail_path.as_ref()
        && let Some(image) = load_image_scaled(s, path, max_w, 2.0)
    {
        return Some(image);
    }
    let cache_dir = s.media.media_cache_dir.as_ref()?;
    let local = media.local_path.as_ref()?;
    let poster = crate::media::video_poster_cache_path(cache_dir, local);
    if path_is_file_cached(&poster) {
        load_image_scaled(s, &poster, max_w, 2.0)
    } else {
        None
    }
}

fn stage_status(label: &str, detail: Option<&str>, spinner: bool, t: &WhatsAppTheme) -> El {
    let mut stack = col().w_full().h_full().center().gap(10.0);
    if spinner {
        stack = stack.child(
            rune_kit::Spinner::new()
                .size(26.0)
                .color(Color::WHITE)
                .build(&t.kit),
        );
    } else {
        stack = stack.child(icon(&VIDEO_ICON, 42.0).color(Color::WHITE.alpha(0.65)));
    }
    stack = stack.child(
        text(label.to_owned())
            .font(MESSAGE_TEXT)
            .color(Color::WHITE.alpha(0.88)),
    );
    if let Some(detail) = detail.filter(|value| !value.trim().is_empty()) {
        stack = stack.child(
            text(detail.to_owned())
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.62))
                .max_w(360.0)
                .wrap(),
        );
    }
    stack
}

fn seek_slider(progress: f32) -> El {
    let progress = progress.clamp(0.0, 1.0);
    let mut track = row()
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(Color::WHITE.alpha(0.28));
    if progress > 0.0 {
        track = track.child(el().h_full().w_frac(progress).fill(Color::WHITE));
    }
    el().key(VIDEO_LB_SEEK_KEY)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(22.0)
        .center()
        .role("slider")
        .label("Seek video")
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut AppUiState, drag: &mut rune::Drag, _tx: &mut Tx| {
            if drag.w <= 0.0 || matches!(drag.phase, rune::Phase::Up) {
                return;
            }
            let fraction = (drag.x / drag.w).clamp(0.0, 1.0);
            s.seek_video(fraction);
        })
        .child(track)
}

fn save_path_label(path: &Path, is_gif: bool) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            if is_gif {
                "animation.gif".to_owned()
            } else {
                "video.mp4".to_owned()
            }
        })
}

fn save_video_button(chat_id: crate::domain::ChatId, path: &Path, is_gif: bool) -> El {
    let source = path.to_path_buf();
    let name = save_path_label(path, is_gif);
    let title = if is_gif { "Save GIF" } else { "Save video" };
    let filter_name = if is_gif { "GIF" } else { "Video" };
    glass_text_tx(VIDEO_LB_SAVE_KEY, "Save as…", None, move |s, tx| {
        if s.is_app_lock_locked() || s.is_chat_locked_hidden(&chat_id) {
            return;
        }
        let chat_id = chat_id.clone();
        let source = source.clone();
        let name = name.clone();
        let options = FileDialogOptions {
            title: title.into(),
            directory: s.settings.download_dir.clone(),
            file_name: Some(name),
            ..FileDialogOptions::default()
        }
        .filter(
            filter_name,
            if is_gif {
                &["gif"]
            } else {
                &["mp4", "m4v", "mov", "3gp", "webm", "mkv"]
            },
        );
        tx.save_file(options, move |s: &mut AppUiState, result, _tx| {
            if s.is_app_lock_locked() || s.is_chat_locked_hidden(&chat_id) {
                return;
            }
            match result {
                Ok(Some(dest)) => {
                    if dest == source {
                        s.push_toast("Choose a different file name or folder", true);
                        return;
                    }
                    s.push_toast(
                        if is_gif {
                            "Saving GIF…"
                        } else {
                            "Saving video…"
                        },
                        false,
                    );
                    spawn_media_copy(source, dest);
                }
                Ok(None) => {}
                Err(error) => s.push_toast(format!("Couldn't save video: {error}"), true),
            }
        });
    })
}

pub fn video_lightbox_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    window: [f32; 2],
    layer: &mut Vec<El>,
) {
    let Some(lightbox) = s.media.video_lightbox.state() else {
        return;
    };
    let [win_w, win_h] = window;
    let panel_w = (win_w - 88.0).clamp(320.0, 1120.0);
    let panel_h = (win_h - 56.0).clamp(260.0, 860.0);
    let caption = lightbox
        .caption
        .as_deref()
        .filter(|caption| !caption.trim().is_empty());
    let caption_h = if caption.is_some() { 72.0 } else { 0.0 };
    let stage_h = (panel_h - 176.0 - caption_h).max(160.0);
    let active = s.media.video_playback.status().filter(|status| {
        status.chat_id == lightbox.chat_id && status.message_id == lightbox.message_id
    });
    let playing = active.as_ref().is_some_and(|status| status.playing);
    let muted = active
        .as_ref()
        .map_or(lightbox.is_gif, |status| status.muted);
    let progress = active
        .as_ref()
        .map_or(0.0, |status| status.progress.clamp(0.0, 1.0));
    let elapsed = active.as_ref().map_or(0.0, |status| status.position_secs);
    let total = active
        .as_ref()
        .map(|status| status.duration_secs)
        .or_else(|| lightbox.duration_secs.map(f64::from))
        .unwrap_or(0.0);
    let loading = s.video_is_loading(&lightbox.chat_id, &lightbox.message_id);
    let error = lightbox.error.clone();
    let frame_image = if active.is_some() {
        s.media.video_playback.current_frame_image()
    } else {
        None
    };
    if let Some(image) = &frame_image {
        s.pin_image(image);
    }
    let poster = if frame_image.is_none() {
        poster_for_lightbox(
            s,
            &lightbox.chat_id,
            &lightbox.message_id,
            panel_w.max(320.0),
        )
    } else {
        None
    };

    let mut stage = el()
        .key("video-lb-stage")
        .w_full()
        .h(stage_h)
        .radius(14.0)
        .clip_rounded(14.0)
        .center()
        .fill(Color::BLACK);
    if let Some(image) = frame_image.as_ref().or(poster.as_ref()) {
        stage = stage.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        );
    }
    if frame_image.is_none() {
        if loading {
            if poster.is_none() {
                stage = stage.child(stage_status("Preparing video…", None, true, t));
            } else {
                stage = stage.child(
                    el().absolute(0.0, 0.0).w_full().h_full().center().child(
                        el().size(54.0, 54.0)
                            .radius(27.0)
                            .center()
                            .fill(Color::BLACK.alpha(0.6))
                            .child(
                                rune_kit::Spinner::new()
                                    .size(24.0)
                                    .color(Color::WHITE)
                                    .build(&t.kit),
                            ),
                    ),
                );
            }
        } else if let Some(error) = error.as_deref() {
            if poster.is_some() {
                stage = stage.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.55)),
                );
            }
            stage = stage.child(stage_status("Can't play this video", Some(error), false, t));
        } else if poster.is_none() {
            let label = if lightbox.is_gif { "GIF" } else { "Video" };
            stage = stage.child(
                col()
                    .w_full()
                    .h_full()
                    .center()
                    .gap(8.0)
                    .child(
                        icon(
                            if lightbox.is_gif {
                                &EXPAND_ICON
                            } else {
                                &VIDEO_ICON
                            },
                            40.0,
                        )
                        .color(Color::WHITE.alpha(0.65)),
                    )
                    .child(
                        text(label)
                            .font(MESSAGE_TEXT)
                            .color(Color::WHITE.alpha(0.75)),
                    ),
            );
        }
    }

    let title = lightbox.title.clone().unwrap_or_else(|| {
        if lightbox.is_gif {
            "GIF".to_owned()
        } else {
            "Video".to_owned()
        }
    });
    let mut header_info = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(
        text(title)
            .font(typo::ROW_TITLE)
            .color(Color::WHITE)
            .truncate(),
    );
    if let Some(subtitle) = lightbox.subtitle.clone() {
        header_info = header_info.child(
            text(subtitle)
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.68)),
        );
    }
    let header = row()
        .key("video-lb-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(header_info)
        .child(glass_icon(
            VIDEO_LB_CLOSE_KEY,
            &glyphs::CLOSE,
            "Close video player",
            close_video_lightbox,
        ));

    let time_label = format!(
        "{} / {}",
        format_duration(elapsed.max(0.0) as u32),
        format_duration(total.max(0.0) as u32)
    );
    let mut controls = row()
        .key("video-lb-controls")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(glass_icon(
            VIDEO_LB_TOGGLE_KEY,
            if playing { &PAUSE_ICON } else { &PLAY_ICON },
            if playing { "Pause" } else { "Play" },
            |s: &mut AppUiState| s.toggle_video_lightbox_playback(),
        ))
        .child(seek_slider(progress))
        .child(
            text(time_label)
                .key(VIDEO_LB_TIME_KEY)
                .font(typo::CAPTION_STRONG)
                .color(Color::WHITE.alpha(0.88)),
        )
        .child(glass_icon(
            VIDEO_LB_MUTE_KEY,
            if muted {
                &SPEAKER_MUTE_ICON
            } else {
                &SPEAKER_ICON
            },
            if muted { "Unmute" } else { "Mute" },
            |s: &mut AppUiState| s.toggle_video_mute(),
        ));
    if !lightbox.view_once {
        let open_path = lightbox.path.clone();
        controls = controls
            .child(save_video_button(
                lightbox.chat_id.clone(),
                &lightbox.path,
                lightbox.is_gif,
            ))
            .child(glass_text(
                VIDEO_LB_OPEN_KEY,
                "Open externally",
                None,
                move |s: &mut AppUiState| open_external(s, &open_path),
            ));
    }

    let mut panel_content = col()
        .key("video-lb-content")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(12.0)
        .child(header)
        .child(stage);
    if let Some(caption) = caption {
        panel_content = panel_content.child(
            el().key("video-lb-caption")
                .w_full()
                .max_h(caption_h)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(
                    text(caption.to_owned())
                        .font(MESSAGE_TEXT)
                        .color(Color::WHITE.alpha(0.9))
                        .wrap()
                        .w_full(),
                ),
        );
    }
    panel_content = panel_content.child(controls);

    let panel = col()
        .key("video-lb-panel")
        .w(panel_w)
        .h(panel_h)
        .padding(16.0)
        .radius(20.0)
        .fill(Color::BLACK.alpha(0.82))
        .border(1.0, Color::WHITE.alpha(0.12))
        .shadow(8.0, 28.0, Color::BLACK.alpha(0.45))
        .focusable(true)
        .autofocus()
        .on_key_preview(video_lightbox_key_nav)
        .child(panel_content);

    layer.push(
        el().key(VIDEO_LIGHTBOX_KEY)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.9))
            .center()
            .on_background_press(|s: &mut AppUiState| close_video_lightbox(s))
            .child(panel),
    );
}
