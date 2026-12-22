use rune::{Color, El, SurfaceFit, col, el, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant};

use crate::domain::{ActiveCallState, CallLocalVideoState, CallVideoState};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{VIDEO_CALL_ICON, active_call_user_name};
use crate::ui::state::{AppUiState, CallEvent};
use crate::ui::typo;
use crate::ui::widgets::initials_of;

pub(super) fn shows_video(call: &ActiveCallState) -> bool {
    call.is_video || call.video.shows_video() || call.remote_screen_share.is_some()
}

pub(super) fn compact_status(call: &ActiveCallState, default: &str) -> String {
    if let Some(sharer) = &call.remote_screen_share {
        format!("{} is sharing their screen", sharer.name)
    } else if call.video == CallVideoState::PeerRequesting {
        "Video request".to_owned()
    } else {
        default.to_owned()
    }
}

fn peer_avatar(_t: &WhatsAppTheme, title: &str, caption: &str, fullscreen: bool) -> El {
    let side = if fullscreen { 88.0 } else { 64.0 };
    col()
        .center()
        .gap(10.0)
        .child(
            el().size(side, side)
                .radius(side / 2.0)
                .center()
                .fill(Color::WHITE.alpha(0.16))
                .child(
                    text(initials_of(title))
                        .font(if fullscreen {
                            typo::DISPLAY
                        } else {
                            typo::HEADING
                        })
                        .color(Color::WHITE),
                ),
        )
        .child(
            text(caption.to_owned())
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.78)),
        )
}

fn self_preview(
    s: &AppUiState,
    call: &ActiveCallState,
    fullscreen: bool,
) -> El {
    let (width, height) = if fullscreen { (160.0, 120.0) } else { (104.0, 78.0) };
    let mut preview = el()
        .key("call-video-self")
        .pin(None, Some(8.0), Some(8.0), None)
        .w(width)
        .h(height)
        .radius(8.0)
        .clip_rounded(8.0)
        .center()
        .fill(Color::BLACK.alpha(0.72))
        .border(1.0, Color::WHITE.alpha(0.28));
    if let Some(image) = &s.calls.video_local {
        preview = preview.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else {
        let caption = if matches!(call.local_video_state, CallLocalVideoState::Screen) {
            "Screen"
        } else if call.video == CallVideoState::Requesting {
            "Waiting…"
        } else {
            "Starting…"
        };
        preview = preview.child(
            text(caption.to_owned())
                .font(typo::META)
                .color(Color::WHITE.alpha(0.85)),
        );
    }
    preview
}

fn build_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    fullscreen: bool,
) -> El {
    let mut stage = el()
        .key("call-video-remote")
        .w_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .center()
        .fill(Color::BLACK);
    if fullscreen {
        stage = stage.grow(1.0).min_h(0.0);
    } else {
        stage = stage.h(220.0);
    }
    let remote_sharer = call.remote_screen_share.as_ref().map(|sharer| {
        active_call_user_name(s, &sharer.user_id, &sharer.name)
    });
    if let Some(sharer_name) = &remote_sharer {
        if let Some(image) = &s.calls.video_remote {
            stage = stage.child(
                el().key("call-screen-remote-image")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            );
        } else {
            stage = stage.child(peer_avatar(t, title, "Starting screen…", fullscreen));
        }
        stage = stage.child(
            el().key("call-screen-remote-caption")
                .pin(None, None, Some(8.0), None)
                .px(10.0)
                .py(5.0)
                .radius(8.0)
                .fill(Color::BLACK.alpha(0.72))
                .child(
                    text(format!("{sharer_name} is sharing their screen"))
                        .key("call-screen-remote-label")
                        .font(typo::META)
                        .color(Color::WHITE),
                ),
        );
    } else if call.video.peer_camera_on() {
        if let Some(image) = &s.calls.video_remote {
            stage = stage.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            );
        } else {
            stage = stage.child(peer_avatar(t, title, "Starting video…", fullscreen));
        }
    } else {
        stage = stage.child(peer_avatar(t, title, "Camera off", fullscreen));
    }
    let local_screen = matches!(
        call.local_video_state,
        CallLocalVideoState::Screen
            | CallLocalVideoState::StartingScreen { .. }
            | CallLocalVideoState::StoppingScreen { .. }
    );
    if call.video.local_camera_on() || local_screen {
        stage = stage.child(self_preview(s, call, fullscreen));
    }
    let local_failed = matches!(call.video, CallVideoState::Failed(_));
    if local_failed {
        stage = stage.child(
            el().key("call-video-warning")
                .pin(Some(8.0), None, None, Some(8.0))
                .px(8.0)
                .py(4.0)
                .radius(8.0)
                .fill(Color::BLACK.alpha(0.66))
                .child(
                    text("Camera unavailable".to_owned())
                        .font(typo::META)
                        .color(Color::WHITE.alpha(0.88)),
                ),
        );
    }
    stage
}

