use rune::{Color, El, Icon, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Spinner};

use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, CameraDialogPhase};
use crate::ui::typo;

pub static CAMERA_ICON: Icon = Icon {
    name: "wa-camera",
    view: 24.0,
    body: r#"<path d="M4.5 7.5h3l1.2-2h6.6l1.2 2h3A1.5 1.5 0 0 1 21 9v8.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5V9a1.5 1.5 0 0 1 1.5-1.5Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><circle cx="12" cy="13" r="3.6" fill="none" stroke="currentColor" stroke-width="1.7"/>"#,
};

const PREVIEW_W: f32 = 400.0;
const PREVIEW_H: f32 = 300.0;

const DIALOG_KEY: &str = "camera-dialog";
const CANCEL_KEY: &str = "camera-cancel";
const TAKE_KEY: &str = "camera-take";
const RETAKE_KEY: &str = "camera-retake";
const USE_KEY: &str = "camera-use";
const RETRY_KEY: &str = "camera-retry";

fn preview_placeholder(title: &str, detail: &str) -> El {
    col()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .child(icon(&CAMERA_ICON, 34.0).color(Color::WHITE.alpha(0.65)))
        .child(
            text(title.to_owned())
                .font(typo::HEADING)
                .color(Color::WHITE.alpha(0.9)),
        )
        .child(
            text(detail.to_owned())
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.65))
                .align(rune::Align::Center),
        )
}

fn preview_stage(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut stage = el()
        .key("camera-preview")
        .size(PREVIEW_W, PREVIEW_H)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(Color::BLACK);
    match &s.camera.phase {
        CameraDialogPhase::Starting => {
            stage = stage.child(
                col()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .center()
                    .gap(10.0)
                    .child(Spinner::new().size(24.0).color(Color::WHITE).build(&t.kit))
                    .child(
                        text("Starting camera…")
                            .font(typo::UI)
                            .color(Color::WHITE.alpha(0.85)),
                    ),
            );
        }
        CameraDialogPhase::Preview | CameraDialogPhase::Capturing => {
            if let Some(image) = s.camera.preview_image.as_ref() {
                stage = stage.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), SurfaceFit::Fill),
                );
            } else {
                stage = stage.child(preview_placeholder(
                    "Camera preview",
                    "Your camera feed will appear here.",
                ));
            }
            if s.camera.phase == CameraDialogPhase::Capturing {
                stage = stage.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .center()
                        .fill(Color::BLACK.alpha(0.35))
                        .child(Spinner::new().size(26.0).color(Color::WHITE).build(&t.kit)),
                );
            }
        }
        CameraDialogPhase::Captured { path } => {
            let image = s
                .runtime
                .image_cache
                .is_some()
                .then(|| crate::ui::media::load_image_scaled(s, path, PREVIEW_W, 2.0))
                .flatten();
            if let Some(image) = image.filter(|image| image.size().is_some()) {
                stage = stage.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), SurfaceFit::Fit),
                );
            } else {
                stage = stage.child(preview_placeholder(
                    "Photo ready",
                    "Use this photo or retake it.",
                ));
            }
        }
        CameraDialogPhase::Failed { message } => {
            stage = stage.child(preview_placeholder("Camera unavailable", message));
        }
        CameraDialogPhase::Closed => {}
    }
    stage
}

fn button_el(
    t: &WhatsAppTheme,
    key: &'static str,
    label: &str,
    variant: ButtonVariant,
    disabled: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key).child(
        Button::new(label)
            .variant(variant)
            .disabled(disabled)
            .on_press(on_press)
            .build(&t.kit),
    )
}

fn footer(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let cancel = button_el(
        t,
        CANCEL_KEY,
        "Cancel",
        ButtonVariant::Ghost,
        false,
        |s: &mut AppUiState| s.close_camera_dialog(),
    );
    let mut row = row().w_full().gap(8.0).child(el().grow(1.0));
    match &s.camera.phase {
        CameraDialogPhase::Starting => {
            row = row
                .child(cancel)
                .child(button_el(
                    t,
                    TAKE_KEY,
                    "Take photo",
                    ButtonVariant::Submit,
                    true,
                    |_s: &mut AppUiState| {},
                ));
        }
        CameraDialogPhase::Preview => {
            row = row
                .child(cancel)
                .child(button_el(
                    t,
                    TAKE_KEY,
                    "Take photo",
                    ButtonVariant::Submit,
                    false,
                    |s: &mut AppUiState| {
                        s.camera_step(crate::ui::state::CameraEvent::TakePhoto);
                    },
                ));
        }
        CameraDialogPhase::Capturing => {
            row = row
                .child(cancel)
                .child(button_el(
                    t,
                    TAKE_KEY,
                    "Taking photo…",
                    ButtonVariant::Submit,
                    true,
                    |_s: &mut AppUiState| {},
                ));
        }
        CameraDialogPhase::Captured { .. } => {
            row = row
                .child(button_el(
                    t,
                    RETAKE_KEY,
                    "Retake",
                    ButtonVariant::Outline,
                    false,
                    |s: &mut AppUiState| s.retake_camera_photo(),
                ))
                .child(button_el(
                    t,
                    USE_KEY,
                    "Use photo",
                    ButtonVariant::Submit,
                    false,
                    |s: &mut AppUiState| {
                        s.use_camera_photo();
                    },
                ));
        }
        CameraDialogPhase::Failed { .. } => {
            row = row
                .child(cancel)
                .child(button_el(
                    t,
                    RETRY_KEY,
                    "Try again",
                    ButtonVariant::Outline,
                    false,
                    |s: &mut AppUiState| s.retake_camera_photo(),
                ));
        }
        CameraDialogPhase::Closed => {}
    }
    row
}

pub fn camera_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.camera.is_open() {
        return;
    }
    let body = col()
        .key("camera-body")
        .w_full()
        .gap(12.0)
        .items_center()
        .child(preview_stage(s, t))
        .child(
            text(match &s.camera.phase {
                CameraDialogPhase::Captured { .. } => "Check your photo before sending",
                CameraDialogPhase::Failed { .. } => "Check your camera and try again",
                _ => "Take a photo to send in this chat",
            })
            .font(typo::CAPTION)
            .color(t.text_secondary),
        );
    Dialog::new(DIALOG_KEY, "Camera")
        .open(true)
        .width(448.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer(s, t))
        .on_close(|s: &mut AppUiState| s.close_camera_dialog())
        .build(&t.kit, layer);
}

pub fn close_camera(s: &mut AppUiState) -> bool {
    if !s.camera.is_open() {
        return false;
    }
    s.close_camera_dialog();
    true
}
