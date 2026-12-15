use std::hash::{Hash, Hasher};

use rune::{Color, El, Span, TextEdit, TextStyle, Tx, col, el, icon, rich, row, text};
use rune_kit::{Dialog, ScrollBar, TextInput, glyphs};

use crate::domain::{ChatId, ChatKind, ChatSummary, MessageId, SearchHit};
use crate::theme::WhatsAppTheme;
use crate::ui::format::now_ts;
use crate::ui::sidebar::{clear_search, short_timestamp, unread_badge};
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, row_surface};

const SWITCHER_LIMIT: usize = 50;
const CHAT_MATCH_LIMIT: usize = 8;
const AVATAR_SCALE: f32 = 2.0;

pub fn filter_chats_for_switcher<'a>(chats: &'a [ChatSummary], query: &str) -> Vec<&'a ChatSummary> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut out: Vec<&ChatSummary> = chats.iter().filter(|c| !c.archived).collect();
        let split = out.len();
        out.extend(chats.iter().filter(|c| c.archived));
        if !out[..split].is_sorted_by(|a, b| a.sort_key() <= b.sort_key())
            || !out[split..].is_sorted_by(|a, b| a.sort_key() <= b.sort_key())
        {
            out[..split].sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            out[split..].sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        }
        return out;
    }

    let q = trimmed.to_lowercase();
    let ascii_q = q.is_ascii();
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    let phone_query =
        !digits.is_empty() && q.chars().all(|c| c.is_ascii_digit() || "+-() ".contains(c));

    let mut ranked: Vec<(u8, &ChatSummary)> = chats
        .iter()
        .filter_map(|chat| {
            let rank = if ascii_q {
                rank_ascii(chat, &q, phone_query, &digits)?
            } else {
                rank_unicode(chat, &q, phone_query, &digits)?
            };
            Some((rank * 2 + u8::from(chat.archived), chat))
        })
        .collect();
    if !ranked.is_sorted_by(|x, y| x.0 < y.0 || (x.0 == y.0 && x.1.sort_key() <= y.1.sort_key())) {
        ranked.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.sort_key().cmp(&b.sort_key())));
    }
    ranked.into_iter().map(|(_, chat)| chat).collect()
}

fn starts_with_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    haystack.len() >= needle_lower.len()
        && haystack.as_bytes()[..needle_lower.len()]
            .eq_ignore_ascii_case(needle_lower.as_bytes())
}

fn contains_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    let hay = haystack.as_bytes();
    let needle = needle_lower.as_bytes();
    if needle.len() > hay.len() {
        return false;
    }
    hay.windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn rank_ascii(chat: &ChatSummary, q: &str, phone_query: bool, digits: &str) -> Option<u8> {
    if starts_with_ignore_ascii_case(&chat.title, q) {
        return Some(0);
    }
    if chat
        .title
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && starts_with_ignore_ascii_case(word, q))
    {
        return Some(1);
    }
    if contains_ignore_ascii_case(&chat.title, q) {
        return Some(2);
    }
    if contains_ignore_ascii_case(&chat.last_message_preview, q)
        || (phone_query && chat.id.as_str().contains(digits))
    {
        return Some(3);
    }
    None
}

fn rank_unicode(chat: &ChatSummary, q: &str, phone_query: bool, digits: &str) -> Option<u8> {
    let title = chat.title.to_lowercase();
    if title.starts_with(q) {
        return Some(0);
    }
    if title
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && word.starts_with(q))
    {
        return Some(1);
    }
    if title.contains(q) {
        return Some(2);
    }
    if chat.last_message_preview.to_lowercase().contains(q)
        || (phone_query && chat.id.as_str().contains(digits))
    {
        return Some(3);
    }
    None
}

fn chat_matches<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    if query.is_empty() {
        return Vec::new();
    }
    filter_chats_for_switcher(&s.chats, query)
        .into_iter()
        .take(CHAT_MATCH_LIMIT)
        .collect()
}

enum SearchEntry {
    Chat(ChatId),
    Hit(ChatId, MessageId),
}

impl SearchEntry {
    fn key(&self) -> String {
        match self {
            SearchEntry::Chat(chat) => format!("search-chat-{chat}"),
            SearchEntry::Hit(chat, message) => format!("search-hit-{chat}-{message}"),
        }
    }
}

