use rune::{El, Key, Tx, col, el, row, text};
use crate::ui::widgets::A11yActions;
use rune_kit::{IconButton, IconButtonVariant, TextInput, glyphs};

use crate::theme::WhatsAppTheme;
use crate::ui::format::{local_day_start, now_ts, parse_date_input};
use crate::ui::state::{AppUiState, PendingJumpEvent, SearchEvent};
use crate::ui::typo;

use super::timeline::jump_to_message;
use super::{CHAT_SEARCH_INPUT_KEY, SUBTITLE};

pub fn open_chat_search(s: &mut AppUiState, tx: &mut Tx) {
    s.search_step(SearchEvent::ChatOpen);
    tx.focus(CHAT_SEARCH_INPUT_KEY, true);
}

pub fn close_chat_search(s: &mut AppUiState) {
    s.search_step(SearchEvent::ChatClose);
    s.set_highlighted_message(None);
    let _ = s.chat.pending_jump.step(PendingJumpEvent::ClearAround);
    s.clear_reveal();
    s.request_focus_composer();
}

pub fn step_chat_search(s: &mut AppUiState, delta: isize, tx: &mut Tx) {
    if let Some(hit) = s.step_chat_search(delta) {
        jump_to_message(s, tx, &hit.chat_id, &hit.message_id);
    }
}

fn submit_date_jump(s: &mut AppUiState) {
    let Some(timestamp) = parse_date_input(&s.search.chat_search.date_input.text) else {
        s.push_toast("Enter a date as YYYY-MM-DD", true);
        return;
    };
    jump_to_date(s, timestamp);
}

fn jump_to_date(s: &mut AppUiState, timestamp: i64) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    s.request_jump_to_date(chat, timestamp);
}

fn date_preset_timestamp(days: i64) -> Option<i64> {
    local_day_start(now_ts().saturating_sub(days.saturating_mul(86_400)))
}

fn date_jump_popover(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let input = TextInput::new(&s.search.chat_search.date_input)
        .placeholder("YYYY-MM-DD")
        .label("Jump to date")
        .plain()
        .height(32.0)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.search.chat_search.date_input)
        .on_submit(|s: &mut AppUiState, _tx| submit_date_jump(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            Key::Escape => {
                if s.search.chat_search.is_date_open() {
                    s.search_step(SearchEvent::ChatDateToggle);
                }
                true
            }
            _ => false,
        })
        .build(k).with_a11y_actions()
        .key("chat/search-date-input");
    let go = el()
        .key("chat/search-date-go")
        .role("button")
        .label("Jump to date")
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(rune::Cursor::Pointer)
        .h(32.0)
        .px(12.0)
        .center_y()
        .radius(16.0)
        .fill(t.accent)
        .hover(t.accent.alpha(0.86))
        .press(t.tok.press)
        .on_press(|s: &mut AppUiState| submit_date_jump(s))
        .child(text("Go").font(typo::LABEL).color(t.on_accent));
    let mut top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().w(138.0).child(input))
        .child(go);
    for (label, key, days) in [
        ("Yesterday", "chat/search-date-yesterday", 1i64),
        ("1 week ago", "chat/search-date-week", 7),
        ("1 month ago", "chat/search-date-month", 30),
    ] {
        top = top.child(el().grow(1.0));
        top = top.child(
            el().key(key)
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(rune::Cursor::Pointer)
                .h(28.0)
                .px(9.0)
                .center_y()
                .radius(14.0)
                .fill(t.text.alpha(0.06))
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(timestamp) = date_preset_timestamp(days) {
                        jump_to_date(s, timestamp);
                    } else {
                        s.push_toast("Could not resolve that date", true);
                    }
                })
                .child(text(label).font(typo::META_STRONG).color(t.text_secondary)),
        );
    }
    col()
        .key("chat/search-date-popover")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(6.0)
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text("Jump to date").font(SUBTITLE).color(t.text_secondary))
                .child(el().grow(1.0)),
        )
        .child(top)
}

pub(super) fn chat_search_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let total = s.search.chat_search.hits.len();
    let count_text = if s.search.chat_search.query.text.trim().is_empty() {
        String::new()
    } else if s.search.chat_search.is_searching() {
        "Searching…".to_owned()
    } else if total == 0 {
        "No matches".to_owned()
    } else {
        format!("{} / {}", s.search.chat_search.index + 1, total)
    };
    let input = TextInput::new(&s.search.chat_search.query)
        .placeholder("Search in this chat…")
        .label("Search in this chat")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.search.chat_search.query)
        .on_change(|s: &mut AppUiState, _tx| s.trigger_chat_search())
        .on_submit(|s: &mut AppUiState, tx| step_chat_search(s, 1, tx))
        .on_action(|s: &mut AppUiState, _tx| {
            s.search.chat_search.query.clear();
            s.trigger_chat_search();
        })
        .on_key(|s: &mut AppUiState, key, tx| match key.key {
            Key::Escape => {
                close_chat_search(s);
                true
            }
            Key::Enter if key.mods.shift => {
                step_chat_search(s, -1, tx);
                true
            }
            _ => false,
        })
        .build(k).with_a11y_actions()
        .key(CHAT_SEARCH_INPUT_KEY);
    let date_toggle = IconButton::new(&glyphs::CALENDAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Jump to date")
        .help("Jump to date")
        .pressed(s.search.chat_search.is_date_open())
        .on_press(|s: &mut AppUiState| {
            s.search_step(SearchEvent::ChatDateToggle);
        })
        .build(k).with_a11y_actions()
        .key("chat/search-date-toggle");
    let prev = IconButton::new(&glyphs::CHEVRON_UP)
        .variant(IconButtonVariant::GhostMuted)
        .label("Previous match")
        .disabled(total == 0)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| step_chat_search(s, -1, tx))
        .build(k).with_a11y_actions()
        .preserve_focus_on_press(true)
        .key("chat/search-prev");
    let next = IconButton::new(&glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .label("Next match")
        .disabled(total == 0)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| step_chat_search(s, 1, tx))
        .build(k).with_a11y_actions()
        .preserve_focus_on_press(true)
        .key("chat/search-next");
    let close = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Close search")
        .on_press(close_chat_search)
        .build(k).with_a11y_actions()
        .key("chat/search-close");

    let mut bar = row()
        .key("chat/search-bar")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(el().grow(1.0).shrink().min_w(0.0).child(input));
    if !count_text.is_empty() {
        bar = bar.child(
            text(count_text)
                .key("chat/search-count")
                .font(SUBTITLE)
                .color(t.text_secondary),
        );
    }
    bar = bar.child(date_toggle).child(prev).child(next).child(close);
    let mut panel = col().key("chat/search-panel").w_full().child(bar);
    if s.search.chat_search.is_date_open() {
        panel = panel.child(date_jump_popover(s, t));
    }
    panel
}
