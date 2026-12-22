use super::*;

pub(super) fn glass_button(
    key: impl rune::IntoMemoKey,
    label: impl Into<String>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let label = label.into();
    el().key(key)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(Color::WHITE.alpha(0.14))
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::WHITE.alpha(0.22))
        .press(Color::WHITE.alpha(0.3))
        .on_press(on_press)
        .child(text(label).font(typo::CAPTION_STRONG).color(Color::WHITE))
}

pub(super) fn glass_icon_button(
    key: impl rune::IntoMemoKey,
    glyph: &'static Icon,
    label: impl Into<String>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(Color::WHITE.alpha(0.14))
        .role("button")
        .label(label.into())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::WHITE.alpha(0.22))
        .press(Color::WHITE.alpha(0.3))
        .on_press(on_press)
        .child(icon(glyph, 17.0).color(Color::WHITE))
}

pub fn status_center_view(_s: &AppUiState, t: &WhatsAppTheme) -> El {
    col()
        .key("status-center")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.chat_bg)
        .center()
        .gap(14.0)
        .padding(32.0)
        .child(
            el().size(88.0, 88.0)
                .radius(44.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(icon(&STATUS_GLYPH, 40.0).color(t.accent_ink)),
        )
        .child(text("Status updates").font(typo::DISPLAY).color(t.text))
        .child(
            text("Click on a contact to view their status updates")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .max_w(420.0),
        )
        .child(
            Button::new("Post a text or photo status")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut AppUiState| open_post_status(s))
                .build(&t.kit)
                .key("status-center-post"),
        )
}

