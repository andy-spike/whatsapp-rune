use rune::{El, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{CallLocalVideoState, DatabaseBackupInfo};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{HANGUP_ICON, VOICE_CALL_ICON};
use crate::ui::format::{format_duration, format_file_size};
use crate::ui::state::{
    AppLockSetupAction, AppLockSetupPhase, AppLockState, AppUiState, CallEvent, ConfirmPhase,
};
use crate::ui::typo;

const PASSWORD_KEY: &str = "app-lock-password";

pub fn lock_screen_view(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    if matches!(s.app_lock.state, AppLockState::Unknown) {
        let Some(message) = &s.app_lock.settings_error else {
            return col()
                .key("app-lock-root")
                .w_full()
                .h_full()
                .fill(t.chat_bg);
        };
        let title = if s.runtime.bridge.is_none() {
            "Couldn't open message database"
        } else {
            "Couldn't load settings"
        };
        let available_backup = if s.runtime.bridge.is_none() {
            s.app_lock.startup_backup.as_ref()
        } else {
            None
        };
        let card_width = if available_backup.is_some() {
            420.0
        } else {
            380.0
        };
        let mut card = col()
            .key("app-lock-card")
            .w(card_width)
            .gap(12.0)
            .padding(28.0)
            .radius(16.0)
            .fill(t.sidebar)
            .border(1.0, t.separator)
            .shadow(12.0, 40.0, t.tok.shadow_soft)
            .items_center()
            .child(icon(&glyphs::WARNING, 28.0).color(t.danger))
            .child(
                text(title)
                    .key("app-lock-settings-error-title")
                    .font(typo::TITLE)
                    .color(t.text),
            )
            .child(
                text(message.clone())
                    .key("app-lock-settings-error")
                    .role("alert")
                    .label(message.clone())
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .align(rune::Align::Center)
                    .wrap()
                    .w_full(),
            );
        if let Some(backup) = available_backup {
            if s.app_lock.confirm_restore_backup.is_open() {
                card = card.child(restore_backup_confirm_panel(backup, t));
            } else {
                card = card.child(
                    row()
                        .gap(8.0)
                        .justify_center()
                        .child(
                            Button::new("Retry")
                                .variant(ButtonVariant::Submit)
                                .on_press(|s: &mut AppUiState| {
                                    s.app_lock.settings_error = None;
                                    s.app_lock.confirm_restore_backup = ConfirmPhase::Closed;
                                    crate::app::retry_startup(s);
                                })
                                .build(k)
                                .key("app-lock-retry"),
                        )
                        .child(
                            Button::new("Restore latest backup")
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppUiState| {
                                    s.app_lock.confirm_restore_backup = ConfirmPhase::Confirming;
                                })
                                .build(k)
                                .key("app-lock-restore-latest"),
                        ),
                );
            }
        } else {
            card = card.child(
                Button::new("Retry")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| {
                        s.app_lock.settings_error = None;
                        if s.runtime.bridge.is_none() {
                            crate::app::retry_startup(s);
                        } else {
                            s.dispatch(UiCommand::ReloadSettings);
                        }
                    })
                    .build(k)
                    .key("app-lock-retry"),
            );
        }
        return col()
            .key("app-lock-root")
            .w_full()
            .h_full()
            .fill(t.chat_bg)
            .padding(24.0)
            .center()
            .child(card);
    }
    if matches!(
        s.app_lock.state,
        AppLockState::LoggingOut | AppLockState::LoggingOutFromLocked
    ) {
        let title = if matches!(s.app_lock.state, AppLockState::LoggingOutFromLocked)
            || s.app_lock_configured()
        {
            "App locked"
        } else {
            "WhatsApp"
        };
        return col()
            .key("app-lock-root")
            .w_full()
            .h_full()
            .fill(t.chat_bg)
            .padding(24.0)
            .center()
            .child(
                col()
                    .key("app-lock-card")
                    .w(380.0)
                    .gap(14.0)
                    .padding(28.0)
                    .radius(16.0)
                    .fill(t.sidebar)
                    .border(1.0, t.separator)
                    .shadow(12.0, 40.0, t.tok.shadow_soft)
                    .items_center()
                    .child(icon(&glyphs::LOCK, 30.0).color(t.accent))
                    .child(
                        text(title)
                            .key("app-lock-title")
                            .font(typo::TITLE)
                            .color(t.text),
                    )
                    .child(
                        text("Logging out…")
                            .key("app-lock-logging-out")
                            .role("status")
                            .label("Logging out")
                            .font(typo::UI)
                            .color(t.text_secondary),
                    ),
            );
    }
    let unlocking = matches!(s.app_lock.state, AppLockState::Unlocking);
    let lockout = s.app_lock_lockout_remaining();
    let mut card = col()
        .key("app-lock-card")
        .w(380.0)
        .gap(14.0)
        .padding(28.0)
        .radius(16.0)
        .fill(t.sidebar)
        .border(1.0, t.separator)
        .shadow(12.0, 40.0, t.tok.shadow_soft)
        .items_center()
        .child(icon(&glyphs::LOCK, 30.0).color(t.accent))
        .child(
            text("App locked")
                .key("app-lock-title")
                .font(typo::TITLE)
                .color(t.text),
        );
    if s.app_lock.forgot_confirm.is_open() {
        card = card.child(forgot_confirm_panel(t));
    } else {
        card = card.child(
            text("Enter your password to use WhatsApp on this computer")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .w_full(),
        );
        let input = TextInput::new(&s.app_lock.input)
            .placeholder("Password")
            .label("Password")
            .text_style(typo::BODY)
            .width(None)
            .on_edit(|s: &mut AppUiState| &mut s.app_lock.input)
            .on_submit(|s: &mut AppUiState, _tx| s.app_lock_submit())
            .build(k)
            .key(PASSWORD_KEY);
        card = card.child(
            el().key("app-lock-password-wrap")
                .role("group")
                .label("Password")
                .w_full()
                .child(input),
        );
        if let Some(error) = &s.app_lock.error {
            card = card.child(
                text(error.clone())
                    .key("app-lock-error")
                    .role("alert")
                    .label(error.clone())
                    .font(typo::CAPTION)
                    .color(t.danger)
                    .align(rune::Align::Center)
                    .wrap()
                    .w_full(),
            );
        }
        if lockout > 0 {
            card = card.child(
                text(format!(
                    "Too many attempts. Try again in {} seconds.",
                    lockout
                ))
                .key("app-lock-lockout")
                .role("status")
                .label(format!(
                    "Too many attempts. Try again in {} seconds.",
                    lockout
                ))
                .font(typo::CAPTION)
                .color(t.danger)
                .align(rune::Align::Center)
                .wrap()
                .w_full(),
            );
        }
        let unlock_label = if unlocking { "Unlocking…" } else { "Unlock" };
        let can_unlock = !unlocking && lockout == 0 && !s.app_lock.input.text.is_empty();
        card = card
            .child(
                Button::new(unlock_label)
                    .variant(ButtonVariant::Submit)
                    .disabled(!can_unlock)
                    .on_press(|s: &mut AppUiState| s.app_lock_submit())
                    .build(k)
                    .key("app-lock-unlock"),
            )
            .child(
                Button::new("Forgot password?")
                    .variant(ButtonVariant::Ghost)
                    .disabled(unlocking)
                    .on_press(|s: &mut AppUiState| {
                        let _ = s.app_lock_step(crate::ui::state::AppLockEvent::RequestForgot);
                    })
                    .build(k)
                    .key("app-lock-forgot"),
            );
    }

    let root = col()
        .key("app-lock-root")
        .w_full()
        .h_full()
        .fill(t.chat_bg)
        .padding(24.0)
        .gap(16.0)
        .center()
        .on_mount(|s: &mut AppUiState, tx: &mut rune::Tx| {
            if matches!(s.app_lock.state, AppLockState::Locked | AppLockState::Unlocking)
                && !s.app_lock.forgot_confirm.is_open()
            {
                tx.focus(PASSWORD_KEY, true);
            }
        })
        .child(card);
    root.child(lock_call_card(s, t))
}

