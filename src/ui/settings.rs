//! Application Settings modal dialog (owned by Wave 2C).
//!
//! Appearance, notifications, desktop behaviour and the linked session. Every change is
//! applied locally at once and sent to the worker as `UiCommand::UpdateSettings`.

use std::cell::Cell;

use rune::{El, TextStyle, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, SegmentedControl, Switch};

use crate::bridge::UiCommand;
use crate::domain::{AppSettings, ConnectionState, ThemePreference};
use crate::theme::WhatsAppTheme;
use crate::ui::sidebar::connection_label;
use crate::ui::state::AppUiState;

const THEMES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

const HEADING: TextStyle = TextStyle::new(12.0, 600.0);
const BODY: TextStyle = TextStyle::new(13.0, 400.0);
const NOTE: TextStyle = TextStyle::new(12.0, 400.0);

thread_local! {
    // The "are you sure?" step of Log out. `AppUiState` has no field for it and this module may
    // not add one; Rune views and handlers all run on the UI thread, so a thread-local is safe.
    // Cleared whenever the dialog is closed.
    static CONFIRM_LOGOUT: Cell<bool> = const { Cell::new(false) };
}

fn confirming() -> bool {
    CONFIRM_LOGOUT.with(Cell::get)
}

fn set_confirming(on: bool) {
    CONFIRM_LOGOUT.with(|c| c.set(on));
}

/// Applies `f` to the settings and sends the result to the worker.
pub fn update_settings(s: &mut AppUiState, f: impl FnOnce(&mut AppSettings)) {
    f(&mut s.settings);
    let settings = s.settings.clone();
    s.dispatch(UiCommand::UpdateSettings(settings));
}

pub(crate) fn close(s: &mut AppUiState) {
    set_confirming(false);
    s.settings_open = false;
}

fn logout(s: &mut AppUiState) {
    set_confirming(false);
    s.settings_open = false;
    s.dispatch(UiCommand::Logout);
}

pub fn settings_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.settings_open {
        set_confirming(false);
        return;
    }
    let content = col()
        .key("settings-content")
        .w_full()
        .gap(22.0)
        .pb(4.0)
        .child(appearance(s, t))
        .child(notifications(s, t))
        .child(desktop(s, t))
        .child(account(s, t));

    Dialog::new("settings", "Settings")
        .open(true)
        .width(460.0)
        .height(600.0)
        .body_padded(true)
        .body_scrollable(true)
        .child(content)
        .on_close(close)
        .build(&t.kit, layer);
}

fn section(t: &WhatsAppTheme, key: &str, title: &str) -> El {
    col().key(key).w_full().gap(10.0).child(
        text(title.to_uppercase())
            .font(HEADING.tracking(0.4))
            .color(t.text_secondary),
    )
}

/// A settings line: label (and optional description) on the left, the switch on the right.
/// The switch keeps `label` as its accessible name; `key/control` is the track.
pub(crate) fn setting_row(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    description: Option<&str>,
    switch: Switch,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .a11y_hidden()
        .child(
            text(label.to_owned())
                .font(BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    if let Some(d) = description {
        copy = copy.child(
            text(d.to_owned())
                .font(NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    row()
        .key(key)
        .w_full()
        .gap(16.0)
        .center_y()
        .child(copy)
        .child(switch.label(label).hide_label().build(&t.kit))
}

fn appearance(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let labels: Vec<&str> = THEMES.iter().map(|(_, l)| *l).collect();
    let selected = THEMES.iter().position(|(p, _)| *p == s.settings.theme);
    section(t, "settings-appearance", "Appearance")
        .child(text("Theme").font(BODY).color(t.text))
        .child(
            el().key("theme-picker").child(
                SegmentedControl::new(&labels, selected)
                    .label("Theme")
                    .on_pick(|s: &mut AppUiState, i: usize, _tx| {
                        if let Some((pref, _)) = THEMES.get(i)
                            && s.settings.theme != *pref
                        {
                            update_settings(s, |st| st.theme = *pref);
                        }
                    })
                    .build(&t.kit),
            ),
        )
}

fn notifications(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let on = s.settings.notifications_enabled;
    section(t, "settings-notifications", "Notifications")
        .child(setting_row(
            t,
            "set-notifications",
            "Desktop notifications",
            Some("Show a notification when a new message arrives"),
            Switch::new(on).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.notifications_enabled = !st.notifications_enabled)
            }),
        ))
        .child(setting_row(
            t,
            "set-preview",
            "Show message preview",
            Some("Include the message text in notifications"),
            Switch::new(on && s.settings.notification_preview)
                .disabled(!on)
                .on_toggle(|s: &mut AppUiState| {
                    if s.settings.notifications_enabled {
                        update_settings(s, |st| {
                            st.notification_preview = !st.notification_preview;
                        });
                    }
                }),
        ))
}

fn desktop(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let folder = s
        .settings
        .download_dir
        .as_ref()
        .map_or_else(|| "Downloads".to_owned(), |p| p.display().to_string());
    section(t, "settings-desktop", "Desktop")
        .child(setting_row(
            t,
            "set-tray",
            "Keep running in system tray when window closes",
            Some("Keep receiving messages and notifications in the background"),
            Switch::new(s.settings.keep_running_in_tray).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.keep_running_in_tray = !st.keep_running_in_tray)
            }),
        ))
        .child(setting_row(
            t,
            "set-autodl",
            "Auto-download images",
            Some("Download photos as soon as they arrive"),
            Switch::new(s.settings.auto_download_images).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.auto_download_images = !st.auto_download_images)
            }),
        ))
        .child(
            row()
                .key("settings-download-dir")
                .w_full()
                .gap(8.0)
                .child(text("Saved files go to").font(NOTE).color(t.text_secondary))
                .child(
                    text(folder)
                        .font(NOTE)
                        .color(t.text)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                ),
        )
}

