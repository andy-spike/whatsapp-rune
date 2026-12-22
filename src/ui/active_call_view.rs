use rune::{Color, El, Icon, col, el, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, glyphs};

use crate::bridge::UiCommand;
use crate::domain::ActiveCallState;
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{
    active_call_participant_name, active_call_title, call_status_label, CALL_LINK_ICON,
    HANGUP_ICON, SPEAKER_ICON, open_call_link_dialog,
};
use crate::ui::active_call_video;
use crate::ui::state::{AppUiState, CallEvent, CallViewMode};
use crate::ui::typo;
use crate::ui::widgets::initials_of;

static EXPAND_CALL_ICON: Icon = Icon {
    name: "wa-call-fullscreen",
    view: 16.0,
    body: r#"<path d="M2 6V2h4M14 6V2h-4M2 10v4h4M14 10v4h-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static RESTORE_CALL_ICON: Icon = Icon {
    name: "wa-call-restore",
    view: 16.0,
    body: r#"<path d="M6 2v4H2M10 2v4h4M6 14v-4H2M10 14v-4h4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn call_avatar(t: &WhatsAppTheme, title: &str, size: f32) -> El {
    el().size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(t.accent.alpha(if t.dark { 0.20 } else { 0.14 }))
        .child(
            text(initials_of(title))
                .font(typo::META_STRONG)
                .color(t.accent_ink),
        )
}

fn mic_button(t: &WhatsAppTheme, call: &ActiveCallState) -> El {
    let muted = call.muted;
    let label = if muted {
        "Unmute microphone"
    } else {
        "Mute microphone"
    };
    IconButton::new(&glyphs::MIC)
        .variant(if muted {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(muted)
        .label(label)
        .help(label)
        .on_press(move |s: &mut AppUiState| {
            s.dispatch(UiCommand::SetCallMuted(!muted));
        })
        .build(&t.kit)
        .key("call-toggle-mute")
}

fn speaker_button(t: &WhatsAppTheme, call: &ActiveCallState) -> El {
    let speaker_muted = call.speaker_muted;
    let label = if speaker_muted {
        "Unmute speaker"
    } else {
        "Mute speaker"
    };
    IconButton::new(&SPEAKER_ICON)
        .variant(if speaker_muted {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(speaker_muted)
        .label(label)
        .help(label)
        .on_press(move |s: &mut AppUiState| {
            s.dispatch(UiCommand::SetCallSpeakerMuted(!speaker_muted));
        })
        .build(&t.kit)
        .key("call-toggle-speaker")
}

fn hangup_button(t: &WhatsAppTheme) -> El {
    IconButton::new(&HANGUP_ICON)
        .variant(IconButtonVariant::Danger)
        .label("Hang up")
        .help("Hang up")
        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::HangUpCall))
        .build(&t.kit)
        .key("call-hangup")
}

fn controls_row(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> El {
    let mut controls = row()
        .key("active-call-controls")
        .w_full()
        .gap(10.0)
        .center_y()
        .justify_center()
        .child(mic_button(t, call))
        .child(speaker_button(t, call));
    if let Some(camera) = active_call_video::camera_icon_button(s, t, call) {
        controls = controls.child(camera);
    }
    controls.child(hangup_button(t))
}

fn expanded_header(
    t: &WhatsAppTheme,
    title: &str,
    status: &str,
    status_color: Color,
) -> El {
    let expand = IconButton::new(&EXPAND_CALL_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Expand call")
        .help("Expand call")
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::SetViewMode(CallViewMode::Fullscreen));
        })
        .build(&t.kit)
        .key("call-expand");
    let minimize = IconButton::new(&glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .label("Minimize call")
        .help("Minimize call")
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::ToggleExpanded);
        })
        .build(&t.kit)
        .key("call-toggle-expand");
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(call_avatar(t, title, 34.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title.to_owned())
                        .key("active-call-title")
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(status.to_owned())
                        .key("call-status")
                        .font(typo::CAPTION)
                        .color(status_color)
                        .truncate(),
                ),
        )
        .child(expand)
        .child(minimize)
}

fn fullscreen_header(
    t: &WhatsAppTheme,
    title: &str,
    status: &str,
    status_color: Color,
) -> El {
    let restore = IconButton::new(&RESTORE_CALL_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Restore call")
        .help("Restore call (Esc)")
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::SetViewMode(CallViewMode::Expanded));
        })
        .build(&t.kit)
        .key("call-restore");
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(call_avatar(t, title, 40.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title.to_owned())
                        .key("active-call-title")
                        .font(typo::HEADING)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(status.to_owned())
                        .key("call-status")
                        .font(typo::CAPTION)
                        .color(status_color)
                        .truncate(),
                ),
        )
        .child(restore)
}