fn restore_backup_confirm_panel(backup: &DatabaseBackupInfo, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let details = format!(
        "{} ({})\nThe current database file will be moved aside before restoring.",
        backup.file_name,
        format_file_size(backup.size_bytes),
    );
    col()
        .key("app-lock-restore-confirm-panel")
        .role("alertdialog")
        .label("Confirm restore backup")
        .w_full()
        .gap(12.0)
        .padding(12.0)
        .radius(12.0)
        .fill(t.danger.alpha(if t.dark { 0.12 } else { 0.07 }))
        .border(1.0, t.danger.alpha(0.35))
        .child(
            text("Restore latest backup?")
                .font(typo::BODY_STRONG)
                .color(t.text)
                .wrap()
                .w_full(),
        )
        .child(
            text(details)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(el().grow(1.0))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| {
                            s.app_lock.confirm_restore_backup = ConfirmPhase::Closed;
                        })
                        .build(k)
                        .key("app-lock-restore-cancel"),
                )
                .child(
                    Button::new("Restore backup")
                        .variant(ButtonVariant::Danger)
                        .on_press(crate::app::restore_latest_backup)
                        .build(k)
                        .key("app-lock-restore-confirm"),
                ),
        )
}

fn forgot_confirm_panel(t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    col()
        .key("app-lock-forgot-panel")
        .role("alertdialog")
        .label("Confirm log out")
        .w_full()
        .gap(12.0)
        .padding(12.0)
        .radius(12.0)
        .fill(t.danger.alpha(if t.dark { 0.12 } else { 0.07 }))
        .border(1.0, t.danger.alpha(0.35))
        .child(
            text("Log out and erase local data?")
                .font(typo::BODY_STRONG)
                .color(t.text)
                .wrap()
                .w_full(),
        )
        .child(
            text(
                "There is no other way to unlock the app without your password. \
                 Logging out removes all chats, media and settings stored on this computer. \
                 Your phone keeps everything.",
            )
            .font(typo::CAPTION)
            .color(t.text_secondary)
            .wrap()
            .w_full(),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(el().grow(1.0))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| {
                            let _ = s
                                .app_lock_step(crate::ui::state::AppLockEvent::CancelForgot);
                        })
                        .build(k)
                        .key("app-lock-forgot-cancel"),
                )
                .child(
                    Button::new("Log out and erase")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut AppUiState| s.app_lock_forgot_logout())
                        .build(k)
                        .key("app-lock-forgot-confirm"),
                ),
        )
}

