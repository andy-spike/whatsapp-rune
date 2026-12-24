use super::*;
use crate::ui::state::{SettingsEvent, SettingsTab, UpdateEvent, UpdateState};

pub(super) fn update_notice(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let UpdateState::Available(version) = &s.updates else {
        return None;
    };
    let dismiss = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Dismiss update notice")
        .on_press(|s: &mut AppUiState| {
            s.updates_step(UpdateEvent::Dismiss);
        })
        .build(&t.kit)
        .key("update-notice-dismiss");
    let show = Button::new("Update")
        .variant(ButtonVariant::Outline)
        .on_press(|s: &mut AppUiState| {
            let _ = s.settings_step(SettingsEvent::Open);
            let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::About));
        })
        .build(&t.kit)
        .key("update-notice-open");
    Some(
        el().key("update-notice")
            .w_full()
            .px(12.0)
            .pb(8.0)
            .child(
                row()
                    .role("status")
                    .label(format!("Version {version} is available"))
                    .w_full()
                    .pl(12.0)
                    .pr(4.0)
                    .py(6.0)
                    .gap(6.0)
                    .center_y()
                    .radius(10.0)
                    .fill(t.accent.alpha(0.10))
                    .child(
                        text(format!("Version {version} is available"))
                            .font(typo::UI)
                            .color(t.text)
                            .wrap()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0),
                    )
                    .child(show)
                    .child(dismiss),
            ),
    )
}
