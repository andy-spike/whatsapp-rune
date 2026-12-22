use rune::{Cx, El, Tx, icon};
use rune_kit::{Toast, ToastRegion, glyphs};

use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;

mod chat_actions;
mod confirms;
mod context_menu;
mod forward;
mod reactions;

pub use chat_actions::{
    message_text, set_archived, set_favorite, set_locked, set_muted, set_pinned,
};
pub use forward::{forward_candidates, open_forward_dialog, open_forward_dialog_sources};
pub use reactions::QUICK_REACTIONS;

pub fn overlays_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    _cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    context_menu::context_menu_overlay(s, t, layer);
    reactions::reaction_picker_overlay(s, t, layer);
    reactions::reaction_details_overlay(s, t, layer);
    forward::forward_dialog_overlay(s, t, layer);
    confirms::pin_picker_overlay(s, t, layer);
    confirms::delete_confirm_overlays(s, t, layer);
    crate::ui::media_actions::selection_confirm_overlay(s, t, layer);
    crate::ui::message_info::overlay(s, t, layer);
}

fn attach_toast_close(el: El, id: u64) -> El {
    let mut el = el;
    if el.key_ref() == Some("close") {
        el = el
            .press_on_return()
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                tx.blur();
                s.dismiss_toast(id);
            });
    }
    let children = std::mem::take(&mut el.children);
    el.children = children
        .into_iter()
        .map(|child| attach_toast_close(child, id))
        .collect();
    el
}

pub fn toast_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if s.toasts.entries.is_empty() {
        return;
    }
    let k = &t.kit;
    let mut region = ToastRegion::new().pin(None, Some(68.0), Some(20.0), None);
    for entry in &s.toasts.entries {
        let id = entry.id;
        let (glyph, tint) = if entry.is_error {
            (&glyphs::WARNING, t.danger)
        } else {
            (&glyphs::CIRCLE_CHECK, t.accent)
        };
        let toast = Toast::new(format!("toast-{id}"), entry.message.clone())
            .role(if entry.is_error { "alert" } else { "status" })
            .wrap_title(true)
            .width(340.0)
            .lead(icon(glyph, 16.0).color(tint))
            .closable()
            .build(k);
        region = region.toast(attach_toast_close(toast, id));
    }
    layer.push(region.build(k));
}