fn lock_call_card(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    if s.calls.incoming.alert().is_some() {
        return col()
            .key("app-lock-incoming-call")
            .w(380.0)
            .gap(12.0)
            .padding(16.0)
            .radius(14.0)
            .fill(t.sidebar)
            .border(1.0, t.separator)
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(icon(&VOICE_CALL_ICON, 18.0).color(t.accent))
                    .child(
                        text("Incoming call")
                            .font(typo::BODY_STRONG)
                            .color(t.text),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .justify_center()
                    .child(
                        Button::new("Decline")
                            .variant(ButtonVariant::Danger)
                            .on_press(|s: &mut AppUiState| s.decline_incoming_call())
                            .build(k)
                            .key("app-lock-decline-call"),
                    )
                    .child(
                        Button::new("Answer")
                            .variant(ButtonVariant::Submit)
                            .on_press(|s: &mut AppUiState| {
                                s.calls_step(CallEvent::AcceptIncoming);
                            })
                            .build(k)
                            .key("app-lock-answer-call"),
                    ),
            );
    }
    let Some(call) = s.calls.active.call() else {
        return el();
    };
    let muted = call.muted;
    let mute = IconButton::new(&glyphs::MIC)
        .variant(if muted {
            IconButtonVariant::Submit
        } else {
            IconButtonVariant::GhostMuted
        })
        .pressed(muted)
        .label(if muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        })
        .help(if muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        })
        .on_press(move |s: &mut AppUiState| {
            s.dispatch(UiCommand::SetCallMuted(!muted));
        })
        .build(k)
        .key("app-lock-call-mute");
    let hangup = IconButton::new(&HANGUP_ICON)
        .variant(IconButtonVariant::Danger)
        .label("Hang up")
        .help("Hang up")
        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::HangUpCall))
        .build(k)
        .key("app-lock-call-hangup");
    let mut card = col()
        .key("app-lock-active-call")
        .w(380.0)
        .gap(12.0)
        .padding(16.0)
        .radius(14.0)
        .fill(t.sidebar)
        .border(1.0, t.separator)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(icon(&VOICE_CALL_ICON, 18.0).color(t.accent))
                .child(
                    text("Call in progress")
                        .font(typo::BODY_STRONG)
                        .color(t.text)
                        .grow(1.0),
                )
                .child(
                    text(format_duration(
                        s.calls.active.elapsed_secs().min(u32::MAX as u64) as u32,
                    ))
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
                ),
        );
    if call.local_video_state.is_sharing_screen() {
        card = card.child(
            row()
                .key("app-lock-screen-share")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("You're sharing your screen")
                        .font(typo::BODY_STRONG)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    Button::new("Stop sharing")
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppUiState| {
                            s.calls_step(CallEvent::StopAllLocalVideo);
                        })
                        .build(k)
                        .key("app-lock-stop-sharing"),
                ),
        );
    } else if !call.local_video_state.is_transitioning()
        && (call.local_video_state == CallLocalVideoState::Camera || call.video.local_camera_on())
    {
        card = card.child(
            row()
                .key("app-lock-camera-on")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Your camera is on")
                        .font(typo::BODY_STRONG)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    Button::new("Turn off camera")
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppUiState| {
                            s.calls_step(CallEvent::StopAllLocalVideo);
                        })
                        .build(k)
                        .key("app-lock-stop-camera"),
                ),
        );
    }
    card.child(row().w_full().gap(10.0).justify_center().child(mute).child(hangup))
}

