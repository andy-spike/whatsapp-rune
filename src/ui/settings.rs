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

const THEMES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

const AUDIENCE_LABELS: &[&str] = &["Everyone", "Contacts", "Nobody"];
const ONLINE_LABELS: &[&str] = &["Everyone", "Same as last seen"];
const RECEIPTS_LABELS: &[&str] = &["Everyone", "Nobody"];
const CALLS_LABELS: &[&str] = &["Everyone", "Contacts"];
const MESSAGES_LABELS: &[&str] = &["Everyone", "Contacts"];
const DEFENSE_LABELS: &[&str] = &["Off", "Standard"];
const DISAPPEARING_LABELS: &[&str] = &["Off", "24h", "7d", "90d"];
const DISAPPEARING_SECS: [u32; 4] = [0, 86_400, 604_800, 7_776_000];
const SHORTCUTS: [(&str, &str); 7] = [
    ("Ctrl+K", "Quick Switcher"),
    ("Ctrl+N", "New chat"),
    ("Ctrl+F", "Search in chat"),
    ("Ctrl+B / I / Shift+X / E", "Format text"),
    ("Esc", "Close overlay or exit multi-select"),
    ("← / →", "Browse the Lightbox gallery"),
    ("Enter / Shift+Enter", "Send message or insert a new line"),
];

const HEADING: TextStyle = typo::SECTION;
const BODY: TextStyle = typo::UI;
const NOTE: TextStyle = typo::CAPTION;

pub fn update_settings(s: &mut AppUiState, f: impl FnOnce(&mut AppSettings)) {
    f(&mut s.settings);
    let settings = s.settings.clone();
    s.dispatch(UiCommand::UpdateSettings(settings));
}

pub(crate) fn close(s: &mut AppUiState) {
    s.close_settings();
}

fn logout(s: &mut AppUiState) {
    close(s);
    s.dispatch(UiCommand::Logout);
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

fn appearance(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let labels: Vec<&str> = THEMES.iter().map(|(_, l)| *l).collect();
    let selected = THEMES.iter().position(|(p, _)| *p == s.settings.theme);
    section(t, "settings-appearance", "Appearance").child(
        row()
            .key("settings-theme")
            .w_full()
            .gap(16.0)
            .center_y()
            .child(text("Theme").font(BODY).color(t.text).grow(1.0))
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
            Toggle::new(on).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.notifications_enabled = !st.notifications_enabled)
            }),
        ))
        .child(setting_row(
            t,
            "set-preview",
            "Show message preview",
            Some("Include the message text in notifications"),
            Toggle::new(on && s.settings.notification_preview)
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
    section(t, "settings-desktop", "Desktop").child(setting_row(
        t,
        "set-tray",
        "Keep running in the background",
        Some("Stay connected after you close the window"),
        Toggle::new(s.settings.keep_running_in_tray).on_toggle(|s: &mut AppUiState| {
            update_settings(s, |st| st.keep_running_in_tray = !st.keep_running_in_tray)
        }),
    ))
}

fn privacy_labels(kind: PrivacySettingKind) -> &'static [&'static str] {
    match kind {
        PrivacySettingKind::Online => ONLINE_LABELS,
        PrivacySettingKind::ReadReceipts => RECEIPTS_LABELS,
        PrivacySettingKind::CallAdd => CALLS_LABELS,
        PrivacySettingKind::Messages => MESSAGES_LABELS,
        PrivacySettingKind::DefenseMode => DEFENSE_LABELS,
        PrivacySettingKind::LastSeen
        | PrivacySettingKind::ProfilePhoto
        | PrivacySettingKind::About
        | PrivacySettingKind::GroupAdd => AUDIENCE_LABELS,
    }
}

fn privacy_scope_at(kind: PrivacySettingKind, index: usize) -> Option<PrivacyScope> {
    match kind {
        PrivacySettingKind::Online => match index {
            0 => Some(PrivacyScope::Everyone),
            1 => Some(PrivacyScope::MatchLastSeen),
            _ => None,
        },
        PrivacySettingKind::ReadReceipts => match index {
            0 => Some(PrivacyScope::Everyone),
            1 => Some(PrivacyScope::Nobody),
            _ => None,
        },
        PrivacySettingKind::CallAdd | PrivacySettingKind::Messages => match index {
            0 => Some(PrivacyScope::Everyone),
            1 => Some(PrivacyScope::Contacts),
            _ => None,
        },
        PrivacySettingKind::DefenseMode => match index {
            0 => Some(PrivacyScope::Off),
            1 => Some(PrivacyScope::OnStandard),
            _ => None,
        },
        PrivacySettingKind::LastSeen
        | PrivacySettingKind::ProfilePhoto
        | PrivacySettingKind::About
        | PrivacySettingKind::GroupAdd => match index {
            0 => Some(PrivacyScope::Everyone),
            1 => Some(PrivacyScope::Contacts),
            2 => Some(PrivacyScope::Nobody),
            _ => None,
        },
    }
}

