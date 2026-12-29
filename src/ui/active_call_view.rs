use rune::{Color, El, Icon, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ActiveCallState, CallLocalVideoState, CallMuteState, CallPhaseUi};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{
    active_call_participant_name, active_call_title, active_call_user_name, call_status_label,
    CALL_LINK_ICON, HANGUP_ICON, SCREEN_SHARE_ICON, SPEAKER_ICON, open_call_link_dialog,
};
use crate::ui::active_call_video;
use crate::ui::active_call_waiting::{sharing_banner, waiting_overlay, waiting_room_section};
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

pub(super) static PARTICIPANT_MUTED_ICON: Icon = Icon {
    name: "wa-call-participant-muted",
    view: 16.0,
    body: r#"<path d="M5.5 2.8a1.6 1.6 0 0 1 3.2 0v3.4M5.5 5.2v1.3a2.9 2.9 0 0 0 4.6 2.4M3.2 3.2l9.6 9.6M3.8 7.6a4.6 4.6 0 0 0 1.6 3.5M8 12.1v1.8M5.8 13.9h4.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub(super) static RAISED_HAND_ICON: Icon = Icon {
    name: "wa-call-raised-hand",
    view: 16.0,
    body: r#"<path d="M5.2 8.4V3.6a1 1 0 0 1 2 0v3.2V2.4a1 1 0 0 1 2 0v4.2V3.2a1 1 0 0 1 2 0v5.6l1.1-1.4a1 1 0 0 1 1.6 1.2l-1.8 4.1a3.4 3.4 0 0 1-3.1 2h-1.2a3.2 3.2 0 0 1-2.6-1.4L3 9.6a1 1 0 0 1 1.6-1.2l1.6 2.1" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static REACT_CALL_ICON: Icon = Icon {
    name: "wa-call-react",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.4"/><circle cx="5.8" cy="6.4" r="0.8" fill="currentColor"/><circle cx="10.2" cy="6.4" r="0.8" fill="currentColor"/><path d="M5.3 9.4a3 3 0 0 0 5.4 0" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

const CALL_REACTION_EMOJI: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub(super) fn call_avatar(t: &WhatsAppTheme, title: &str, size: f32) -> El {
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

fn reaction_strip(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    if s.calls.reactions.is_empty() {
        return None;
    }
    let mut list = col().key("call-reactions").w_full().gap(4.0);
    for reaction in &s.calls.reactions {
        let name = active_call_user_name(s, &reaction.participant, &reaction.name);
        list = list.child(
            row()
                .key(format!("call-reaction-{}", reaction.id))
                .w_full()
                .gap(6.0)
                .center_y()
                .padding(6.0)
                .radius(8.0)
                .fill(t.text.alpha(if t.dark { 0.08 } else { 0.05 }))
                .child(
                    text(reaction.emoji.clone())
                        .font(typo::ROW_TITLE)
                        .color(t.text),
                )
                .child(
                    text(name)
                        .font(typo::META)
                        .color(t.text_secondary)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        );
    }
    Some(list)
}

fn reaction_picker(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    if !call.is_group || !s.calls.reaction_picker.is_open() {
        return None;
    }
    let mut row = row()
        .key("call-reaction-picker")
        .w_full()
        .gap(6.0)
        .center_y()
        .justify_center();
    for emoji in CALL_REACTION_EMOJI {
        let emoji_owned = emoji.to_owned();
        row = row.child(
            Button::new(emoji)
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    s.send_call_reaction(emoji_owned.clone());
                })
                .build(&t.kit)
                .key(format!("call-reaction-{emoji}")),
        );
    }
    Some(row)
}

fn react_hand_buttons(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Vec<El> {
    if !call.is_group {
        return Vec::new();
    }
    let mut buttons = Vec::new();
    let picker_open = s.calls.reaction_picker.is_open();
    let react = IconButton::new(&REACT_CALL_ICON)
        .variant(if picker_open {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(picker_open)
        .label("React")
        .help("React")
        .on_press(|s: &mut AppUiState| s.toggle_call_reaction_picker())
        .build(&t.kit)
        .key("call-react");
    buttons.push(react);
    let hand_label = if call.hand_raised {
        "Lower hand"
    } else {
        "Raise hand"
    };
    let hand = IconButton::new(&RAISED_HAND_ICON)
        .variant(if call.hand_raised {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(call.hand_raised)
        .label(hand_label)
        .help(hand_label)
        .on_press(|s: &mut AppUiState| s.toggle_call_hand())
        .build(&t.kit)
        .key("call-hand-toggle");
    buttons.push(hand);
    buttons
}

fn screen_share_button(t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    if !call.is_group || !call.is_video || call.phase == CallPhaseUi::WaitingRoom {
        return None;
    }
    let (label, active, disabled, press) = match call.local_video_state {
        CallLocalVideoState::Screen => ("Stop sharing", true, false, Some(false)),
        CallLocalVideoState::StartingScreen { .. } => {
            ("Cancel screen sharing", true, false, Some(false))
        }
        CallLocalVideoState::StoppingScreen { .. } => {
            ("Stopping screen share", false, true, None)
        }
        CallLocalVideoState::Off | CallLocalVideoState::Camera => {
            ("Share screen (experimental)", false, false, Some(true))
        }
    };
    let mut button = IconButton::new(&SCREEN_SHARE_ICON)
        .variant(if active {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(active)
        .disabled(disabled)
        .label(label)
        .help(label);
    if let Some(start) = press {
        button = button.on_press(move |s: &mut AppUiState| {
            if start {
                s.calls_step(CallEvent::StartScreenShare);
            } else {
                s.calls_step(CallEvent::StopScreenShare);
            }
        });
    }
    Some(button.build(&t.kit).key("call-screen-share"))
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
    for button in react_hand_buttons(s, t, call) {
        controls = controls.child(button);
    }
    if let Some(screen) = screen_share_button(t, call) {
        controls = controls.child(screen);
    }
    controls.child(hangup_button(t))
}

pub(super) fn expanded_header(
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

pub(super) fn fullscreen_header(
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
        let note = if !participant.connected {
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
        if participant.muted == CallMuteState::Muted {
            line = line.child(
                icon(&PARTICIPANT_MUTED_ICON, 14.0)
                    .color(t.text_secondary)
                    .label("Muted"),
            );
        }
        if participant.hand_raised {
            line = line.child(
                icon(&RAISED_HAND_ICON, 14.0)
                    .color(t.accent)
                    .label("Hand raised"),
            );
        }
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
                    text(active_call_video::compact_status(s, call, status))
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
    if let Some(screen) = screen_share_button(t, call) {
        compact = compact.child(screen);
    }
    compact = compact.child(expand).child(hangup_button(t));
    let mut card = col().w(if call_video { 420.0 } else { 360.0 }).gap(6.0);
    if let Some(banner) = sharing_banner(t, call) {
        card = card.child(banner);
    }
    if let Some(strip) = reaction_strip(s, t) {
        card = card.child(strip);
    }
    if let Some(picker) = reaction_picker(s, t, call) {
        card = card.child(picker);
    }
    card = card.child(compact);
    layer.push(
        el().key("active-call-overlay")
            .pin(None, None, Some(24.0), Some(24.0))
            .child(card),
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
    if let Some(banner) = sharing_banner(t, call) {
        body = body.child(banner);
    }
    if call_video {
        body = body.child(active_call_video::remote_stage(s, t, call, title));
    }
    if call.is_group {
        body = body.child(participants_list(s, t, call));
    }
    if let Some(section) = waiting_room_section(s, t, call) {
        body = body.child(section);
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
    if let Some(strip) = reaction_strip(s, t) {
        body = body.child(strip);
    }
    if let Some(picker) = reaction_picker(s, t, call) {
        body = body.child(picker);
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
    if let Some(banner) = sharing_banner(t, call) {
        body = body.child(banner);
    }
    if call_video {
        body = body.child(active_call_video::fullscreen_stage(s, t, call, title));
    } else {
        body = body.child(voice_fullscreen_body(t, title, status, status_color));
    }
    if let Some(prompt) = active_call_video::upgrade_prompt(s, t, call) {
        body = body.child(prompt);
    }
    if let Some(strip) = reaction_strip(s, t) {
        body = body.child(strip);
    }
    if let Some(picker) = reaction_picker(s, t, call) {
        body = body.child(picker);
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
    if call.phase == CallPhaseUi::WaitingRoom {
        waiting_overlay(s, t, call, &title, &status, status_color, layer);
        return;
    }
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