pub fn password_setup_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let phase = s.app_lock.setup.phase;
    if !phase.is_open() {
        return;
    }
    let action = phase.action().unwrap_or(AppLockSetupAction::Set);
    let title = match action {
        AppLockSetupAction::Set => "Set app lock password",
        AppLockSetupAction::Change => "Change app lock password",
        AppLockSetupAction::Disable => "Turn off app lock",
    };
    let k = &t.kit;
    let mut body = col().key("app-lock-setup-body").w_full().gap(10.0);
    let busy = phase.is_busy();
    match phase {
        AppLockSetupPhase::EnterCurrent { action } => {
            let detail = if action.is_disable() {
                "Enter your current password to turn off app lock."
            } else {
                "Enter your current password to change it."
            };
            body = body.child(
                text(detail)
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
            );
            let input = TextInput::new(&s.app_lock.setup.current)
                .placeholder("Current password")
                .label("Current password")
                .text_style(typo::UI)
                .width(None)
                .on_edit(|s: &mut AppUiState| &mut s.app_lock.setup.current)
                .on_submit(|s: &mut AppUiState, _tx| s.app_lock_setup_submit())
                .build(k);
            body = body.child(
                el().key("app-lock-current")
                    .role("group")
                    .label("Current password")
                    .w_full()
                    .child(input),
            );
        }
        AppLockSetupPhase::VerifyingCurrent { .. } => {
            body = body.child(
                text("Checking password…")
                    .font(typo::UI)
                    .color(t.text_secondary),
            );
        }
        AppLockSetupPhase::EnterNew { action } => {
            let detail = if action.is_disable() {
                ""
            } else {
                "Choose a password with at least 6 characters and enter it twice."
            };
            if !detail.is_empty() {
                body = body.child(
                    text(detail)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                );
            }
            let next_input = TextInput::new(&s.app_lock.setup.next)
                .placeholder("New password")
                .label("New password")
                .text_style(typo::UI)
                .width(None)
                .on_edit(|s: &mut AppUiState| &mut s.app_lock.setup.next)
                .build(k);
            let confirm_input = TextInput::new(&s.app_lock.setup.confirm)
                .placeholder("Confirm new password")
                .label("Confirm new password")
                .text_style(typo::UI)
                .width(None)
                .on_edit(|s: &mut AppUiState| &mut s.app_lock.setup.confirm)
                .on_submit(|s: &mut AppUiState, _tx| s.app_lock_setup_submit())
                .build(k);
            body = body
                .child(
                    el().key("app-lock-setup-next")
                        .role("group")
                        .label("New password")
                        .w_full()
                        .child(next_input),
                )
                .child(
                    el().key("app-lock-setup-confirm")
                        .role("group")
                        .label("Confirm new password")
                        .w_full()
                        .child(confirm_input),
                );
        }
        AppLockSetupPhase::Hashing { .. } => {
            body = body.child(
                text("Saving password…")
                    .font(typo::UI)
                    .color(t.text_secondary),
            );
        }
        AppLockSetupPhase::Idle => {}
    }
    if let Some(error) = &s.app_lock.setup.error {
        body = body.child(
            text(error.clone())
                .key("app-lock-setup-error")
                .role("alert")
                .label(error.clone())
                .font(typo::CAPTION)
                .color(t.danger),
        );
    }
    let lockout = s.app_lock_lockout_remaining();
    if lockout > 0
        && matches!(phase, AppLockSetupPhase::EnterCurrent { .. })
    {
        body = body.child(
            text(format!(
                "Too many attempts. Try again in {lockout} seconds."
            ))
            .key("app-lock-setup-lockout")
            .role("status")
            .label(format!(
                "Too many attempts. Try again in {lockout} seconds."
            ))
            .font(typo::CAPTION)
            .color(t.danger),
        );
    }
    let submit_label = match action {
        AppLockSetupAction::Disable => "Turn off app lock",
        AppLockSetupAction::Set | AppLockSetupAction::Change => "Save password",
    };
    let submit_variant = if action.is_disable() {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Submit
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.app_lock_setup_close())
                .build(k)
                .key("app-lock-setup-cancel"),
        )
        .child(
            Button::new(submit_label)
                .variant(submit_variant)
                .disabled(
                    busy
                        || (lockout > 0
                            && matches!(phase, AppLockSetupPhase::EnterCurrent { .. })),
                )
                .on_press(|s: &mut AppUiState| s.app_lock_setup_submit())
                .build(k)
                .key("app-lock-setup-save"),
        );
    Dialog::new("app-lock-setup", title)
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.app_lock_setup_close())
        .build(k, layer);
}