fn search_entries(s: &AppUiState) -> Vec<SearchEntry> {
    let query = s.search_input.text.trim().to_owned();
    chat_matches(s, &query)
        .into_iter()
        .map(|c| SearchEntry::Chat(c.id.clone()))
        .chain(
            s.search_hits
                .iter()
                .map(|h| SearchEntry::Hit(h.chat_id.clone(), h.message_id.clone())),
        )
        .collect()
}

pub fn search_cursor_move(s: &mut AppUiState, delta: isize, tx: &mut Tx) {
    let entries = search_entries(s);
    if entries.is_empty() {
        return;
    }
    let last = entries.len() as isize - 1;
    s.search_cursor = (s.search_cursor.min(last as usize) as isize + delta).clamp(0, last) as usize;
    tx.scroll_into_view_in("search-scroll", entries[s.search_cursor].key());
}

pub fn search_open_cursor(s: &mut AppUiState) -> bool {
    let entries = search_entries(s);
    let Some(entry) = entries.into_iter().nth(s.search_cursor).or_else(|| search_entries(s).into_iter().next()) else {
        return false;
    };
    match entry {
        SearchEntry::Chat(chat) => open_chat_from_search(s, chat),
        SearchEntry::Hit(chat, message) => open_search_hit(s, chat, message),
    }
    true
}

pub fn search_results_list(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let query = s.search_input.text.trim().to_owned();
    let now = now_ts();
    let chats = chat_matches(s, &query);
    let cursor = s.search_cursor.min((chats.len() + s.search_hits.len()).saturating_sub(1));

    let mut list = col().key("search-results").w_full().py(4.0);

    if !chats.is_empty() {
        list = list.child(section_label("Chats", t));
        for (i, chat) in chats.iter().enumerate() {
            list = list.child(chat_match_row(s, chat, &query, t, now, i == cursor));
        }
    }

    list = list.child(section_label("Messages", t));
    if s.search_hits.is_empty() {
        list = list.child(
            col()
                .key("search-no-messages")
                .w_full()
                .px(24.0)
                .py(20.0)
                .gap(4.0)
                .center()
                .child(text("No messages found").font(typo::HEADING).color(t.text_secondary))
                .child(
                    text(format!("Nothing matches “{query}” yet."))
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .w_full()
                        .align(rune::Align::Center),
                ),
        );
    } else {
        let offset = chats.len();
        for (i, hit) in s.search_hits.iter().enumerate() {
            list = list.child(hit_row(hit, t, now, offset + i == cursor));
        }
    }

    col()
        .key("search-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .child(list)
        .scroll_bar(&t.kit)
}

fn section_label(label: &str, t: &WhatsAppTheme) -> El {
    el().w_full().px(18.0).pt(12.0).pb(6.0).child(
        text(label.to_owned())
            .font(typo::SECTION)
            .color(t.text_secondary),
    )
}

fn result_shell(key: String, label: String, t: &WhatsAppTheme, selected: bool) -> (El, El) {
    let (fill, hover) = row_surface(t, selected);
    let outer = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .w_full()
        .px(10.0);
    let inner = row()
        .w_full()
        .px(8.0)
        .py(9.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(fill)
        .hover(hover)
        .press(t.tok.press);
    (outer, inner)
}

fn chat_match_row(
    s: &AppUiState,
    chat: &ChatSummary,
    query: &str,
    t: &WhatsAppTheme,
    now: i64,
    selected: bool,
) -> El {
    let (outer, inner) = result_shell(
        SearchEntry::Chat(chat.id.clone()).key(),
        chat.title.clone(),
        t,
        selected,
    );
    let id = chat.id.clone();
    outer
        .on_press_tx(move |s: &mut AppUiState, tx| {
            tx.instant();
            open_chat_from_search(s, id.clone());
        })
        .child(
            inner
                .child(chat_avatar(s, chat, t, 40.0, AVATAR_SCALE))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            row()
                                .w_full()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    highlighted(&chat.title, &find_ranges(&chat.title, query), typo::ROW_TITLE, t.text, t.accent)
                                        .grow(1.0)
                                        .shrink()
                                        .min_w(0.0)
                                        .truncate(),
                                )
                                .child(
                                    text(short_timestamp(chat.last_message_ts, now))
                                        .font(typo::META)
                                        .color(t.text_secondary),
                                ),
                        )
                        .child(
                            text(chat.last_message_preview.clone())
                                .font(typo::UI)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                ),
        )
}

