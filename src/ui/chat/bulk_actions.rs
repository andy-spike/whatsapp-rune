use rune::{El, el, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, glyphs};

use crate::domain::ChatId;
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::typo;

pub(super) fn bulk_action_bar(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let ids = s.selected_message_ids_in_order(chat_id);
    let count = ids.len();
    let should_star = s.selected_should_star(chat_id);
    let can_delete_everyone = s.selected_can_delete_for_everyone(chat_id);
    let forward_chat = chat_id.clone();
    let forward_ids: Vec<_> = ids
        .iter()
        .filter(|id| s.message(chat_id, id).is_some_and(|m| !m.view_once && !m.deleted))
        .cloned()
        .collect();
    let forward_disabled = forward_ids.is_empty();
    let forward = el().key("bulk-forward").child(
        Button::new("Forward")
            .variant(ButtonVariant::Ghost)
            .disabled(forward_disabled)
            .on_press(move |s: &mut AppUiState| {
                if forward_ids.is_empty() {
                    return;
                }
                crate::ui::menus::open_forward_dialog(s, forward_chat.clone(), forward_ids.clone());
            })
            .build(&t.kit),
    );
    let star_chat = chat_id.clone();
    let star = el().key("bulk-star").child(
        Button::new(if should_star { "Star" } else { "Unstar" })
            .variant(ButtonVariant::Ghost)
            .disabled(count == 0)
            .on_press(move |s: &mut AppUiState| {
                s.toggle_selected_stars(&star_chat);
            })
            .build(&t.kit),
    );
    let delete_chat = chat_id.clone();
    let delete_mine = el().key("bulk-delete-me").child(
        Button::new("Delete for me")
            .variant(ButtonVariant::Ghost)
            .disabled(count == 0)
            .on_press(move |s: &mut AppUiState| {
                s.delete_selected_for_me(&delete_chat);
            })
            .build(&t.kit),
    );
    let mut bar = row()
        .key("bulk-actions")
        .w_full()
        .min_h(64.0)
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            text(format!("{count} selected"))
                .key("bulk-count")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(el().grow(1.0))
        .child(forward)
        .child(star)
        .child(delete_mine);
    if can_delete_everyone {
        let delete_all_chat = chat_id.clone();
        bar = bar.child(
            el().key("bulk-delete-everyone").child(
                Button::new("Delete for everyone")
                    .variant(ButtonVariant::Danger)
                    .on_press(move |s: &mut AppUiState| {
                        s.request_delete_selected_for_everyone(&delete_all_chat);
                    })
                    .build(&t.kit),
            ),
        );
    }
    bar.child(
        IconButton::new(&glyphs::CLOSE)
            .variant(IconButtonVariant::GhostMuted)
            .label("Cancel selection")
            .help("Cancel")
            .on_press(|s: &mut AppUiState| s.cancel_message_selection())
            .build(&t.kit)
            .key("bulk-cancel"),
    )
}
