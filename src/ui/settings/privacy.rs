use super::*;

const AUDIENCE_LABELS: &[&str] = &["Everyone", "Contacts", "My contacts except…", "Nobody"];
const ONLINE_LABELS: &[&str] = &["Everyone", "Same as last seen"];
const RECEIPTS_LABELS: &[&str] = &["Everyone", "Nobody"];
const CALLS_LABELS: &[&str] = &["Everyone", "Contacts"];
const MESSAGES_LABELS: &[&str] = &["Everyone", "Contacts"];
const DEFENSE_LABELS: &[&str] = &["Off", "Standard"];
const DISAPPEARING_LABELS: &[&str] = &["Off", "24h", "7d", "90d"];
const DISAPPEARING_SECS: [u32; 4] = [0, 86_400, 604_800, 7_776_000];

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
            2 => Some(PrivacyScope::ContactsExcept),
            3 => Some(PrivacyScope::Nobody),
            _ => None,
        },
    }
}

fn privacy_index(kind: PrivacySettingKind, scope: &PrivacyScope) -> Option<usize> {
    (0..privacy_labels(kind).len())
        .find(|index| privacy_scope_at(kind, *index).as_ref() == Some(scope))
}

fn privacy_note(kind: PrivacySettingKind, scope: Option<&PrivacyScope>) -> Option<String> {
    match scope {
        Some(current) if privacy_index(kind, current).is_none() => {
            Some(format!("Current: {}", current.label()))
        }
        _ => None,
    }
}

