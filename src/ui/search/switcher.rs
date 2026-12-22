use super::*;

pub(crate) fn close_switcher(s: &mut AppUiState) {
    s.close_quick_switcher();
}

pub fn switcher_choose(s: &mut AppUiState, index: usize) {
    let chosen = {
        let indices = super::cached_switcher_indices(s, &s.search.quick_switcher.input.text);
        indices
            .get(index)
            .and_then(|&chat_index| s.chat_list.chats.get(chat_index))
            .map(|c| c.id.clone())
    };
    if let Some(id) = chosen {
        close_switcher(s);
        s.select_chat(id);
    }
}

pub fn switcher_move(s: &mut AppUiState, delta: isize) {
    let len = super::cached_switcher_indices(s, &s.search.quick_switcher.input.text)
        .len()
        .min(SWITCHER_LIMIT);
    s.move_quick_switcher(delta, len);
}

pub fn switcher_move_and_scroll(s: &mut AppUiState, delta: isize, tx: &mut Tx) {
    switcher_move(s, delta);
    let key = {
        let indices = super::cached_switcher_indices(s, &s.search.quick_switcher.input.text);
        indices
            .get(s.search.quick_switcher.index)
            .and_then(|&chat_index| s.chat_list.chats.get(chat_index))
            .map(|chat| format!("switcher-{}", chat.id))
    };
    if let Some(key) = key {
        tx.scroll_into_view_in("switcher-scroll", key);
    }
}

pub fn quick_switcher_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.search.quick_switcher.is_open() {
        return;
    }
    let k = &t.kit;
    let indices = super::cached_switcher_indices(s, &s.search.quick_switcher.input.text);
    let total = indices.len();
    let index = s.search.quick_switcher.index.min(total.saturating_sub(1));
    let query = s.search.quick_switcher.input.text.trim();
    let now = now_ts();

    let input = TextInput::new(&s.search.quick_switcher.input)
        .placeholder("Search chats by name or number")
        .label("Jump to chat")
        .plain()
        .text_style(typo::FIELD_LARGE)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.search.quick_switcher.input)
        .on_change(|s: &mut AppUiState, _tx| s.reset_quick_switcher_index())
        .on_submit(|s: &mut AppUiState, tx| {
            tx.instant();
            let i = s.search.quick_switcher.index;
            switcher_choose(s, i);
        })
        .on_key(|s: &mut AppUiState, key, tx| match key.key {
            rune::Key::Down => {
                switcher_move_and_scroll(s, 1, tx);
                true
            }
            rune::Key::Up => {
                switcher_move_and_scroll(s, -1, tx);
                true
            }
            rune::Key::Escape => {
                close_switcher(s);
                true
            }
            _ => false,
        })
        .build(k);

    let search_row = row()
        .key("switcher-search")
        .w_full()
        .h(56.0)
        .px(18.0)
        .gap(12.0)
        .center_y()
        .child(icon(&glyphs::SEARCH, 18.0).color(t.text_secondary))
        .child(el().grow(1.0).shrink().min_w(0.0).child(input));

    let mut rows = col().key("switcher-rows").w_full().gap(2.0).px(8.0).pb(8.0);
    if indices.is_empty() {
        rows = rows.child(
            col()
                .key("switcher-empty")
                .w_full()
                .py(48.0)
                .gap(6.0)
                .center()
                .child(text("No chats found").font(typo::UI_STRONG).color(t.text))
                .child(
                    text(format!("Nothing matches “{query}”."))
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .max_w(360.0),
                ),
        );
    } else {
        rows = rows.child(
            el().w_full().px(10.0).pt(10.0).pb(6.0).child(
                text(if query.is_empty() {
                    "Recent chats"
                } else {
                    "Chats"
                })
                .font(typo::SECTION)
                .color(t.text_secondary),
            ),
        );
    }
    for (i, &chat_index) in indices.iter().take(SWITCHER_LIMIT).enumerate() {
        let Some(chat) = s.chat_list.chats.get(chat_index) else {
            continue;
        };
        let selected = i == index;
        let row_version = switcher_row_version(s, chat, selected, query, t, now);
        rows = rows.child(rune::memo(
            format!("switcher-{}", chat.id),
            row_version,
            || switcher_row(s, chat, selected, query, t, now),
        ));
    }

    let body = col()
        .key("quick-switcher-body")
        .w_full()
        .child(search_row)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("switcher-scroll")
                .w_full()
                .h(392.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(rows)
                .scroll_bar(k),
        );

    let footer = row()
        .key("switcher-footer")
        .w_full()
        .gap(16.0)
        .center_y()
        .child(hint("↑↓", "Navigate", t))
        .child(hint("↵", "Open", t))
        .child(hint("Esc", "Close", t))
        .child(el().grow(1.0))
        .child(
            text(format!("{total} chat{}", if total == 1 { "" } else { "s" }))
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );

    Dialog::new("quick-switcher", "Jump to chat")
        .open(true)
        .header(false)
        .width(560.0)
        .fit()
        .body_padded(false)
        .click_outside(true)
        .child(body)
        .footer(footer)
        .footer_fill(t.chat_bg)
        .on_close(close_switcher)
        .build(k, layer);
}

