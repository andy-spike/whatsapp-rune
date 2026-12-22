use rune::{El, Key, col, row, text};

use crate::domain::QuickReply;
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ComposerEvent, QuickReplyEvent};
use crate::ui::typo;

use super::actions::note_draft_changed;

pub const QUICK_REPLY_PICKER_KEY: &str = "composer/quick-replies";
const QUICK_REPLY_LIMIT: usize = 8;
const QUICK_REPLY_ROW_H: f32 = 46.0;
const QUICK_REPLY_VISIBLE_ROWS: f32 = 4.0;

pub fn quick_reply_candidates(s: &AppUiState) -> Vec<QuickReply> {
    if s.quick_replies.picker.query().is_none() {
        return Vec::new();
    }
    s.quick_replies
        .matching()
        .into_iter()
        .take(QUICK_REPLY_LIMIT)
        .collect()
}

pub fn quick_reply_query_active(s: &AppUiState) -> bool {
    s.quick_replies.picker.query().is_some()
}

pub fn pick_quick_reply(s: &mut AppUiState, index: usize) -> bool {
    let Some(reply) = quick_reply_candidates(s).into_iter().nth(index) else {
        return false;
    };
    let length = s.composer.composer_draft.text.len();
    s.composer.composer_draft.set_selection(0, length);
    s.composer.composer_draft.insert(&reply.message);
    s.composer.composer_draft.focused = true;
    s.composer_step(ComposerEvent::DraftEdited);
    note_draft_changed(s);
    s.sync_quick_reply_picker();
    true
}

pub(super) fn quick_reply_key(s: &mut AppUiState, key: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    let count = quick_reply_candidates(s).len();
    if count == 0 {
        return false;
    }
    match key.key {
        Key::Down => {
            if s.quick_replies_step(QuickReplyEvent::MovePicker { delta: 1, count }) {
                let selected = s.quick_replies.picker.index().min(count - 1);
                tx.scroll_into_view(format!("{QUICK_REPLY_PICKER_KEY}/{selected}"));
            }
            true
        }
        Key::Up => {
            if s.quick_replies_step(QuickReplyEvent::MovePicker { delta: -1, count }) {
                let selected = s.quick_replies.picker.index().min(count - 1);
                tx.scroll_into_view(format!("{QUICK_REPLY_PICKER_KEY}/{selected}"));
            }
            true
        }
        Key::Enter | Key::Tab => {
            let selected = s.quick_replies.picker.index().min(count - 1);
            pick_quick_reply(s, selected)
        }
        Key::Escape => {
            s.quick_replies_step(QuickReplyEvent::DismissPicker);
            true
        }
        _ => false,
    }
}

pub(super) fn quick_reply_picker(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let candidates = quick_reply_candidates(s);
    if candidates.is_empty() {
        return None;
    }
    let selected = s.quick_replies.picker.index().min(candidates.len() - 1);
    let mut list = col().w_full();
    for (index, reply) in candidates.iter().enumerate() {
        let on = index == selected;
        let preview = reply.message.replace('\n', " ");
        list = list.child(
            row()
                .key(format!("{QUICK_REPLY_PICKER_KEY}/{index}"))
                .w_full()
                .h(QUICK_REPLY_ROW_H)
                .px(12.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(if on {
                    t.row_selected
                } else {
                    rune::Color::default()
                })
                .hover(t.tok.hover)
                .role("option")
                .a11y_selected(on)
                .label(format!("/{}", reply.shortcut))
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut AppUiState| {
                    pick_quick_reply(s, index);
                })
                .child(
                    text(format!("/{}", reply.shortcut))
                        .font(typo::UI_STRONG)
                        .color(t.accent)
                        .shrink()
                        .max_w(140.0)
                        .truncate(),
                )
                .child(
                    text(preview)
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .truncate()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    let max_h = QUICK_REPLY_ROW_H * QUICK_REPLY_VISIBLE_ROWS + 8.0;
    Some(
        col()
            .key(QUICK_REPLY_PICKER_KEY)
            .role("listbox")
            .label("Quick replies")
            .w_full()
            .max_h(max_h)
            .padding(4.0)
            .radius(10.0)
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
            .child(list),
    )
}
