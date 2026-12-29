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
    let paused = s
        .settings
        .notifications_paused_until
        .is_some_and(|until| until > crate::ui::format::now_ts());
    let mut rows = vec![
        setting_row(
            t,
            "set-notifications",
            "Desktop notifications",
            Some("Show notifications for new messages and calls"),
            Toggle::new(on).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.notifications_enabled = !st.notifications_enabled)
            }),
        ),
        setting_row(
            t,
            "set-messages",
            "Message notifications",
            Some("New messages, mentions and replies"),
            Toggle::new(on && s.settings.notification_messages)
                .disabled(!on)
                .on_toggle(|s: &mut AppUiState| {
                    if s.settings.notifications_enabled {
                        update_settings(s, |st| {
                            st.notification_messages = !st.notification_messages;
                        });
                    }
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
        setting_row(
            t,
            "set-reactions",
            "Reaction notifications",
            Some("When someone reacts to your message"),
            Toggle::new(on && s.settings.notification_reactions)
                .disabled(!on)
                .on_toggle(|s: &mut AppUiState| {
                    if s.settings.notifications_enabled {
                        update_settings(s, |st| {
                            st.notification_reactions = !st.notification_reactions;
                        });
                    }
                }),
        ),
        setting_row(
            t,
            "set-calls",
            "Call notifications",
            Some("Incoming and missed calls"),
            Toggle::new(on && s.settings.notification_calls)
                .disabled(!on)
                .on_toggle(|s: &mut AppUiState| {
                    if s.settings.notifications_enabled {
                        update_settings(s, |st| {
                            st.notification_calls = !st.notification_calls;
                        });
                    }
                }),
        ),
        setting_row(
            t,
            "set-channels",
            "Channel notifications",
            Some("New posts in channels you turn notifications on for"),
            Toggle::new(on && s.settings.notification_channels)
                .disabled(!on)
                .on_toggle(|s: &mut AppUiState| {
                    if s.settings.notifications_enabled {
                        update_settings(s, |st| {
                            st.notification_channels = !st.notification_channels;
                        });
                    }
                }),
        ),
        setting_row(
            t,
            "set-sound",
            "Notification sound",
            Some("Play a sound with notifications"),
            Toggle::new(s.settings.notification_sound).on_toggle(|s: &mut AppUiState| {
                update_settings(s, |st| st.notification_sound = !st.notification_sound)
            }),
        ),
    ];
    let paused_label = s
        .settings
        .notifications_paused_until
        .filter(|until| *until > crate::ui::format::now_ts())
        .map(|until| {
            let remaining = until - crate::ui::format::now_ts();
            let hours = remaining / 3600;
            let minutes = (remaining % 3600) / 60;
            if hours > 0 {
                format!("Notifications paused for {hours}h {minutes}m")
            } else {
                format!("Notifications paused for {}m", minutes.max(1))
            }
        });
    let pause_buttons = pause_controls(t, paused, paused_label);
    rows.push(pause_buttons);
    group(t, "settings-notifications", "Notifications", rows)
}

fn pause_until(secs: i64) -> i64 {
    crate::ui::format::now_ts().saturating_add(secs)
}

fn pause_until_tomorrow() -> i64 {
    if let Ok(tomorrow) = jiff::ZonedDateTime::now().tomorrow()
        && let Ok(datetime) = tomorrow.date().at(0, 0, 0, 0).to_zoned_datetime(jiff::tz::TimeZone::system())
    {
        return datetime.timestamp().as_second();
    }
    pause_until(86_400)
}

fn pause_controls(t: &WhatsAppTheme, paused: bool, paused_label: Option<String>) -> El {
    let mut buttons = row().gap(6.0).flex_wrap();
    for (label, key, secs) in [
        ("1 hour", "pause-1h", 3_600),
        ("8 hours", "pause-8h", 28_800),
    ] {
        buttons = buttons.child(
            el().key(key).child(
                Button::new(label)
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        let until = pause_until(secs);
                        update_settings(s, |st| st.notifications_paused_until = Some(until));
                    })
                    .build(&t.kit),
            ),
        );
    }
    buttons = buttons.child(
        el().key("pause-tomorrow").child(
            Button::new("Until tomorrow")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppUiState| {
                    let until = pause_until_tomorrow();
                    update_settings(s, |st| st.notifications_paused_until = Some(until));
                })
                .build(&t.kit),
        ),
    );
    if paused {
        buttons = buttons.child(
            el().key("pause-resume").child(
                Button::new("Resume")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| {
                        update_settings(s, |st| st.notifications_paused_until = None);
                    })
                    .build(&t.kit),
            ),
        );
    }
    let mut copy = col().grow(1.0).shrink().min_w(0.0).gap(2.0).a11y_hidden().child(
        text("Pause notifications")
            .font(BODY)
            .color(t.text)
            .wrap()
            .w_full(),
    );
    copy = copy.child(
        text(paused_label.unwrap_or_else(|| "Mute desktop alerts temporarily".to_owned()))
            .font(NOTE)
            .color(t.text_secondary)
            .wrap()
            .w_full(),
    );
    row().w_full().gap(12.0).center_y().child(copy).child(buttons)
}

pub(super) fn desktop(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let autostart_note = if s.settings.start_at_login {
        Some("Opens in the tray when you log in")
    } else {
        Some("Open WhatsApp automatically when you log in")
    };
    group(
        t,
        "settings-desktop",
        "Desktop",
        vec![
            setting_row(
                t,
                "set-tray",
                "Keep running in the background",
                Some("Stay connected after you close the window"),
                Toggle::new(s.settings.keep_running_in_tray).on_toggle(|s: &mut AppUiState| {
                    update_settings(s, |st| st.keep_running_in_tray = !st.keep_running_in_tray)
                }),
            ),
            setting_row(
                t,
                "set-autostart",
                "Start at login",
                autostart_note,
                Toggle::new(s.settings.start_at_login).on_toggle(|s: &mut AppUiState| {
                    update_settings(s, |st| st.start_at_login = !st.start_at_login)
                }),
            ),
        ],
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
    s.app_lock_step(crate::ui::state::AppLockEvent::StartLogout);
    s.prepare_logout();
    s.dispatch(UiCommand::Logout);
}
