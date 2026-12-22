use rune::{Color, El, SurfaceFit, col, el, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant};

use crate::domain::{ActiveCallState, CallVideoState};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::VIDEO_CALL_ICON;
use crate::ui::state::{AppUiState, CallEvent};
use crate::ui::typo;
use crate::ui::widgets::initials_of;

pub(super) fn shows_video(call: &ActiveCallState) -> bool {
    call.is_video || call.video.shows_video()
}

pub(super) fn compact_status(call: &ActiveCallState, default: &str) -> String {
    if call.video == CallVideoState::PeerRequesting {
        "Video request".to_owned()
    } else {
        default.to_owned()
    }
}

fn peer_avatar(t: &WhatsAppTheme, title: &str, caption: &str) -> El {
    col()
        .center()
        .gap(10.0)
        .child(
            el().size(64.0, 64.0)
                .radius(32.0)
                .center()
                .fill(t.accent.alpha(if t.dark { 0.28 } else { 0.18 }))
                .child(
                    text(initials_of(title))
                        .font(typo::HEADING)
                        .color(t.accent_ink),
                ),
        )
        .child(
            text(caption.to_owned())
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.78)),
        )
}

fn self_preview(s: &AppUiState, _t: &WhatsAppTheme, call: &ActiveCallState) -> El {
    let mut preview = el()
        .key("call-video-self")
        .pin(None, Some(8.0), Some(8.0), None)
        .w(104.0)
        .h(78.0)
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
        let caption = if call.video == CallVideoState::Requesting {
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

pub(super) fn remote_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
) -> El {
    let mut stage = el()
        .key("call-video-remote")
        .w_full()
        .h(220.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .center()
        .fill(Color::BLACK);
    if call.video.peer_camera_on() {
        if let Some(image) = &s.calls.video_remote {
            stage = stage.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            );
        } else {
            stage = stage.child(peer_avatar(t, title, "Starting video…"));
        }
    } else {
        stage = stage.child(peer_avatar(t, title, "Camera off"));
    }
    if call.video.local_camera_on() {
        stage = stage.child(self_preview(s, t, call));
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

fn camera_label(action: &CameraAction) -> &'static str {
    match action {
        CameraAction::Start => "Turn on camera",
        CameraAction::Stop => "Turn camera off",
        CameraAction::Retry => "Try camera again",
        CameraAction::Waiting => "Turning on camera…",
    }
}

fn on_camera_press(s: &mut AppUiState, action: &CameraAction) {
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

pub(super) fn expanded_camera_button(
    _s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
) -> Option<El> {
    let action = camera_action(call)?;
    let waiting = matches!(action, CameraAction::Waiting);
    let variant = match action {
        CameraAction::Stop => ButtonVariant::Ghost,
        CameraAction::Start | CameraAction::Retry => ButtonVariant::Submit,
        CameraAction::Waiting => ButtonVariant::Outline,
    };
    let label = camera_label(&action);
    let enabled = !waiting;
    let mut button = Button::new(label)
        .variant(variant)
        .disabled(!enabled)
        .icon(&VIDEO_CALL_ICON);
    if enabled {
        button = button.on_press(move |s: &mut AppUiState| {
            on_camera_press(s, &action);
        });
    }
    Some(button.build(&t.kit).key("call-camera-toggle"))
}

pub(super) fn compact_camera_button(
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
    let label = camera_label(&action).trim_end_matches('…').to_owned();
    let waiting = matches!(action, CameraAction::Waiting);
    let mut button = IconButton::new(&VIDEO_CALL_ICON)
        .variant(variant)
        .pressed(active)
        .label(label.clone())
        .help(label)
        .disabled(waiting);
    if !waiting {
        button = button.on_press(move |s: &mut AppUiState| {
            on_camera_press(s, &action);
        });
    }
    Some(button.build(&t.kit).key("call-camera-toggle"))
}