pub fn status_viewer_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    let Some(viewer) = s.status.status_viewer.as_ref() else {
        return;
    };
    let Some(group) = s
        .status
        .statuses
        .iter()
        .find(|group| group.author == viewer.author)
    else {
        return;
    };
    let Some(item) = group.items.get(viewer.item_index) else {
        return;
    };
    let scale = cx.env().scale;
    let (win_w, win_h) = cx.window_size();
    let panel_w = (win_w - 48.0).clamp(320.0, 460.0);
    let panel_h = (win_h - 36.0).clamp(440.0, 760.0);
    let body_w = (panel_w - 36.0).max(240.0);
    let body_h = (panel_h - 260.0).clamp(200.0, 540.0);
    let now = now_ts();
    let total = group.items.len();
    let mut bars = row().key("status-progress").w_full().gap(4.0);
    for index in 0..total {
        let fraction = if index < viewer.item_index {
            1.0
        } else if index == viewer.item_index {
            s.status.status_viewer_progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut track = row()
            .grow(1.0)
            .h(3.0)
            .radius(1.5)
            .clip_rounded(1.5)
            .fill(Color::WHITE.alpha(0.28));
        if fraction > 0.0 {
            track = track.child(el().h_full().w_frac(fraction).fill(Color::WHITE));
        }
        bars = bars.child(track);
    }
    let header = row()
        .key("status-viewer-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            group.author.as_str(),
            &initials_of(&group.author_name),
            group.avatar_path.as_deref(),
            34.0,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(group.author_name.clone())
                        .font(typo::ROW_TITLE)
                        .color(Color::WHITE)
                        .truncate(),
                )
                .child(
                    text(relative_time(item.timestamp, now))
                        .font(typo::CAPTION)
                        .color(Color::WHITE.alpha(0.72)),
                ),
        );
    let header = if group.is_own {
        header
            .child(glass_button("status-viewers-open", "Viewers", |s| {
                open_current_status_viewers(s)
            }))
            .child(glass_button("status-delete", "Delete", |s| {
                delete_current_status(s)
            }))
    } else {
        let label = if group.muted { "Unmute" } else { "Mute" };
        header.child(glass_button(
            "status-mute-toggle",
            label,
            |s: &mut AppUiState| toggle_current_muted(s),
        ))
    };
    let header = header
        .child(glass_icon_button(
            "status-pause-toggle",
            if viewer.playback.is_paused() {
                &PLAY_ICON
            } else {
                &PAUSE_ICON
            },
            if viewer.playback.is_paused() {
                "Play"
            } else {
                "Pause"
            },
            |s: &mut AppUiState| toggle_viewer_pause(s),
        ))
        .child(glass_icon_button(
            "status-close",
            &glyphs::CLOSE,
            "Close status",
            |s: &mut AppUiState| close_viewer(s),
        ));

    let body = status_body(s, t, item, body_w, body_h, scale);
    let prev_button = glass_icon_button(
        "status-prev",
        &glyphs::CHEVRON_LEFT,
        "Previous status",
        |s: &mut AppUiState| viewer_prev(s),
    );
    let next_button = glass_icon_button(
        "status-next",
        &glyphs::CHEVRON_RIGHT,
        "Next status",
        |s: &mut AppUiState| viewer_next(s),
    );
    let stage = el()
        .key("status-viewer-stage")
        .w_full()
        .h(body_h)
        .child(body)
        .child(el().absolute(8.0, (body_h - 32.0) / 2.0).child(prev_button))
        .child(
            el().absolute(body_w - 40.0, (body_h - 32.0) / 2.0)
                .child(next_button),
        );

    let mut content = col()
        .key("status-viewer-content")
        .w_full()
        .gap(10.0)
        .child(bars)
        .child(header)
        .child(stage);
    if let Some(caption) = item.content.caption() {
        content = content.child(
            row()
                .key("status-caption")
                .w_full()
                .px(14.0)
                .py(9.0)
                .radius(12.0)
                .fill(Color::WHITE.alpha(0.12))
                .child(
                    text(caption.to_owned())
                        .font(typo::BODY)
                        .color(Color::WHITE)
                        .wrap()
                        .w_full(),
                ),
        );
    }
    if !group.is_own {
        let mut reactions = row().key("status-reactions").w_full().gap(6.0).center();
        for (index, emoji) in STATUS_REACTIONS.iter().enumerate() {
            let emoji_copy = emoji.to_string();
            reactions = reactions.child(
                el().key(format!("status-react-{index}"))
                    .size(34.0, 34.0)
                    .radius(17.0)
                    .center()
                    .fill(Color::WHITE.alpha(0.12))
                    .role("button")
                    .label(format!("React with {emoji}"))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(Color::WHITE.alpha(0.2))
                    .press(Color::WHITE.alpha(0.28))
                    .on_press(move |s: &mut AppUiState| {
                        react_to_current(s, &emoji_copy);
                    })
                    .child(
                        text((*emoji).to_owned())
                            .font(typo::EMOJI_LARGE)
                            .color(Color::WHITE),
                    ),
            );
        }
        let reply_input = TextInput::new(&viewer.reply_input)
            .placeholder("Reply…")
            .label("Reply to status")
            .plain()
            .width(None)
            .on_edit_opt(|s: &mut AppUiState| {
                s.status
                    .status_viewer
                    .as_mut()
                    .map(|viewer| &mut viewer.reply_input)
            })
            .on_submit(|s: &mut AppUiState, _tx| submit_status_reply(s))
            .build(&t.kit)
            .key("status-reply-input");
        let reply_row = row()
            .key("status-reply")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(el().grow(1.0).shrink().min_w(0.0).child(reply_input))
            .child(
                Button::new("Send")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| submit_status_reply(s))
                    .build(&t.kit)
                    .key("status-reply-send"),
            );
        content = content.child(reactions).child(reply_row);
    }

    let panel = col()
        .key("status-viewer-panel")
        .w(panel_w)
        .h(panel_h)
        .gap(10.0)
        .padding(18.0)
        .radius(24.0)
        .fill(Color::BLACK.alpha(0.58))
        .border(1.0, Color::WHITE.alpha(0.12))
        .shadow(8.0, 28.0, Color::BLACK.alpha(0.45))
        .focusable(true)
        .autofocus()
        .on_key_preview(viewer_key_nav)
        .child(content);
    layer.push(
        el().key("status-viewer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.86))
            .center()
            .on_background_press(|s: &mut AppUiState| close_viewer(s))
            .child(panel),
    );
}
