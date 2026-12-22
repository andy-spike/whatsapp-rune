use super::*;

use crate::domain::{AppLockTimeout, app_lock_lockout_remaining};
use crate::ui::state::AppLockSetupAction;

pub(super) fn app_lock_section(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let configured = s.settings.app_lock_hash.is_some();
    let status = if configured {
        "App lock is on. The app starts locked and locks again after your chosen time."
    } else {
        "Turn on app lock to require a password when opening WhatsApp on this computer."
    };
    let mut controls = row().gap(6.0).flex_wrap().justify_end();
    if configured {
        controls = controls.child(
            el().key("app-lock-lock-now").child(
                Button::new("Lock now")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.app_lock_lock_now();
                    })
                    .build(&t.kit),
            ),
        );
        controls = controls.child(
            el().key("app-lock-change").child(
                Button::new("Change password")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.app_lock_setup_start(AppLockSetupAction::Change)
                    })
                    .build(&t.kit),
            ),
        );
        controls = controls.child(
            el().key("app-lock-turn-off").child(
                Button::new("Turn off")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        s.app_lock_setup_start(AppLockSetupAction::Disable)
                    })
                    .build(&t.kit),
            ),
        );
    } else {
        controls = controls.child(
            el().key("app-lock-set").child(
                Button::new("Set password")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| {
                        s.app_lock_setup_start(AppLockSetupAction::Set)
                    })
                    .build(&t.kit),
            ),
        );
    }
    let header_row = col().w_full().gap(8.0).child(
        row()
            .key("set-app-lock")
            .w_full()
            .gap(16.0)
            .center_y()
            .child(label_copy(t, "App lock", Some(status)))
            .child(controls),
    );
    let mut rows = vec![
        header_row,
        col().w_full().gap(4.0).child(
            text(
                "App lock hides the app from people using this computer. \
                 It does not encrypt the data stored on disk.",
            )
            .key("app-lock-honesty-note")
            .font(NOTE)
            .color(t.text_secondary)
            .wrap()
            .w_full(),
        ),
    ];
    if configured {
        let remaining = app_lock_lockout_remaining(
            s.settings.app_lock_lockout_until,
            crate::ui::format::now_ts(),
        );
        if remaining > 0 {
            rows.push(
                text(format!(
                    "Too many wrong tries. Try again in {remaining} seconds."
                ))
                .key("app-lock-settings-lockout")
                .font(NOTE)
                .color(t.danger)
                .wrap()
                .w_full(),
            );
        }
    }
    let labels: Vec<&str> = AppLockTimeout::ALL.iter().map(|item| item.label()).collect();
    let selected = AppLockTimeout::ALL
        .iter()
        .position(|item| *item == s.settings.app_lock_timeout);
    let picker = el().key("app-lock-timeout-picker").child(
        SegmentedControl::new(&labels, selected)
            .label("Auto-lock after")
            .fit()
            .on_pick(|s: &mut AppUiState, index: usize, _tx| {
                if let Some(timeout) = AppLockTimeout::ALL.get(index).copied()
                    && s.settings.app_lock_timeout != timeout
                {
                    update_settings(s, |settings| settings.app_lock_timeout = timeout);
                }
            })
            .build(&t.kit),
    );
    rows.push(
        row()
            .key("set-app-lock-timeout")
            .w_full()
            .gap(16.0)
            .center_y()
            .child(label_copy(
                t,
                "Auto-lock after",
                Some("Lock after this much time without activity in the app"),
            ))
            .child(picker),
    );
    group(t, "settings-app-lock", "App lock", rows)
}
