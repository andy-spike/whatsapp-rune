use super::*;

use crate::desktop::support;

fn about_action(
    t: &WhatsAppTheme,
    key: &str,
    title: &str,
    description: &str,
    action: &str,
    on_press: fn(&mut AppUiState),
) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .gap(16.0)
        .center_y()
        .child(label_copy(t, title, Some(description)))
        .child(
            Button::new(action.to_owned())
                .variant(ButtonVariant::Outline)
                .on_press(on_press)
                .build(&t.kit)
                .label(format!("{title}: {action}"))
                .key(format!("{key}-action")),
        )
}

fn open_log_folder(s: &mut AppUiState) {
    if let Err(error) = support::open_log_folder() {
        tracing::warn!(%error, "could not open the log folder");
        s.push_toast("Couldn't open the log folder.".to_owned(), true);
    }
}

fn update_command(t: &WhatsAppTheme, version: &str) -> El {
    col()
        .key("about-update")
        .w_full()
        .gap(8.0)
        .child(
            text(format!("Version {version} is available"))
                .font(BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        )
        .child(
            text("Run this command in a terminal, then restart the app. Your chats stay as they are.")
                .font(NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(
            text(support::INSTALL_COMMAND)
                .key("about-update-command")
                .font(NOTE)
                .color(t.text)
                .wrap_anywhere()
                .w_full(),
        )
        .child(
            row().child(
                Button::new("Copy command")
                    .variant(ButtonVariant::Submit)
                    .on_press(|_s: &mut AppUiState, tx: &mut Tx| {
                        tx.copy(support::INSTALL_COMMAND.to_owned());
                    })
                    .build(&t.kit)
                    .key("about-update-copy"),
            ),
        )
}

fn update_toggle(s: &AppUiState, t: &WhatsAppTheme) -> El {
    setting_row(
        t,
        "set-check-updates",
        "Check for new versions",
        Some("Asks GitHub once a day. Nothing about your chats is sent."),
        Toggle::new(s.settings.check_for_updates).on_toggle(|s: &mut AppUiState| {
            update_settings(s, |settings| {
                settings.check_for_updates = !settings.check_for_updates;
            });
        }),
    )
}

pub(super) fn about(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let version = format!("Version {}", support::VERSION);
    let app = col()
        .key("about-app")
        .w_full()
        .gap(4.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text(support::APP_NAME).font(BODY).color(t.text))
                .child(status_badge(t, "Beta")),
        )
        .child(
            text(version)
                .key("about-version")
                .font(NOTE)
                .color(t.text_secondary),
        );
    let unofficial = text(
        "This is an unofficial app. It isn't made by, connected to or endorsed by WhatsApp or Meta.",
    )
    .key("about-unofficial")
    .font(NOTE)
    .color(t.text_secondary)
    .wrap()
    .w_full();
    let source = about_action(
        t,
        "about-source",
        "Source code",
        "Free and open source under the MIT license",
        "View",
        |_s| crate::ui::format::open_link(support::REPOSITORY),
    );
    let report = about_action(
        t,
        "about-report",
        "Report a problem",
        "Opens a GitHub form with your app version, system and desktop filled in",
        "Report",
        |_s| crate::ui::format::open_link(&support::problem_report_url()),
    );
    let log = about_action(
        t,
        "about-log",
        "Error log",
        "Stays on this computer unless you share it. It's written without message text, and phone numbers and chat IDs are removed.",
        "Open folder",
        open_log_folder,
    );
    let mut rows = vec![app];
    if let Some(version) = s.updates.newer_version() {
        rows.push(update_command(t, version));
    }
    rows.extend([update_toggle(s, t), unofficial, source]);
    col()
        .w_full()
        .gap(TAB_GAP)
        .child(group(t, "settings-about", "About", rows))
        .child(group(t, "settings-help", "Help", vec![report, log]))
}