fn hit_row(hit: &SearchHit, t: &WhatsAppTheme, now: i64, selected: bool) -> El {
    let (outer, inner) = result_shell(
        SearchEntry::Hit(hit.chat_id.clone(), hit.message_id.clone()).key(),
        format!("{}: {}", hit.chat_title, hit.snippet),
        t,
        selected,
    );
    let chat = hit.chat_id.clone();
    let message = hit.message_id.clone();
    let sender = if hit.sender_name.is_empty() {
        String::new()
    } else {
        format!("{}: ", hit.sender_name)
    };
    let snippet = format!("{sender}{}", hit.snippet);
    let offset = sender.len();
    let ranges: Vec<(usize, usize)> = hit
        .highlights
        .iter()
        .filter(|(a, b)| a < b && *b <= hit.snippet.len())
        .map(|(a, b)| (a + offset, b + offset))
        .collect();

    outer
        .on_press_tx(move |s: &mut AppUiState, tx| {
            tx.instant();
            open_search_hit(s, chat.clone(), message.clone());
        })
        .child(
            inner.child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(3.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(hit.chat_title.clone())
                                    .font(typo::ROW_TITLE)
                                    .color(t.text)
                                    .grow(1.0)
                                    .shrink()
                                    .min_w(0.0)
                                    .truncate(),
                            )
                            .child(
                                text(short_timestamp(hit.timestamp, now))
                                    .font(typo::META)
                                    .color(t.text_secondary),
                            ),
                    )
                    .child(
                        highlighted(&snippet, &ranges, typo::UI, t.text_secondary, t.text)
                            .wrap_anywhere()
                            .max_lines(2)
                            .w_full(),
                    ),
            ),
        )
}

fn highlighted(content: &str, ranges: &[(usize, usize)], font: TextStyle, base: Color, strong: Color) -> El {
    let mut spans = Vec::new();
    let mut last_end = 0;
    for &(a, b) in ranges {
        if a < last_end || b > content.len() || !content.is_char_boundary(a) || !content.is_char_boundary(b) {
            continue;
        }
        spans.push(Span::new(a, b).weight(650.0).color(strong));
        last_end = b;
    }
    rich(content.to_owned(), spans).font(font).color(base)
}

fn find_ranges(hay: &str, needle: &str) -> Vec<(usize, usize)> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    let lower_hay = hay.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    lower_hay
        .match_indices(&lower_needle)
        .map(|(i, m)| (i, i + m.len()))
        .collect()
}

fn open_chat_from_search(s: &mut AppUiState, chat: ChatId) {
    clear_search(s);
    s.search_input.focused = false;
    s.select_chat(chat);
}

pub fn open_search_hit(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    clear_search(s);
    s.search_input.focused = false;
    s.select_chat(chat.clone());
    s.highlighted_message = Some(message_id.clone());
    s.request_messages_around(chat, message_id, 50);
}

pub(crate) fn close_switcher(s: &mut AppUiState) {
    s.quick_switcher_open = false;
    s.quick_switcher_index = 0;
    s.quick_switcher_input = TextEdit::default();
}

pub fn switcher_choose(s: &mut AppUiState, index: usize) {
    let chosen = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
        .get(index)
        .map(|c| c.id.clone());
    if let Some(id) = chosen {
        close_switcher(s);
        s.select_chat(id);
    }
}

pub fn switcher_move(s: &mut AppUiState, delta: isize) {
    let len = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
        .len()
        .min(SWITCHER_LIMIT);
    if len == 0 {
        s.quick_switcher_index = 0;
        return;
    }
    let next = s.quick_switcher_index as isize + delta;
    s.quick_switcher_index = next.clamp(0, len as isize - 1) as usize;
}

pub fn switcher_move_and_scroll(s: &mut AppUiState, delta: isize, tx: &mut Tx) {
    switcher_move(s, delta);
    if let Some(chat) = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
        .get(s.quick_switcher_index)
    {
        tx.scroll_into_view_in("switcher-scroll", format!("switcher-{}", chat.id));
    }
}