fn hint(keys: &str, what: &str, t: &WhatsAppTheme) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(
            el().h(20.0)
                .min_w(20.0)
                .px(6.0)
                .radius(5.0)
                .center()
                .fill(t.row_selected)
                .border(1.0, t.separator)
                .child(text(keys.to_owned()).font(typo::META_STRONG).color(t.text)),
        )
        .child(
            text(what.to_owned())
                .font(typo::CAPTION)
                .color(t.text_secondary),
        )
}

fn switcher_row_version(
    s: &AppUiState,
    chat: &ChatSummary,
    selected: bool,
    query: &str,
    t: &WhatsAppTheme,
    now: i64,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chat.id.hash(&mut h);
    chat.title.hash(&mut h);
    chat.initials.hash(&mut h);
    matches!(chat.kind, ChatKind::Group).hash(&mut h);
    chat.avatar_path.hash(&mut h);
    switcher_preview(s, chat).hash(&mut h);
    chat.last_message_ts.hash(&mut h);
    chat.unread_count.hash(&mut h);
    chat.archived.hash(&mut h);
    chat.is_muted(now).hash(&mut h);
    selected.hash(&mut h);
    query.hash(&mut h);
    t.dark.hash(&mut h);
    s.runtime.image_cache.is_some().hash(&mut h);
    (now / 60).hash(&mut h);
    h.finish()
}

fn switcher_row(
    s: &AppUiState,
    chat: &ChatSummary,
    selected: bool,
    query: &str,
    t: &WhatsAppTheme,
    now: i64,
) -> El {
    let id = chat.id.clone();
    let mut meta = col().gap(5.0).items_end().center_y();
    let stamp = short_timestamp(chat.last_message_ts, now);
    if !stamp.is_empty() {
        meta = meta.child(text(stamp).font(typo::META).color(
            if chat.unread_count > 0 && !chat.is_muted(now) {
                t.accent
            } else {
                t.text_secondary
            },
        ));
    }
    let mut badges = row().gap(6.0).center_y().h(20.0);
    if chat.archived {
        badges = badges.child(text("Archived").font(typo::META).color(t.text_secondary));
    }
    if chat.unread_count > 0 {
        badges = badges.child(unread_badge(chat.unread_count, chat.is_muted(now), t));
    }
    meta = meta.child(badges);
    let (fill, hover) = row_surface(t, selected);
    let resolved = switcher_preview(s, chat);
    let preview: Cow<'_, str> = if resolved.is_empty() {
        Cow::Borrowed(" ")
    } else {
        resolved
    };
    row()
        .key(format!("switcher-{}", chat.id))
        .role("option")
        .label(chat.title.clone())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .w_full()
        .h(60.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(fill)
        .hover(hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            tx.instant();
            let pos = {
                let indices =
                    super::cached_switcher_indices(s, &s.search.quick_switcher.input.text);
                indices.iter().position(|&chat_index| {
                    s.chat_list
                        .chats
                        .get(chat_index)
                        .is_some_and(|c| c.id == id)
                })
            };
            if let Some(pos) = pos {
                switcher_choose(s, pos);
            }
        })
        .child(chat_avatar(s, chat, t, 40.0, AVATAR_SCALE))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    highlighted(
                        &chat.title,
                        &find_ranges(&chat.title, query),
                        typo::ROW_TITLE,
                        t.text,
                        t.accent,
                    )
                    .truncate(),
                )
                .child(
                    text(preview)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(meta)
}