fn privacy_index(kind: PrivacySettingKind, scope: &PrivacyScope) -> Option<usize> {
    (0..privacy_labels(kind).len()).find(|index| {
        privacy_scope_at(kind, *index).as_ref() == Some(scope)
    })
}

fn privacy_note(kind: PrivacySettingKind, scope: Option<&PrivacyScope>) -> Option<String> {
    match scope {
        Some(PrivacyScope::ContactsExcept) => {
            Some("My contacts except… (manage exceptions on phone)".to_owned())
        }
        Some(current) if privacy_index(kind, current).is_none() => {
            Some(format!("Current: {}", current.label()))
        }
        _ => None,
    }
}

fn dispatch_privacy_scope(s: &mut AppUiState, kind: PrivacySettingKind, scope: PrivacyScope) {
    s.settings_ui.privacy.set_scope(kind, Some(scope.clone()));
    s.dispatch(UiCommand::SetPrivacySetting { kind, scope });
}

fn privacy_choice_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    kind: PrivacySettingKind,
    key: &str,
    title: &str,
    description: &str,
) -> El {
    let current = s.settings_ui.privacy.scope(kind).cloned();
    let selected = current
        .as_ref()
        .and_then(|scope| privacy_index(kind, scope));
    let labels = privacy_labels(kind);
    let picker = el()
        .key(format!("{key}-picker"))
        .child(
            SegmentedControl::new(labels, selected)
                .label(title)
                .on_pick(move |s: &mut AppUiState, index: usize, _tx| {
                    if let Some(scope) = privacy_scope_at(kind, index) {
                        dispatch_privacy_scope(s, kind, scope);
                    }
                })
                .build(&t.kit),
        );
    let mut container = col().w_full().gap(6.0).child(
        row()
            .key(key)
            .w_full()
            .gap(16.0)
            .center_y()
            .child(label_copy(t, title, Some(description)))
            .child(picker),
    );
    if let Some(note) = privacy_note(kind, current.as_ref()) {
        container = container.child(note_badge(t, &note));
    }
    container
}

fn privacy_read_receipts_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let current = s.settings_ui.privacy.scope(PrivacySettingKind::ReadReceipts).cloned();
    let on = !matches!(current, Some(PrivacyScope::Nobody));
    let mut container = col().w_full().gap(6.0).child(setting_row(
        t,
        "set-privacy-read-receipts",
        "Read receipts",
        Some("Let others see when you've read their messages"),
        Toggle::new(on).on_toggle(|s: &mut AppUiState| {
            let current = s.settings_ui.privacy.scope(PrivacySettingKind::ReadReceipts).cloned();
            let next = if matches!(current, Some(PrivacyScope::Nobody)) {
                PrivacyScope::Everyone
            } else {
                PrivacyScope::Nobody
            };
            dispatch_privacy_scope(s, PrivacySettingKind::ReadReceipts, next);
        }),
    ));
    if let Some(note) = privacy_note(PrivacySettingKind::ReadReceipts, current.as_ref()) {
        container = container.child(note_badge(t, &note));
    }
    container
}

fn disappearing_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let selected = DISAPPEARING_SECS
        .iter()
        .position(|secs| *secs == s.settings_ui.privacy.default_disappearing_secs);
    let picker = el()
        .key("set-disappearing-picker")
        .child(
            SegmentedControl::new(DISAPPEARING_LABELS, selected)
                .label("Default disappearing messages")
                .on_pick(|s: &mut AppUiState, index: usize, _tx| {
                    if let Some(secs) = DISAPPEARING_SECS.get(index).copied() {
                        s.settings_ui.privacy.default_disappearing_secs = secs;
                        s.dispatch(UiCommand::SetDefaultDisappearingTimer { secs });
                    }
                })
                .build(&t.kit),
        );
    row()
        .key("set-disappearing")
        .w_full()
        .gap(16.0)
        .center_y()
        .child(label_copy(
            t,
            "Default disappearing messages",
            Some("New chats start with this timer"),
        ))
        .child(picker)
}

