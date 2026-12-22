use super::*;
use crate::ui::widgets::A11yActions;

pub(super) fn search_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut input = TextInput::new(&s.search.search_input)
        .placeholder("Search or start a new chat")
        .label("Search chats and messages")
        .leading_icon(&glyphs::SEARCH);
    if !s.search.search_input.text.is_empty() {
        input = input.clear_button();
    }
    let input = input
        .plain()
        .height(36.0)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.search.search_input)
        .on_change(|s: &mut AppUiState, _tx| run_search(s))
        .on_submit(|s: &mut AppUiState, tx| {
            tx.instant();
            submit_search(s);
        })
        .on_action(|s: &mut AppUiState, tx| {
            clear_search(s);
            exit_search(s, tx);
        })
        .on_key(|s: &mut AppUiState, key, tx| match key.key {
            rune::Key::Escape
                if !s.search.search_input.text.is_empty() || s.search.search_filter.is_set() =>
            {
                clear_search(s);
                exit_search(s, tx);
                true
            }
            rune::Key::Escape => {
                exit_search(s, tx);
                true
            }
            rune::Key::Down if s.search.is_active() => {
                tx.instant();
                crate::ui::search::search_cursor_move(s, 1, tx);
                true
            }
            rune::Key::Up if s.search.is_active() => {
                tx.instant();
                crate::ui::search::search_cursor_move(s, -1, tx);
                true
            }
            _ => false,
        })
        .build(&t.kit).with_a11y_actions();
    let focused = s.search.search_input.focused;
    el().key("sidebar-search").w_full().px(12.0).pb(10.0).child(
        el().w_full()
            .h(36.0)
            .px(4.0)
            .center_y()
            .radius(18.0)
            .fill(if focused { t.sidebar } else { t.row_selected })
            .border(
                1.0,
                if focused {
                    t.accent.alpha(0.7)
                } else {
                    t.row_selected
                },
            )
            .child(input),
    )
}

fn run_search(s: &mut AppUiState) {
    let query = s.search.search_input.text.clone();
    let _ = s.search_step(SearchEvent::TypeQuery(query));
}

fn submit_search(s: &mut AppUiState) {
    let query = s.search.search_input.text.trim().to_owned();
    if query.is_empty() {
        return;
    }
    if !crate::ui::search::search_open_cursor(s) {
        run_search(s);
    }
}

pub(crate) fn clear_search(s: &mut AppUiState) {
    s.search_step(SearchEvent::Clear);
}

fn exit_search(s: &mut AppUiState, tx: &mut Tx) {
    let _ = s.search_step(SearchEvent::Blur);
    tx.blur();
    if s.chat.active_chat.is_some() {
        s.request_focus_composer();
    } else {
        s.clear_focus_composer();
    }
}

pub fn set_filter(s: &mut AppUiState, filter: ChatFilter) {
    s.set_chat_filter(filter);
}

fn filter_entries(s: &AppUiState) -> Vec<(ChatFilter, String)> {
    let mut entries: Vec<(ChatFilter, String)> = FILTERS
        .iter()
        .map(|(filter, _, key)| (filter.clone(), (*key).to_owned()))
        .collect();
    for label in &s.labels.items {
        entries.push((
            ChatFilter::Label(label.id.clone()),
            format!("filter-label-{}", label.id),
        ));
    }
    entries
}

fn move_filter(s: &mut AppUiState, current: &ChatFilter, delta: isize, tx: &mut Tx) -> bool {
    let entries = filter_entries(s);
    let Some(pos) = entries.iter().position(|(filter, _)| filter == current) else {
        return false;
    };
    let next = (pos as isize + delta).rem_euclid(entries.len() as isize) as usize;
    let (filter, key) = entries[next].clone();
    set_filter(s, filter);
    tx.focus(key, true);
    true
}