fn account(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let (label, dot) = connection_label(&s.connection, t);
    let mut status = row()
        .key("settings-connection")
        .role("status")
        .label(format!("Connection: {label}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
        .child(text(label).font(BODY).color(t.text));
    if let ConnectionState::Disconnected { reason } = &s.connection
        && !reason.is_empty()
    {
        status = status.child(
            text(reason.clone())
                .font(NOTE)
                .color(t.text_secondary)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }

    let mut card = section(t, "settings-account", "Account & session").child(status);
    if matches!(s.connection, ConnectionState::Unlinked) {
        return card.child(
            text("This computer isn't linked to a phone.")
                .font(NOTE)
                .color(t.text_secondary),
        );
    }

    if confirming() {
        card = card.child(
            col()
                .key("settings-logout-confirmation")
                .role("alertdialog")
                .label("Confirm log out")
                .w_full()
                .gap(10.0)
                .padding(12.0)
                .radius(8.0)
                .fill(t.danger.alpha(0.08))
                .border(1.0, t.danger.alpha(0.35))
                .child(
                    text(
                        "Log out of WhatsApp on this computer? Chats stored here will be \
                         removed. Your phone keeps everything.",
                    )
                    .font(BODY)
                    .color(t.text)
                    .wrap()
                    .w_full(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(el().grow(1.0))
                        .child(
                            el().key("settings-logout-cancel").child(
                                Button::new("Cancel")
                                    .variant(ButtonVariant::Ghost)
                                    .on_press(|_s: &mut AppUiState| set_confirming(false))
                                    .build(k),
                            ),
                        )
                        .child(
                            el().key("settings-logout-confirm").child(
                                Button::new("Log out")
                                    .variant(ButtonVariant::Danger)
                                    .on_press(logout)
                                    .build(k),
                            ),
                        ),
                ),
        );
    } else {
        card = card.child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(
                    text("Unlink this computer from your phone")
                        .font(NOTE)
                        .color(t.text_secondary)
                        .grow(1.0)
                        .shrink()
                        .wrap(),
                )
                .child(
                    el().key("settings-logout").child(
                        Button::new("Log out")
                            .variant(ButtonVariant::Outline)
                            .on_press(|_s: &mut AppUiState| set_confirming(true))
                            .build(k),
                    ),
                ),
        );
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, KeyEvent, Mods, Runtime};

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::resolve(s.settings.theme, cx.system_dark());
        let mut layer = Vec::new();
        settings_overlay(s, &t, &mut layer);
        col().w_full().h_full().children(layer)
    }

    fn runtime() -> Runtime<AppUiState> {
        set_confirming(false);
        let s = AppUiState {
            settings_open: true,
            connection: ConnectionState::Connected,
            ..AppUiState::default()
        };
        let mut rt = Runtime::new(s, view, (900.0, 900.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn click(rt: &mut Runtime<AppUiState>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    fn last_settings(rt: &Runtime<AppUiState>) -> AppSettings {
        match rt.state.dispatched_commands.last() {
            Some(UiCommand::UpdateSettings(s)) => s.clone(),
            other => panic!("expected UpdateSettings, got {}", other.is_some()),
        }
    }

    #[test]
    fn theme_picker_updates_settings() {
        let mut rt = runtime();
        click(&mut rt, "theme-picker/segment2");
        assert_eq!(rt.state.settings.theme, ThemePreference::Dark);
        assert_eq!(last_settings(&rt).theme, ThemePreference::Dark);
        // Picking the current theme again sends nothing.
        click(&mut rt, "theme-picker/segment2");
        assert_eq!(rt.state.dispatched_commands.len(), 1);
    }

    #[test]
    fn switches_dispatch_update_settings() {
        let mut rt = runtime();
        click(&mut rt, "set-tray/control");
        assert!(!last_settings(&rt).keep_running_in_tray);
        click(&mut rt, "set-autodl/control");
        assert!(!last_settings(&rt).auto_download_images);
        click(&mut rt, "set-preview/control");
        assert!(!last_settings(&rt).notification_preview);
        click(&mut rt, "set-notifications/control");
        let st = last_settings(&rt);
        assert!(!st.notifications_enabled);
        assert_eq!(rt.state.dispatched_commands.len(), 4);

        // Preview is disabled while notifications are off.
        click(&mut rt, "set-preview/control");
        assert_eq!(rt.state.dispatched_commands.len(), 4);
    }

    #[test]
    fn logout_requires_confirmation() {
        let mut rt = runtime();
        click(&mut rt, "settings-logout");
        assert!(rt.state.dispatched_commands.is_empty());
        assert!(has_key(&rt, "settings-logout-confirmation"));

        click(&mut rt, "settings-logout-cancel");
        assert!(!has_key(&rt, "settings-logout-confirmation"));
        assert!(rt.state.dispatched_commands.is_empty());

        click(&mut rt, "settings-logout");
        click(&mut rt, "settings-logout-confirm");
        assert_eq!(rt.state.dispatched_commands, vec![UiCommand::Logout]);
        assert!(!rt.state.settings_open);
        assert!(!confirming());
    }

    #[test]
    fn escape_closes_settings() {
        let mut rt = runtime();
        assert!(has_key(&rt, "settings-content"));
        rt.key(KeyEvent {
            key: rune::Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.settings_open);
        assert!(rt.state.dispatched_commands.is_empty());
    }

    #[test]
    fn closed_settings_render_nothing() {
        let t = WhatsAppTheme::new(false);
        let s = AppUiState::default();
        let mut layer = Vec::new();
        settings_overlay(&s, &t, &mut layer);
        assert!(layer.is_empty());
    }
}