fn privacy_status(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    if s.settings_ui.privacy_load.is_loading() {
        Some(
            text("Loading privacy settings from WhatsApp…")
                .key("privacy-loading")
                .font(NOTE)
                .color(t.text_secondary),
        )
    } else if !s.settings_ui.privacy.loaded {
        Some(
            text("Connect to WhatsApp to load your current privacy settings")
                .key("privacy-offline-note")
                .font(NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
    } else {
        None
    }
}

fn privacy(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut card = section(t, "settings-privacy", "Privacy");
    if let Some(status) = privacy_status(s, t) {
        card = card.child(status);
    }
    if s.settings_ui.privacy.has_contacts_except() {
        card = card.child(note_badge(
            t,
            "Some settings use “My contacts except…”. Manage exceptions on your phone; you can switch them here.",
        ));
    }
    card.child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::LastSeen,
        "set-privacy-last-seen",
        "Last seen",
        "Who can see when you were last online",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::Online,
        "set-privacy-online",
        "Online",
        "Who can see when you're online",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::ProfilePhoto,
        "set-privacy-profile",
        "Profile photo",
        "Who can see your profile photo",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::About,
        "set-privacy-about",
        "About",
        "Who can see your about text",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::GroupAdd,
        "set-privacy-groups",
        "Groups",
        "Who can add you to groups",
    ))
    .child(privacy_read_receipts_row(s, t))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::CallAdd,
        "set-privacy-calls",
        "Silence unknown callers",
        "Who is allowed to call you",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::Messages,
        "set-privacy-messages",
        "Messages",
        "Who can send you new messages",
    ))
    .child(privacy_choice_row(
        s,
        t,
        PrivacySettingKind::DefenseMode,
        "set-privacy-defense",
        "Defense mode",
        "Extra protection against unknown accounts",
    ))
    .child(disappearing_row(s, t))
    .child(setting_row(
        t,
        "set-link-previews",
        "Disable link previews",
        Some("Don't fetch or show previews for links in chats"),
        Toggle::new(s.settings.disable_link_previews).on_toggle(|s: &mut AppUiState| {
            update_settings(s, |settings| {
                settings.disable_link_previews = !settings.disable_link_previews;
            })
        }),
    ))
    .child(setting_row(
        t,
        "set-keep-archived",
        "Keep chats archived",
        Some("Keep muted chats archived when new messages arrive"),
        Toggle::new(s.settings.keep_chats_archived).on_toggle(|s: &mut AppUiState| {
            let next = !s.settings.keep_chats_archived;
            s.settings.keep_chats_archived = next;
            s.dispatch(UiCommand::SetKeepChatsArchived(next));
        }),
    ))
    .child(blocked_contacts(s, t))
}

fn blocked_label(s: &AppUiState, user: &UserId) -> String {
    if let Some(contact) = s.contacts.items.get(user) {
        return contact.display_name();
    }
    if let Some(chat) = s.chat_list.chats.iter().find(|chat| chat.id.as_str() == user.as_str()) {
        return chat.title.clone();
    }
    match user.as_str().split_once('@') {
        Some((digits, "s.whatsapp.net")) => phone_display(&format!("+{digits}")),
        _ => user.0.clone(),
    }
}

fn blocked_contacts(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut users: Vec<&UserId> = s.contacts.blocklist.iter().collect();
    users.sort_by(|a, b| {
        blocked_label(s, a)
            .to_lowercase()
            .cmp(&blocked_label(s, b).to_lowercase())
    });
    let count = users.len();
    let count_text = match count {
        0 => "Nobody is blocked".to_owned(),
        1 => "1 blocked contact".to_owned(),
        n => format!("{n} blocked contacts"),
    };
    let mut card = col().key("settings-blocklist").w_full().gap(8.0).child(
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .child(
                text("Blocked contacts")
                    .font(HEADING)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                text(count_text)
                    .key("blocklist-count")
                    .font(NOTE)
                    .color(t.text_secondary),
            ),
    );
    if !s.contacts.blocklist_load.is_loaded() {
        return card.child(
            text("Loading blocked contacts…")
                .key("blocklist-loading")
                .font(NOTE)
                .color(t.text_secondary),
        );
    }
    if users.is_empty() {
        return card.child(
            text("You haven't blocked anyone")
                .key("blocklist-empty")
                .font(NOTE)
                .color(t.text_secondary),
        );
    }
    for user in users {
        let label = blocked_label(s, user);
        let target = user.clone();
        card = card.child(
            row()
                .key(format!("blocklist-row-{}", user.as_str()))
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    text(label)
                        .font(BODY)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    el().key(format!("blocklist-unblock-{}", user.as_str())).child(
                        Button::new("Unblock")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut AppUiState| s.unblock_contact(target.clone()))
                            .build(&t.kit),
                    ),
                ),
        );
    }
    card
}

