use super::*;

const THEMES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

pub(super) fn appearance(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let labels: Vec<&str> = THEMES.iter().map(|(_, l)| *l).collect();
    let selected = THEMES.iter().position(|(p, _)| *p == s.settings.theme);
    group(
        t,
        "settings-appearance",
        "Appearance",
        vec![
            row()
                .key("settings-theme")
                .w_full()
                .gap(16.0)
                .center_y()
                .child(label_copy(
                    t,
                    "Theme",
                    Some("Follow the system or pick a fixed look"),
                ))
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
        ],
    )
}

pub(super) fn notifications(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let on = s.settings.notifications_enabled;
    group(
        t,
        "settings-notifications",
        "Notifications",
        vec![
            setting_row(
                t,
                "set-notifications",
                "Desktop notifications",
                Some("Show a notification when a new message arrives"),
                Toggle::new(on).on_toggle(|s: &mut AppUiState| {
                    update_settings(s, |st| st.notifications_enabled = !st.notifications_enabled)
                }),
            ),
            setting_row(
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
            ),
        ],
    )
}

pub(super) fn desktop(s: &AppUiState, t: &WhatsAppTheme) -> El {
    group(
        t,
        "settings-desktop",
        "Desktop",
        vec![setting_row(
            t,
            "set-tray",
            "Keep running in the background",
            Some("Stay connected after you close the window"),
            Toggle::new(s.settings.keep_running_in_tray).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.keep_running_in_tray = !st.keep_running_in_tray)
            }),
        )],
    )
}

pub(super) fn account(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let (label, dot) = connection_label(&s.session.connection, t);
    let mut status = row()
        .key("settings-connection")
        .role("status")
        .label(format!("Connection: {label}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            el().size(18.0, 18.0)
                .radius(9.0)
                .center()
                .fill(dot.alpha(0.18))
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot)),
        )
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

    let second = if matches!(
        s.session.connection,
        ConnectionState::Unlinked | ConnectionState::Linking
    ) {
        text("This computer isn't linked to a phone.")
            .font(NOTE)
            .color(t.text_secondary)
    } else if s.settings_ui.confirm_logout.is_open() {
        logout_confirmation(t)
    } else {
        logout_row(t)
    };
    let mut rows = vec![status, second];
    let notice_lines = s.account_notice_lines();
    if s.notices.load.is_loading() && !s.notices.notices.loaded {
        rows.push(
            text("Checking WhatsApp account limits…")
                .key("settings-notices-loading")
                .font(NOTE)
                .color(t.text_secondary),
        );
    } else if !notice_lines.is_empty() {
        for (index, line) in notice_lines.into_iter().enumerate() {
            rows.push(
                text(line)
                    .key(format!("settings-notice-{index}"))
                    .font(BODY)
                    .color(t.text)
                    .wrap()
                    .w_full(),
            );
        }
    } else if s.notices.notices.loaded {
        rows.push(
            text("No limits on starting new chats right now")
                .key("settings-notices-clear")
                .font(NOTE)
                .color(t.text_secondary),
        );
    }
    let refresh = row()
        .key("settings-notices-refresh-row")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text("Account notices")
                .font(NOTE)
                .color(t.text_secondary)
                .grow(1.0),
        )
        .child(
            Button::new("Refresh")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    s.notices.load = crate::ui::state::LoadState::Idle;
                    s.request_account_notices();
                })
                .build(&t.kit)
                .key("settings-notices-refresh"),
        );
    rows.push(refresh);
    group(
        t,
        "settings-account",
        "Account & session",
        rows,
    )
}

fn logout_confirmation(t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    col()
        .key("settings-logout-confirmation")
        .role("alertdialog")
        .label("Confirm log out")
        .w_full()
        .gap(12.0)
        .padding(12.0)
        .radius(8.0)
        .fill(t.danger.alpha(if t.dark { 0.10 } else { 0.07 }))
        .border(1.0, t.danger.alpha(0.30))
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
        .child(label_copy(
            t,
            "Log out",
            Some("Unlink this computer from your phone"),
        ))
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

fn logout(s: &mut AppUiState) {
    close(s);
    s.dispatch(UiCommand::Logout);
}
