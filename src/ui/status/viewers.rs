use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar};

use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

pub fn status_viewers_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.status.status_viewers_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let now = crate::ui::format::now_ts();
    let mut list = col().key("status-viewers-list").w_full().gap(2.0);
    if dialog.viewers.is_empty() {
        list = list.child(
            text(if dialog.load.is_loading() {
                "Loading viewers…"
            } else {
                "No views yet"
            })
            .key("status-viewers-empty")
            .font(typo::UI)
            .color(t.text_secondary)
            .w_full()
            .py(24.0)
            .align(rune::Align::Center),
        );
    }
    for viewer in &dialog.viewers {
        let initials = initials_of(&viewer.name);
        let mut copy = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(1.0)
            .child(
                text(viewer.name.clone())
                    .font(typo::UI_STRONG)
                    .color(t.text)
                    .truncate(),
            );
        if let Some(viewed_at) = viewer.viewed_at {
            let diff = now.saturating_sub(viewed_at).max(0);
            let when = if diff < 60 {
                "just now".to_owned()
            } else if diff < 3_600 {
                format!("{}m ago", diff / 60)
            } else if diff < 86_400 {
                format!("{}h ago", diff / 3_600)
            } else {
                format!("{}d ago", diff / 86_400)
            };
            copy = copy.child(
                text(format!("Viewed {when}"))
                    .font(typo::META)
                    .color(t.text_secondary),
            );
        }
        let mut item = row()
            .key(format!("status-viewer-row-{}", viewer.user_id))
            .w_full()
            .gap(10.0)
            .center_y()
            .px(6.0)
            .py(6.0)
            .child(photo_avatar(
                s,
                t,
                viewer.user_id.as_str(),
                &initials,
                viewer.avatar_path.as_deref(),
                34.0,
                2.0,
            ))
            .child(copy);
        if let Some(reaction) = viewer
            .reaction
            .clone()
            .filter(|emoji| !emoji.trim().is_empty())
        {
            item = item.child(
                el().key(format!("status-viewer-reaction-{}", viewer.user_id))
                    .px(8.0)
                    .py(3.0)
                    .radius(12.0)
                    .fill(t.accent.alpha(0.14))
                    .child(text(reaction).font(typo::UI)),
            );
        }
        list = list.child(item);
    }
    let body = col()
        .w_full()
        .gap(8.0)
        .child(
            text(format!(
                "{} view{}",
                dialog.viewers.len(),
                if dialog.viewers.len() == 1 { "" } else { "s" }
            ))
            .font(typo::CAPTION_STRONG)
            .color(t.text_secondary),
        )
        .child(
            col()
                .w_full()
                .max_h(320.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        );
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| s.close_status_viewers())
            .build(k)
            .key("status-viewers-close"),
    );
    Dialog::new("status-viewers", "Status viewers")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_status_viewers())
        .build(k, layer);
}