fn media(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let dir_label = s
        .settings
        .download_dir
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "Default".to_owned());
    let mut dir_buttons = row().gap(8.0).center_y().child(
        el().key("set-download-dir-choose").child(
            Button::new("Choose folder…")
                .variant(ButtonVariant::Outline)
                .on_press_tx(|s: &mut AppUiState, tx: &mut Tx| {
                    let options = FileDialogOptions {
                        title: "Choose download folder".into(),
                        directory: s.settings.download_dir.clone(),
                        ..FileDialogOptions::default()
                    };
                    tx.open_folder(options, |s: &mut AppUiState, result, _tx| {
                        if let Ok(Some(path)) = result {
                            update_settings(s, |st| st.download_dir = Some(path));
                        }
                    });
                })
                .build(&t.kit),
        ),
    );
    if s.settings.download_dir.is_some() {
        dir_buttons = dir_buttons.child(
            el().key("set-download-dir-reset").child(
                Button::new("Reset")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        update_settings(s, |st| st.download_dir = None);
                    })
                    .build(&t.kit),
            ),
        );
    }
    section(t, "settings-media", "Media & storage")
        .child(setting_row(
            t,
            "set-autodl",
            "Auto-download media",
            Some("Download media automatically as it arrives or scrolls into view"),
            Toggle::new(s.settings.auto_download_images).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.auto_download_images = !st.auto_download_images)
            }),
        ))
        .child(setting_row(
            t,
            "set-autodl-photos",
            "Photos",
            Some("Download photos automatically"),
            Toggle::new(s.settings.auto_download_photos).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| {
                    st.auto_download_photos = !st.auto_download_photos;
                    if st.auto_download_photos {
                        st.auto_download_images = true;
                    }
                });
            }),
        ))
        .child(setting_row(
            t,
            "set-autodl-audio",
            "Voice messages & audio",
            Some("Download voice notes and audio files automatically"),
            Toggle::new(s.settings.auto_download_audio).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| {
                    st.auto_download_audio = !st.auto_download_audio;
                    if st.auto_download_audio {
                        st.auto_download_images = true;
                    }
                });
            }),
        ))
        .child(setting_row(
            t,
            "set-autodl-videos",
            "Videos & GIFs",
            Some("Download videos and GIFs automatically"),
            Toggle::new(s.settings.auto_download_videos).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| {
                    st.auto_download_videos = !st.auto_download_videos;
                    if st.auto_download_videos {
                        st.auto_download_images = true;
                    }
                });
            }),
        ))
        .child(setting_row(
            t,
            "set-autodl-docs",
            "Documents",
            Some("Download documents automatically"),
            Toggle::new(s.settings.auto_download_documents).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| {
                    st.auto_download_documents = !st.auto_download_documents;
                    if st.auto_download_documents {
                        st.auto_download_images = true;
                    }
                });
            }),
        ))
        .child(
            row()
                .key("set-download-dir")
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .a11y_hidden()
                        .child(text("Download folder").font(BODY).color(t.text))
                        .child(
                            text(dir_label)
                                .key("set-download-dir-value")
                                .font(NOTE)
                                .color(t.text_secondary)
                                .truncate()
                                .w_full(),
                        ),
                )
                .child(dir_buttons),
        )
}

fn shortcuts(t: &WhatsAppTheme) -> El {
    let mut rows = col().w_full().gap(10.0);
    for (index, (keys, label)) in SHORTCUTS.iter().enumerate() {
        rows = rows.child(
            row()
                .key(format!("shortcut-{index}"))
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    el().w(168.0).shrink().a11y_hidden().child(
                        text((*keys).to_owned())
                            .font(typo::UI_STRONG)
                            .color(t.text),
                    ),
                )
                .child(
                    text((*label).to_owned())
                        .font(BODY)
                        .color(t.text_secondary)
                        .grow(1.0)
                        .shrink()
                        .wrap(),
                ),
        );
    }
    section(t, "settings-shortcuts", "Keyboard shortcuts").child(rows)
}

fn account(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let (label, dot) = connection_label(&s.session.connection, t);
    let mut status = row()
        .key("settings-connection")
        .role("status")
        .label(format!("Connection: {label}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
        .child(text(label).font(BODY).color(t.text));
    if let ConnectionState::Disconnected { reason } = &s.session.connection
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

    let card = section(t, "settings-account", "Account & session").child(status);
    if matches!(
        s.session.connection,
        ConnectionState::Unlinked | ConnectionState::Linking
    ) {
        return card.child(
            text("This computer isn't linked to a phone.")
                .font(NOTE)
                .color(t.text_secondary),
        );
    }
    card.child(if s.settings_ui.confirm_logout.is_open() {
        logout_confirmation(t)
    } else {
        logout_row(t)
    })
}

fn logout_confirmation(t: &WhatsAppTheme) -> El {
    let k = &t.kit;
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
                            .on_press(|s: &mut AppUiState| {
                                let _ = s.settings_step(SettingsEvent::CancelLogout);
                            })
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
        )
}

fn logout_row(t: &WhatsAppTheme) -> El {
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
                    .on_press(|s: &mut AppUiState| {
                        let _ = s.settings_step(SettingsEvent::RequestLogout);
                    })
                    .build(&t.kit),
            ),
        )
}