fn dispatch_privacy_scope(s: &mut AppUiState, kind: PrivacySettingKind, scope: PrivacyScope) {
    let _ = s.settings_step(SettingsEvent::SetPrivacyScope { kind, scope });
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
    let mut picker = row()
        .key(format!("{key}-picker"))
        .w_full()
        .gap(6.0)
        .flex_wrap();
    for (index, label) in labels.iter().enumerate() {
        let Some(scope) = privacy_scope_at(kind, index) else {
            continue;
        };
        let open_exceptions = scope == PrivacyScope::ContactsExcept;
        picker = picker.child(choice_chip(
            t,
            format!("{key}-option-{index}"),
            label,
            selected == Some(index),
            move |s: &mut AppUiState| {
                dispatch_privacy_scope(s, kind, scope.clone());
                if open_exceptions && PrivacySettings::supports_exceptions(kind) {
                    s.open_privacy_exceptions(kind);
                }
            },
        ));
    }
    let mut container = col().w_full().gap(8.0).child(
        col()
            .key(key)
            .w_full()
            .gap(8.0)
            .child(label_copy(t, title, Some(description)))
            .child(picker),
    );
    if let Some(note) = privacy_note(kind, current.as_ref()) {
        container = container.child(note_badge(t, &note));
    }
    if matches!(current, Some(PrivacyScope::ContactsExcept))
        && PrivacySettings::supports_exceptions(kind)
    {
        let load = s.settings_ui.privacy.exception_load(kind);
        let edit_key = format!("{key}-exceptions");
        let retry_key = format!("{key}-exceptions-retry");
        let row_el = match load {
            crate::domain::PrivacyListLoadState::Loaded => {
                let excluded = s.settings_ui.privacy.exceptions(kind).len();
                let summary = match excluded {
                    0 => "No contacts excluded yet".to_owned(),
                    1 => "1 contact excluded".to_owned(),
                    count => format!("{count} contacts excluded"),
                };
                row()
                    .key(format!("{key}-exceptions-row"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(summary)
                            .font(typo::CAPTION)
                            .color(t.text_secondary)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(
                        Button::new("Edit exceptions")
                            .variant(ButtonVariant::Outline)
                            .on_press(move |s: &mut AppUiState| {
                                s.open_privacy_exceptions(kind);
                            })
                            .build(&t.kit)
                            .key(edit_key),
                    )
            }
            crate::domain::PrivacyListLoadState::Failed => row()
                .key(format!("{key}-exceptions-row"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Couldn't load this list")
                        .font(typo::CAPTION)
                        .color(t.danger)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppUiState| {
                            s.retry_privacy_exceptions(kind);
                        })
                        .build(&t.kit)
                        .key(retry_key),
                ),
            crate::domain::PrivacyListLoadState::Loading
            | crate::domain::PrivacyListLoadState::NotLoaded => row()
                .key(format!("{key}-exceptions-row"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Loading exceptions…")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        };
        container = container.child(row_el);
    }
    container
}

fn privacy_read_receipts_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let current = s
        .settings_ui
        .privacy
        .scope(PrivacySettingKind::ReadReceipts)
        .cloned();
    let on = !matches!(current, Some(PrivacyScope::Nobody));
    let mut container = col().w_full().gap(6.0).child(setting_row(
        t,
        "set-privacy-read-receipts",
        "Read receipts",
        Some("Let others see when you've read their messages"),
        Toggle::new(on).on_toggle(|s: &mut AppUiState| {
            let current = s
                .settings_ui
                .privacy
                .scope(PrivacySettingKind::ReadReceipts)
                .cloned();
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

fn choice_chip(
    t: &WhatsAppTheme,
    key: String,
    label: &str,
    selected: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut chip = el()
        .key(key)
        .h(30.0)
        .px(10.0)
        .radius(15.0)
        .center_y()
        .role("radio")
        .label(label.to_owned())
        .checked(selected)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| on_press(s))
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(if selected { t.accent } else { t.text_secondary }),
        );
    chip = if selected {
        chip.border(1.0, t.accent).fill(t.accent.alpha(0.10))
    } else {
        chip.border(1.0, t.separator)
    };
    chip
}

fn disappearing_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let selected = DISAPPEARING_SECS
        .iter()
        .position(|secs| *secs == s.settings_ui.privacy.default_disappearing_secs);
    let mut picker = row()
        .key("set-disappearing-picker")
        .w_full()
        .gap(6.0)
        .flex_wrap();
    for (index, label) in DISAPPEARING_LABELS.iter().enumerate() {
        let secs = DISAPPEARING_SECS[index];
        picker = picker.child(choice_chip(
            t,
            format!("set-disappearing-option-{index}"),
            label,
            selected == Some(index),
            move |s: &mut AppUiState| {
                let _ = s.settings_step(SettingsEvent::SetDefaultDisappearingSecs(secs));
            },
        ));
    }
    col()
        .key("set-disappearing")
        .w_full()
        .gap(8.0)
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

pub(super) fn privacy(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut body = col().key("settings-privacy").w_full().gap(TAB_GAP);
    let mut notes = Vec::new();
    if let Some(status) = privacy_status(s, t) {
        notes.push(status);
    }
    if !notes.is_empty() {
        let mut stack = col().w_full().gap(8.0).px(4.0);
        for note in notes {
            stack = stack.child(note);
        }
        body = body.child(stack);
    }
    body.child(group(
        t,
        "settings-privacy-visibility",
        "Who can see my info",
        vec![
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::LastSeen,
                "set-privacy-last-seen",
                "Last seen",
                "Who can see when you were last online",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::Online,
                "set-privacy-online",
                "Online",
                "Who can see when you're online",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::ProfilePhoto,
                "set-privacy-profile",
                "Profile photo",
                "Who can see your profile photo",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::About,
                "set-privacy-about",
                "About",
                "Who can see your about text",
            ),
            privacy_read_receipts_row(s, t),
        ],
    ))
    .child(group(
        t,
        "settings-privacy-contact",
        "Who can reach me",
        vec![
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::GroupAdd,
                "set-privacy-groups",
                "Groups",
                "Who can add you to groups",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::CallAdd,
                "set-privacy-calls",
                "Silence unknown callers",
                "Who is allowed to call you",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::Messages,
                "set-privacy-messages",
                "Messages",
                "Who can send you new messages",
            ),
            privacy_choice_row(
                s,
                t,
                PrivacySettingKind::DefenseMode,
                "set-privacy-defense",
                "Defense mode",
                "Extra protection against unknown accounts",
            ),
        ],
    ))
    .child(app_lock_section(s, t))
    .child(group(
        t,
        "settings-privacy-chats",
        "Chats",
        vec![
            disappearing_row(s, t),
            setting_row(
                t,
                "set-link-previews",
                "Disable link previews",
                Some("Don't fetch or show previews for links in chats"),
                Toggle::new(s.settings.disable_link_previews).on_toggle(|s: &mut AppUiState| {
                    update_settings(s, |settings| {
                        settings.disable_link_previews = !settings.disable_link_previews;
                    })
                }),
            ),
            setting_row(
                t,
                "set-keep-archived",
                "Keep chats archived",
                Some("Keep muted chats archived when new messages arrive"),
                Toggle::new(s.settings.keep_chats_archived).on_toggle(|s: &mut AppUiState| {
                    let next = !s.settings.keep_chats_archived;
                    s.set_keep_chats_archived(next);
                }),
            ),
        ],
    ))
    .child(group(
        t,
        "settings-privacy-status",
        "Status",
        vec![setting_row(
            t,
            "set-status-archive",
            "Status archive",
            Some("Keep your statuses after 24 hours with viewers and likes"),
            Toggle::new(s.settings.status_archive_enabled).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |settings| {
                    settings.status_archive_enabled = !settings.status_archive_enabled;
                });
                s.dispatch(UiCommand::LoadStatuses);
            }),
        )],
    ))
    .child(blocked_contacts(s, t))
}

fn blocked_label(s: &AppUiState, user: &UserId) -> String {
    if let Some(contact) = s.contacts.items.get(user) {
        return contact.display_name();
    }
    if let Some(chat) = s
        .chat_list
        .chats
        .iter()
        .find(|chat| chat.id.as_str() == user.as_str())
    {
        return chat.title.clone();
    }
    match user.as_str().split_once('@') {
        Some((digits, "s.whatsapp.net")) => phone_display(&format!("+{digits}")),
        _ => user.0.clone(),
    }
}

fn blocked_contacts(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let loaded = s.contacts.blocklist_load.is_loaded();
    let mut users: Vec<&UserId> = s.contacts.blocklist.iter().collect();
    users.sort_by(|a, b| {
        blocked_label(s, a)
            .to_lowercase()
            .cmp(&blocked_label(s, b).to_lowercase())
    });
    let count = loaded.then(|| {
        let count_text = match users.len() {
            0 => "Nobody is blocked".to_owned(),
            1 => "1 blocked contact".to_owned(),
            n => format!("{n} blocked contacts"),
        };
        text(count_text)
            .key("blocklist-count")
            .font(NOTE)
            .color(t.text_secondary)
    });
    if !loaded {
        return group_with(
            t,
            "settings-blocklist",
            "Blocked contacts",
            count,
            vec![
                text("Loading blocked contacts…")
                    .key("blocklist-loading")
                    .font(NOTE)
                    .color(t.text_secondary),
            ],
        );
    }
    if users.is_empty() {
        return group_with(
            t,
            "settings-blocklist",
            "Blocked contacts",
            count,
            vec![
                text("You haven't blocked anyone")
                    .key("blocklist-empty")
                    .font(NOTE)
                    .color(t.text_secondary),
            ],
        );
    }
    let mut rows = Vec::new();
    for user in users {
        let label = blocked_label(s, user);
        let target = user.clone();
        rows.push(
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
                    el().key(format!("blocklist-unblock-{}", user.as_str()))
                        .child(
                            Button::new("Unblock")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut AppUiState| {
                                    s.unblock_contact(target.clone())
                                })
                                .build(&t.kit),
                        ),
                ),
        );
    }
    group_with(t, "settings-blocklist", "Blocked contacts", count, rows)
}
