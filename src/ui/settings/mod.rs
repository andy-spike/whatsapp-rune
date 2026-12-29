use rune::{El, FileDialogOptions, TextStyle, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, SegmentedControl};

use crate::bridge::UiCommand;
use crate::domain::{
    AppSettings, ConnectionState, PrivacyScope, PrivacySettingKind, PrivacySettings, ThemePreference, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::sidebar::connection_label;
use crate::ui::state::{AppUiState, SettingsEvent, SettingsTab};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, setting_row, status_badge};

const HEADING: TextStyle = typo::SECTION;
const BODY: TextStyle = typo::BODY;
const NOTE: TextStyle = typo::CAPTION;
const CARD_RADIUS: f32 = 10.0;
const ROW_PAD_X: f32 = 14.0;
const ROW_PAD_Y: f32 = 11.0;
const TAB_GAP: f32 = 20.0;

pub fn update_settings(s: &mut AppUiState, f: impl FnOnce(&mut AppSettings)) {
    s.update_app_settings(f);
    if let Err(error) = crate::desktop::autostart::sync(&s.settings) {
        s.push_toast(format!("Couldn't update autostart: {error}"), true);
    }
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
        .width(None)
        .on_pick(|s: &mut AppUiState, index: usize, _tx| {
            if let Some(tab) = SettingsTab::ALL.get(index).copied() {
                let _ = s.settings_step(SettingsEvent::SelectTab(tab));
            }
        })
        .build(&t.kit);
    let body = match s.settings_ui.settings_tab {
        SettingsTab::General => tab_body("settings-tab-general")
            .child(appearance(s, t))
            .child(spell_check_section(s, t))
            .child(notifications(s, t))
            .child(desktop(s, t)),
        SettingsTab::Privacy => tab_body("settings-tab-privacy").child(privacy(s, t)),
        SettingsTab::Media => tab_body("settings-tab-media").child(media(s, t)),
        SettingsTab::Shortcuts => tab_body("settings-tab-shortcuts").child(shortcuts(t)),
        SettingsTab::Account => tab_body("settings-tab-account").child(account(s, t)),
        SettingsTab::QuickReplies => {
            tab_body("settings-tab-quick-replies").child(quick_replies(s, t))
        }
        SettingsTab::About => tab_body("settings-tab-about").child(about(s, t)),
    };
    let content = col()
        .key("settings-content")
        .w_full()
        .gap(20.0)
        .pt(2.0)
        .pb(6.0)
        .child(el().key("settings-tabs").w_full().child(tabs))
        .child(body)
        .on_mount(|s: &mut AppUiState, _tx| {
            let _ = s.settings_step(SettingsEvent::MountOverlay);
        });

    Dialog::new("settings", "Settings")
        .open(true)
        .width(620.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(content)
        .on_close(close)
        .build(&t.kit, layer);
    privacy_exceptions::privacy_exceptions_overlay(s, t, layer);
    media_storage::reset_session_overlay(s, t, layer);
}

fn group_header(t: &WhatsAppTheme, title: &str, trailing: Option<El>) -> El {
    let mut header = row().w_full().px(4.0).gap(8.0).center_y().child(
        text(title.to_owned())
            .font(HEADING)
            .color(t.text_secondary)
            .grow(1.0)
            .shrink()
            .min_w(0.0),
    );
    if let Some(trailing) = trailing {
        header = header.child(trailing);
    }
    header
}

fn group_card(t: &WhatsAppTheme, rows: Vec<El>) -> El {
    let mut card = col()
        .w_full()
        .radius(CARD_RADIUS)
        .fill(card_fill(t))
        .border(1.0, t.separator);
    for (index, item) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(
                el().w_full()
                    .h(1.0)
                    .px(ROW_PAD_X)
                    .child(el().w_full().h(1.0).fill(t.separator)),
            );
        }
        card = card.child(col().w_full().px(ROW_PAD_X).py(ROW_PAD_Y).child(item));
    }
    card
}

fn card_fill(t: &WhatsAppTheme) -> rune::Color {
    t.text.alpha(if t.dark { 0.035 } else { 0.022 })
}

fn group(t: &WhatsAppTheme, key: &str, title: &str, rows: Vec<El>) -> El {
    group_with(t, key, title, None, rows)
}

fn group_with(
    t: &WhatsAppTheme,
    key: &str,
    title: &str,
    trailing: Option<El>,
    rows: Vec<El>,
) -> El {
    col()
        .key(key)
        .w_full()
        .gap(8.0)
        .child(group_header(t, title, trailing))
        .child(group_card(t, rows))
}

fn tab_body(key: &str) -> El {
    col().key(key).w_full().gap(TAB_GAP)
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
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(t.warning.alpha(if t.dark { 0.10 } else { 0.12 }))
        .border(1.0, t.warning.alpha(0.30))
        .child(
            text(message.to_owned())
                .font(NOTE)
                .color(t.text)
                .wrap()
                .w_full(),
        )
}

mod about;
mod app_lock;
mod general;
mod media_storage;
mod privacy;
mod privacy_exceptions;
mod quick_replies;
mod shortcuts;
mod spell_check;

use about::about;
use app_lock::app_lock_section;
use general::{account, appearance, desktop, notifications};
use media_storage::media;
use privacy::privacy;
use quick_replies::quick_replies;
use shortcuts::shortcuts;
use spell_check::spell_check_section;