pub fn quick_switcher_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.quick_switcher_open {
        return;
    }
    let k = &t.kit;
    let matches = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text);
    let total = matches.len();
    let index = s.quick_switcher_index.min(total.saturating_sub(1));
    let query = s.quick_switcher_input.text.trim();
    let now = now_ts();

    let input = TextInput::new(&s.quick_switcher_input)
        .placeholder("Search chats by name or number")
        .label("Jump to chat")
        .plain()
        .text_style(typo::FIELD_LARGE)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.quick_switcher_input)
        .on_change(|s: &mut AppUiState, _tx| s.quick_switcher_index = 0)
        .on_submit(|s: &mut AppUiState, tx| {
            tx.instant();
            let i = s.quick_switcher_index;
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
    if matches.is_empty() {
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
            el().w_full()
                .px(10.0)
                .pt(10.0)
                .pb(6.0)
                .child(
                    text(if query.is_empty() { "Recent chats" } else { "Chats" })
                        .font(typo::SECTION)
                        .color(t.text_secondary),
                ),
        );
    }
    for (i, chat) in matches.iter().take(SWITCHER_LIMIT).enumerate() {
        let selected = i == index;
        let row_version = switcher_row_version(chat, selected, query, t, now, s.image_cache.is_some());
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
                .scroll(rune::ScrollSpec::default())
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
        .child(text(what.to_owned()).font(typo::CAPTION).color(t.text_secondary))
}

fn switcher_row_version(
    chat: &ChatSummary,
    selected: bool,
    query: &str,
    t: &WhatsAppTheme,
    now: i64,
    image_cache_present: bool,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chat.id.hash(&mut h);
    chat.title.hash(&mut h);
    chat.initials.hash(&mut h);
    matches!(chat.kind, ChatKind::Group).hash(&mut h);
    chat.avatar_path.hash(&mut h);
    chat.last_message_preview.hash(&mut h);
    chat.last_message_ts.hash(&mut h);
    chat.unread_count.hash(&mut h);
    chat.archived.hash(&mut h);
    chat.is_muted(now).hash(&mut h);
    selected.hash(&mut h);
    query.hash(&mut h);
    t.dark.hash(&mut h);
    image_cache_present.hash(&mut h);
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
        meta = meta.child(
            text(stamp)
                .font(typo::META)
                .color(if chat.unread_count > 0 && !chat.is_muted(now) {
                    t.accent
                } else {
                    t.text_secondary
                }),
        );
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
    let preview = if chat.last_message_preview.is_empty() {
        " ".to_owned()
    } else {
        chat.last_message_preview.clone()
    };
    row()
        .key(format!("switcher-{}", chat.id))
        .role("option")
        .label(chat.title.clone())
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
        .on_press_tx(move |s: &mut AppUiState, tx| {
            tx.instant();
            let pos = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
                .iter()
                .position(|c| c.id == id);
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
                    highlighted(&chat.title, &find_ranges(&chat.title, query), typo::ROW_TITLE, t.text, t.accent)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::UiCommand;
    use crate::domain::ChatKind;
    use rune::{Cx, Env, KeyEvent, Runtime};

    fn chat(id: &str, title: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: title.into(),
            avatar_path: None,
            initials: title.chars().take(1).collect(),
            last_message_preview: String::new(),
            last_message_ts: ts,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        }
    }

    fn chats() -> Vec<ChatSummary> {
        let mut design = chat("design@g.us", "Design team", 300);
        design.kind = ChatKind::Group;
        let mut mom = chat("15550001111@s.whatsapp.net", "Mom", 200);
        mom.last_message_preview = "Dinner on Sunday?".into();
        let anna = chat("anna@s.whatsapp.net", "Anna", 100);
        let mut dan = chat("dan@s.whatsapp.net", "Dan", 400);
        dan.archived = true;
        vec![design, mom, anna, dan]
    }

    fn titles(list: &[&ChatSummary]) -> Vec<String> {
        list.iter().map(|c| c.title.clone()).collect()
    }

    #[test]
    fn search_cursor_moves_across_chats_and_opens_selection() {
        let s = AppUiState {
            chats: chats(),
            search_input: TextEdit::new("an"),
            search_active: true,
            ..AppUiState::default()
        };
        let view = |_: &AppUiState, _: &mut Cx<AppUiState>| el();
        let mut rt = Runtime::new(s, view, (400.0, 400.0), Env::new(true, 1.0));
        rt.update(|st, tx| {
            search_cursor_move(st, 1, tx);
            search_cursor_move(st, 5, tx);
        });
        let last = search_entries(&rt.state).len() - 1;
        assert_eq!(rt.state.search_cursor, last);
        assert!(search_open_cursor(&mut rt.state));
        assert_eq!(rt.state.active_chat.as_ref().map(ChatId::as_str), Some("dan@s.whatsapp.net"));
    }

    #[test]
    fn switcher_filter_ranks_prefix_then_word_then_preview() {
        let all = chats();
        assert_eq!(
            titles(&filter_chats_for_switcher(&all, "")),
            ["Design team", "Mom", "Anna", "Dan"]
        );
        assert_eq!(titles(&filter_chats_for_switcher(&all, "an")), ["Anna", "Dan"]);
        assert_eq!(titles(&filter_chats_for_switcher(&all, "team")), ["Design team"]);
        assert_eq!(titles(&filter_chats_for_switcher(&all, "SUNDAY")), ["Mom"]);
        assert_eq!(titles(&filter_chats_for_switcher(&all, "+1 555 0001")), ["Mom"]);
        assert!(filter_chats_for_switcher(&all, "zzz").is_empty());
    }

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(cx.system_dark());
        let mut layer = Vec::new();
        quick_switcher_overlay(s, &t, &mut layer);
        let list = if s.search_active { search_results_list(s, &t) } else { el() };
        col().key("root").w_full().h_full().child(list).children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (900.0, 700.0), Env::new(false, 2.0));
        rt.frame(0.0);
        rt
    }

    fn open_state() -> AppUiState {
        let mut s = AppUiState {
            chats: chats(),
            ..AppUiState::default()
        };
        crate::ui::sidebar::open_quick_switcher(&mut s);
        s
    }

    #[test]
    fn switcher_filters_and_selects_clicked_chat() {
        let mut s = open_state();
        s.quick_switcher_input = TextEdit::new("anna");
        let mut rt = runtime(s);
        assert!(rt.find("switcher-anna@s.whatsapp.net").is_some());
        assert!(rt.find("switcher-design@g.us").is_none());

        rt.click("switcher-anna@s.whatsapp.net");
        assert!(!rt.state.quick_switcher_open);
        assert_eq!(rt.state.active_chat, Some(ChatId::new("anna@s.whatsapp.net")));
        assert!(rt.state.dispatched_commands.contains(&UiCommand::OpenChat {
            chat: ChatId::new("anna@s.whatsapp.net")
        }));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("quick-switcher-body").is_none());
    }

    #[test]
    fn switcher_keyboard_navigation_and_enter() {
        let mut rt = runtime(open_state());
        assert!(rt.find("quick-switcher-body").is_some());
        rt.key(KeyEvent::from(rune::Key::Down));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent::from(rune::Key::Down));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.quick_switcher_index, 2);
        rt.key(KeyEvent::from(rune::Key::Up));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.quick_switcher_index, 1);
        rt.key(KeyEvent::from(rune::Key::Enter));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.quick_switcher_open);
        assert_eq!(
            rt.state.active_chat,
            Some(ChatId::new("15550001111@s.whatsapp.net"))
        );
    }

    #[test]
    fn switcher_helpers_clamp_and_choose() {
        let mut s = open_state();
        switcher_move(&mut s, -5);
        assert_eq!(s.quick_switcher_index, 0);
        switcher_move(&mut s, 99);
        assert_eq!(s.quick_switcher_index, 3);
        switcher_choose(&mut s, 3);
        assert_eq!(s.active_chat, Some(ChatId::new("dan@s.whatsapp.net")));
        assert!(!s.quick_switcher_open);
    }

    #[test]
    fn clicking_a_message_hit_jumps_to_it_and_clears_search() {
        let mut s = AppUiState {
            chats: chats(),
            ..AppUiState::default()
        };
        s.search_input = TextEdit::new("dinner");
        s.trigger_search("dinner".into(), None);
        s.search_hits = vec![SearchHit {
            chat_id: ChatId::new("15550001111@s.whatsapp.net"),
            chat_title: "Mom".into(),
            message_id: MessageId::new("M1"),
            sender_name: "Mom".into(),
            timestamp: 200,
            snippet: "Dinner on Sunday?".into(),
            highlights: vec![(0, 6)],
        }];
        s.dispatched_commands.clear();
        let mut rt = runtime(s);
        rt.click("search-hit-15550001111@s.whatsapp.net-M1");

        let chat = ChatId::new("15550001111@s.whatsapp.net");
        assert!(!rt.state.search_active);
        assert!(rt.state.search_input.text.is_empty());
        assert_eq!(rt.state.active_chat, Some(chat.clone()));
        assert!(rt.state.dispatched_commands.contains(&UiCommand::LoadMessagesAround {
            chat,
            message_id: MessageId::new("M1"),
            limit: 50,
        }));
    }

    #[test]
    fn highlight_ranges_skip_invalid_bounds() {
        assert_eq!(find_ranges("Anna and ANNA", "anna"), vec![(0, 4), (9, 13)]);
        assert!(find_ranges("x", " ").is_empty());
        let _ = highlighted("héllo", &[(1, 2), (0, 99)], typo::UI, Color::default(), Color::default());
    }
}
