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

pub(super) fn about(t: &WhatsAppTheme) -> El {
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
    col()
        .w_full()
        .gap(TAB_GAP)
        .child(group(t, "settings-about", "About", vec![app, unofficial, source]))
        .child(group(t, "settings-help", "Help", vec![report, log]))
}
