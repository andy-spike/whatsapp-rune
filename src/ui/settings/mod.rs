use rune::{El, FileDialogOptions, TextStyle, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, SegmentedControl};

use crate::bridge::UiCommand;
use crate::domain::{
    AppSettings, ConnectionState, PrivacyScope, PrivacySettingKind, ThemePreference, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::sidebar::connection_label;
use crate::ui::state::{AppUiState, SettingsEvent, SettingsTab};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, setting_row};

const HEADING: TextStyle = typo::SECTION;
const BODY: TextStyle = typo::UI;
const NOTE: TextStyle = typo::CAPTION;

pub fn update_settings(s: &mut AppUiState, f: impl FnOnce(&mut AppSettings)) {
    s.update_app_settings(f);
}

pub(crate) fn close(s: &mut AppUiState) {
    s.close_settings();
}

pub fn settings_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.settings_ui.is_open() {
        return;
    }
    let labels: Vec<&str> = SettingsTab::ALL.iter().map(|tab| tab.label()).collect();
    let selected = SettingsTab::ALL
        .iter()
        .position(|tab| *tab == s.settings_ui.settings_tab);
    let tabs = SegmentedControl::new(&labels, selected)
        .label("Settings sections")
        .width(Some(440.0))
        .on_pick(|s: &mut AppUiState, index: usize, _tx| {
            if let Some(tab) = SettingsTab::ALL.get(index).copied() {
                let _ = s.settings_step(SettingsEvent::SelectTab(tab));
            }
        })
        .build(&t.kit);
    let body = match s.settings_ui.settings_tab {
        SettingsTab::General => col()
            .key("settings-tab-general")
            .w_full()
            .gap(22.0)
            .child(appearance(s, t))
            .child(notifications(s, t))
            .child(desktop(s, t))
            .child(account(s, t)),
        SettingsTab::Privacy => col()
            .key("settings-tab-privacy")
            .w_full()
            .gap(22.0)
            .child(privacy(s, t)),
        SettingsTab::Media => col()
            .key("settings-tab-media")
            .w_full()
            .gap(22.0)
            .child(media(s, t)),
        SettingsTab::Shortcuts => col()
            .key("settings-tab-shortcuts")
            .w_full()
            .gap(22.0)
            .child(shortcuts(t)),
        SettingsTab::Account => col()
            .key("settings-tab-account")
            .w_full()
            .gap(22.0)
            .child(account(s, t)),
    };
    let content = col()
        .key("settings-content")
        .w_full()
        .gap(18.0)
        .pb(4.0)
        .child(el().key("settings-tabs").child(tabs))
        .child(body)
        .on_mount(|s: &mut AppUiState, _tx| {
            let _ = s.settings_step(SettingsEvent::MountOverlay);
        });

    Dialog::new("settings", "Settings")
        .open(true)
        .width(520.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(content)
        .on_close(close)
        .build(&t.kit, layer);
}

fn section(t: &WhatsAppTheme, key: &str, title: &str) -> El {
    col().key(key).w_full().gap(12.0).child(
        text(title.to_owned())
            .font(HEADING)
            .color(t.text_secondary),
    )
}

fn label_copy(t: &WhatsAppTheme, title: &str, description: Option<&str>) -> El {
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .a11y_hidden()
        .child(
            text(title.to_owned())
                .font(BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    if let Some(description) = description {
        copy = copy.child(
            text(description.to_owned())
                .font(NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    copy
}

fn note_badge(t: &WhatsAppTheme, message: &str) -> El {
    col()
        .w_full()
        .padding(8.0)
        .radius(6.0)
        .fill(t.warning.alpha(0.12))
        .border(1.0, t.warning.alpha(0.35))
        .child(
            text(message.to_owned())
                .font(NOTE)
                .color(t.text)
                .wrap()
                .w_full(),
        )
}

mod general;
mod media_storage;
mod privacy;
mod shortcuts;

use general::{account, appearance, desktop, notifications};
use media_storage::media;
use privacy::privacy;
use shortcuts::shortcuts;