pub(super) fn filter_pills(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let unread_chats = s.unread_chat_count();
    let version = {
        let mut h = DefaultHasher::new();
        s.chat_list.filter.discriminant().hash(&mut h);
        if let ChatFilter::Label(id) = &s.chat_list.filter {
            id.hash(&mut h);
        }
        unread_chats.hash(&mut h);
        for label in &s.labels.items {
            label.id.hash(&mut h);
            label.name.hash(&mut h);
            label.color.hash(&mut h);
        }
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        h.finish()
    };
    rune::memo("filter-pills", version, || {
        let mut strip = row()
            .key("filter-pills")
            .role("tablist")
            .label("Chat filters")
            .w_full()
            .px(12.0)
            .pb(12.0)
            .gap(6.0)
            .flex_wrap();
        for (filter, label, key) in FILTERS {
            let selected = s.chat_list.filter == filter;
            let count = match filter {
                ChatFilter::Unread if unread_chats > 0 => Some(unread_chats),
                _ => None,
            };
            let a11y = match count {
                Some(n) => format!("{label} {n}"),
                None => label.to_owned(),
            };
            let (fill, ink, edge) = if selected {
                let fill = pill_selected_fill(t);
                (fill, pill_selected_ink(t), fill)
            } else {
                (t.sidebar, t.text_secondary, t.separator)
            };
            let current = filter.clone();
            let mut pill = row()
                .key(key)
                .role("tab")
                .label(a11y)
                .a11y_selected(selected)
                .focusable(true)
                .press_on_return()
                .h(30.0)
                .px(10.0)
                .gap(5.0)
                .center_y()
                .radius(15.0)
                .fill(fill)
                .border(1.0, edge)
                .cursor(rune::Cursor::Pointer)
                .hover(if selected { fill } else { t.tok.hover })
                .press(t.tok.press)
                .press_on_down()
                .on_press(move |s: &mut AppUiState| set_filter(s, filter.clone()))
                .on_key(
                    move |s: &mut AppUiState, key: &rune::KeyEvent, tx: &mut Tx| match key.key {
                        rune::Key::Left => move_filter(s, &current, -1, tx),
                        rune::Key::Right => move_filter(s, &current, 1, tx),
                        _ => false,
                    },
                )
                .child(text(label).font(typo::LABEL).color(ink));
            if let Some(n) = count {
                let badge_fill = if selected { ink } else { t.accent };
                pill = pill.child(
                    el().h(17.0)
                        .min_w(17.0)
                        .px(5.0)
                        .center()
                        .radius(8.5)
                        .fill(badge_fill)
                        .child(
                            text(if n > 99 {
                                "99+".to_owned()
                            } else {
                                n.to_string()
                            })
                            .font(typo::BADGE)
                            .color(if selected { fill } else { t.sidebar }),
                        ),
                );
            }
            strip = strip.child(pill);
        }
        for label in &s.labels.items {
            let filter = ChatFilter::Label(label.id.clone());
            let selected = s.chat_list.filter == filter;
            let (fill, ink, edge) = if selected {
                let fill = pill_selected_fill(t);
                (fill, pill_selected_ink(t), fill)
            } else {
                (t.sidebar, t.text_secondary, t.separator)
            };
            let id = label.id.clone();
            let current = filter.clone();
            let pill = row()
                .key(format!("filter-label-{}", label.id))
                .role("tab")
                .label(label.name.clone())
                .a11y_selected(selected)
                .focusable(true)
                .press_on_return()
                .h(30.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(15.0)
                .fill(fill)
                .border(1.0, edge)
                .cursor(rune::Cursor::Pointer)
                .hover(if selected { fill } else { t.tok.hover })
                .press(t.tok.press)
                .press_on_down()
                .on_press(move |s: &mut AppUiState| set_filter(s, ChatFilter::Label(id.clone())))
                .on_key(
                    move |s: &mut AppUiState, key: &rune::KeyEvent, tx: &mut Tx| match key.key {
                        rune::Key::Left => move_filter(s, &current, -1, tx),
                        rune::Key::Right => move_filter(s, &current, 1, tx),
                        _ => false,
                    },
                )
                .child(
                    el().size(8.0, 8.0)
                        .radius(4.0)
                        .fill(label_color(t, label.color)),
                )
                .child(text(label.name.clone()).font(typo::LABEL).color(ink));
            strip = strip.child(pill);
        }
        let manage = IconButton::new(&LABELS)
            .variant(IconButtonVariant::GhostMuted)
            .label("Manage labels")
            .help("Manage labels")
            .on_press(|s: &mut AppUiState| open_manage_labels(s))
            .build(&t.kit).with_a11y_actions();
        strip = strip.child(el().key("manage-labels").child(manage));
        strip
    })
}

fn pill_selected_fill(t: &WhatsAppTheme) -> Color {
    if t.dark {
        oklch(0.33, 0.07, 160.0)
    } else {
        oklch(0.91, 0.06, 152.0)
    }
}

fn pill_selected_ink(t: &WhatsAppTheme) -> Color {
    if t.dark {
        oklch(0.86, 0.12, 156.0)
    } else {
        oklch(0.38, 0.10, 158.0)
    }
}