pub(super) fn remote_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
) -> El {
    build_stage(s, t, call, title, false)
}

pub(super) fn fullscreen_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
) -> El {
    build_stage(s, t, call, title, true)
}

pub(super) fn upgrade_prompt(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    if call.video != CallVideoState::PeerRequesting {
        return None;
    }
    if s.calls.dismissed_video_prompt == call.video_prompt {
        return None;
    }
    let accept = Button::new("Turn on video")
        .variant(ButtonVariant::Submit)
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::AcceptCallVideo);
        })
        .build(&t.kit)
        .key("call-video-upgrade-accept");
    let dismiss = Button::new("Not now")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::DismissVideoPrompt);
        })
        .build(&t.kit)
        .key("call-video-upgrade-dismiss");
    Some(
        row()
            .key("call-video-upgrade-prompt")
            .w_full()
            .gap(8.0)
            .center_y()
            .padding(10.0)
            .radius(10.0)
            .fill(t.accent.alpha(0.12))
            .border(1.0, t.accent.alpha(0.30))
            .child(
                text("Start video?".to_owned())
                    .font(typo::CAPTION_STRONG)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(dismiss)
            .child(accept),
    )
}

#[derive(Clone, Copy)]
enum CameraAction {
    Start,
    Stop,
    Retry,
    Waiting,
}

fn camera_action(call: &ActiveCallState) -> Option<CameraAction> {
    if call.is_group {
        return None;
    }
    match call.video {
        CallVideoState::PeerRequesting => None,
        CallVideoState::Requesting => Some(CameraAction::Waiting),
        CallVideoState::On(_) => Some(CameraAction::Stop),
        CallVideoState::PeerOnly | CallVideoState::Off => Some(CameraAction::Start),
        CallVideoState::Failed(_) => Some(CameraAction::Retry),
    }
}

fn camera_label(action: CameraAction) -> &'static str {
    match action {
        CameraAction::Start => "Turn on camera",
        CameraAction::Stop => "Turn camera off",
        CameraAction::Retry => "Try camera again",
        CameraAction::Waiting => "Turning on camera…",
    }
}

fn on_camera_press(s: &mut AppUiState, action: CameraAction) {
    match action {
        CameraAction::Stop => {
            s.calls_step(CallEvent::StopCallVideo);
        }
        CameraAction::Start | CameraAction::Retry => {
            s.calls_step(CallEvent::StartCallVideo);
        }
        CameraAction::Waiting => {}
    }
}

pub(super) fn camera_icon_button(
    _s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
) -> Option<El> {
    let action = camera_action(call)?;
    let active = matches!(action, CameraAction::Stop | CameraAction::Waiting);
    let variant = if active {
        IconButtonVariant::Submit
    } else {
        IconButtonVariant::GhostMuted
    };
    let label = camera_label(action).trim_end_matches('…').to_owned();
    let waiting = matches!(action, CameraAction::Waiting);
    let mut button = IconButton::new(&VIDEO_CALL_ICON)
        .variant(variant)
        .pressed(active)
        .label(label.clone())
        .help(label)
        .disabled(waiting);
    if !waiting {
        button = button.on_press(move |s: &mut AppUiState| {
            on_camera_press(s, action);
        });
    }
    Some(button.build(&t.kit).key("call-camera-toggle"))
}