fn participants_list(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> El {
    let mut list = col()
        .key("call-participants")
        .w_full()
        .gap(4.0)
        .padding(8.0)
        .radius(10.0)
        .fill(t.text.alpha(if t.dark { 0.04 } else { 0.03 }));
    if call.participants.is_empty() {
        list = list.child(
            text("Waiting for participants…")
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
        return list;
    }
    for participant in &call.participants {
        let name = active_call_participant_name(s, participant);
        let note = if participant.muted {
            "Muted"
        } else if !participant.connected {
            "Connecting"
        } else {
            ""
        };
        let mut line = row()
            .key(format!("call-participant-{}", participant.user_id))
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                el().size(8.0, 8.0).radius(4.0).fill(if participant.connected {
                    t.accent
                } else {
                    t.text_secondary.alpha(0.5)
                }),
            )
            .child(
                text(name)
                    .font(typo::UI)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
        if !note.is_empty() {
            line = line.child(
                text(note.to_owned())
                    .font(typo::META)
                    .color(t.text_secondary),
            );
        }
        list = list.child(line);
    }
    list
}

fn compact_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    status: &str,
    status_color: Color,
    layer: &mut Vec<El>,
) {
    let call_video = active_call_video::shows_video(call);
    let expand = IconButton::new(&glyphs::CHEVRON_UP)
        .variant(IconButtonVariant::GhostMuted)
        .label("Expand call")
        .help("Expand call")
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::ToggleExpanded);
        })
        .build(&t.kit)
        .key("call-toggle-expand");
    let mut compact = row()
        .key("active-call-compact")
        .w(if call_video { 400.0 } else { 360.0 })
        .padding(10.0)
        .radius(16.0)
        .gap(8.0)
        .center_y()
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .shadow(8.0, 28.0, rune::Color::BLACK.alpha(0.32))
        .child(call_avatar(t, title, 34.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(title.to_owned())
                        .key("active-call-title")
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(active_call_video::compact_status(call, status))
                        .key("call-status")
                        .font(typo::CAPTION)
                        .color(status_color)
                        .truncate(),
                ),
        )
        .child(mic_button(t, call))
        .child(speaker_button(t, call));
    if let Some(camera) = active_call_video::camera_icon_button(s, t, call) {
        compact = compact.child(camera);
    }
    compact = compact.child(expand).child(hangup_button(t));
    layer.push(
        el().key("active-call-overlay")
            .pin(None, None, Some(24.0), Some(24.0))
            .child(compact),
    );
}

fn expanded_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    status: &str,
    status_color: Color,
    layer: &mut Vec<El>,
) {
    let call_video = active_call_video::shows_video(call);
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(expanded_header(t, title, status, status_color));
    if call_video {
        body = body.child(active_call_video::remote_stage(s, t, call, title));
    }
    if call.is_group {
        body = body.child(participants_list(s, t, call));
    }
    if let Some(url) = &call.call_link_url {
        body = body.child(
            text(url.clone())
                .key("active-call-link-url")
                .font(typo::CAPTION)
                .color(t.link)
                .truncate(),
        );
    }
    if let Some(prompt) = active_call_video::upgrade_prompt(s, t, call) {
        body = body.child(prompt);
    }
    body = body.child(controls_row(s, t, call));
    if call.is_group {
        body = body.child(
            row().w_full().child(
                Button::new("Create / Join call link")
                    .variant(ButtonVariant::Ghost)
                    .icon(&CALL_LINK_ICON)
                    .on_press(open_call_link_dialog)
                    .build(&t.kit)
                    .key("active-call-link"),
            ),
        );
    }
    layer.push(
        el().key("active-call-overlay")
            .pin(None, None, Some(24.0), Some(24.0))
            .child(
                col()
                    .key("active-call-expanded")
                    .w(if call_video { 420.0 } else { 360.0 })
                    .padding(14.0)
                    .radius(16.0)
                    .gap(10.0)
                    .fill(t.tok.card)
                    .border(1.0, t.separator)
                    .shadow(8.0, 28.0, Color::BLACK.alpha(0.32))
                    .child(body),
            ),
    );
}

fn voice_fullscreen_body(t: &WhatsAppTheme, title: &str, status: &str, status_color: Color) -> El {
    col()
        .key("active-call-voice-stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(14.0)
        .child(call_avatar(t, title, 112.0))
        .child(
            text(title.to_owned())
                .font(typo::DISPLAY)
                .color(t.text)
                .align(rune::Align::Center),
        )
        .child(
            text(status.to_owned())
                .font(typo::UI)
                .color(status_color)
                .align(rune::Align::Center),
        )
}

fn fullscreen_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    status: &str,
    status_color: Color,
    layer: &mut Vec<El>,
) {
    let call_video = active_call_video::shows_video(call);
    let mut body = col()
        .key("active-call-fullscreen")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(10.0)
        .fill(t.chat_bg)
        .child(fullscreen_header(t, title, status, status_color));
    if call_video {
        body = body.child(active_call_video::fullscreen_stage(s, t, call, title));
    } else {
        body = body.child(voice_fullscreen_body(t, title, status, status_color));
    }
    if let Some(prompt) = active_call_video::upgrade_prompt(s, t, call) {
        body = body.child(prompt);
    }
    body = body.child(controls_row(s, t, call));
    layer.push(
        el().key("active-call-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .w_full()
            .h_full()
            .child(body),
    );
}

pub fn active_call_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(call) = s.calls.active.call() else {
        return;
    };
    let title = active_call_title(s, call);
    let status = call_status_label(call, s.calls.active.elapsed_secs());
    let status_color = if call.phase == crate::domain::CallPhaseUi::Connected {
        t.accent
    } else {
        t.text_secondary
    };
    match s.calls.active.view_mode() {
        CallViewMode::Compact => {
            compact_overlay(s, t, call, &title, &status, status_color, layer);
        }
        CallViewMode::Expanded => {
            expanded_overlay(s, t, call, &title, &status, status_color, layer);
        }
        CallViewMode::Fullscreen => {
            fullscreen_overlay(s, t, call, &title, &status, status_color, layer);
        }
    }
}
