use super::*;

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
        if !crate::ui::widgets::path_is_file_cached(path) {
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
    if pending(&full)
        || pending(&fallback)
        || (s.runtime.image_cache.is_none() && crate::ui::widgets::path_is_file_cached(&lb.path))
    {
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
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(crate::ui::widgets::formatted_body(t, caption, &[]).w_full().min_w(0.0)),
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
    s.chat
        .messages
        .get(chat_id)
        .map(|list| {
            list.iter()
                .filter_map(|msg| gallery_entry(s, msg))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn lightbox_gallery_position(
    s: &AppUiState,
    lb: &LightboxState,
) -> Option<(usize, usize)> {
    let id = lb.message_id.as_ref()?;
    let entries = gallery_entries(s, &lb.chat_id);
    let index = entries
        .iter()
        .position(|(message_id, _, _)| message_id == id)?;
    Some((index + 1, entries.len()))
}

pub(crate) fn step_lightbox(s: &mut AppUiState, delta: isize) -> bool {
    let Some((chat_id, current_id)) = s.media.lightbox.state().and_then(|lb| {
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
    chat_id: &ChatId,
    path: &Path,
    copy_image: Option<Image>,
    position: Option<(usize, usize)>,
    view_once: bool,
) -> El {
    let mut footer = row().key("lightbox-footer").w_full().center_y().gap(6.0);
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
    if !view_once {
        let open_path = path.to_path_buf();
        let copy_button = Button::new("Copy image")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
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
        let save_chat_id = chat_id.clone();
        let save_source = path.to_path_buf();
        let save_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "photo".to_owned());
        let save_button = Button::new("Save as…")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                let chat_id = save_chat_id.clone();
                let source = save_source.clone();
                let options = FileDialogOptions {
                    title: "Save image".into(),
                    directory: s.settings.download_dir.clone(),
                    file_name: Some(save_name.clone()),
                    ..FileDialogOptions::default()
                }
                .filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]);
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
                            s.push_toast("Saving image…", false);
                            spawn_media_copy(source, dest);
                        }
                        Ok(None) => {}
                        Err(error) => s.push_toast(format!("Couldn't save image: {error}"), true),
                    }
                });
            })
            .build(&t.kit);
        let open_button = Button::new("Open in app")
            .variant(ButtonVariant::Ghost)
            .icon(&OPEN_EXTERNAL_ICON)
            .on_press(move |s: &mut AppUiState| open_external(s, &open_path))
            .build(&t.kit);
        footer = footer
            .child(el().key(LIGHTBOX_COPY_KEY).child(copy_button))
            .child(el().key(LIGHTBOX_SAVE_KEY).child(save_button))
            .child(el().key(LIGHTBOX_OPEN_KEY).child(open_button));
    }
    footer.on_key_preview(lightbox_key_nav)
}

pub fn lightbox_overlay(s: &AppUiState, t: &WhatsAppTheme, window: [f32; 2], layer: &mut Vec<El>) {
    let Some(lb) = s.media.lightbox.state() else {
        s.media.lightbox.set_waiting(false);
        return;
    };
    let shown_path = match &lb.fallback {
        Some(fallback) if !crate::ui::widgets::path_is_file_cached(&lb.path) => fallback.as_path(),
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
    s.media.lightbox.set_waiting(match &image {
        LightboxImage::Loading => true,
        LightboxImage::Placeholder(_) => crate::ui::widgets::path_is_file_cached(&lb.path),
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
    let copy_image = if lb.view_once {
        None
    } else {
        match &image {
            LightboxImage::Ready(image) | LightboxImage::Placeholder(image) => Some(image.clone()),
            LightboxImage::Loading | LightboxImage::Failed => None,
        }
    };
    let position = lightbox_gallery_position(s, lb);
    let body = match image {
        LightboxImage::Ready(image) | LightboxImage::Placeholder(image) => Stage::new(
            |s: &mut AppUiState| &mut s.media.lightbox.zoom,
            natural,
            el().key("lightbox-image")
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        )
        .icons(&glyphs::PLUS, &glyphs::MINUS, &glyphs::FIT)
        .labels("Zoom in", "Zoom out", "Fit", "Zoom controls")
        .build(&s.media.lightbox.zoom, &t.kit, size),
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
        .footer(lightbox_footer(
            t,
            &lb.chat_id,
            shown_path,
            copy_image,
            position,
            lb.view_once,
        ))
        .on_close(close_lightbox);
    if let Some(caption) = caption {
        dialog = dialog.child(lightbox_caption_section(t, caption, size[0]));
    }
    if let Some(subtitle) = lb.subtitle.clone() {
        dialog = dialog.description(subtitle);
    }
    dialog.build(&t.kit, layer);
}
