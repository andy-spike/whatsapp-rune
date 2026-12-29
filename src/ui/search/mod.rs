use std::borrow::Cow;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Color, El, Span, TextStyle, Tx, col, el, icon, rich, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, TextInput, glyphs};

use crate::domain::{ChatId, ChatKind, ChatSummary, MessageId, SearchHit, SearchMediaFilter};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{now_ts, phone_display};
use crate::ui::sidebar::{clear_search, short_timestamp, unread_badge};
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, format_chat_preview, row_surface};
mod switcher;

pub(crate) use switcher::close_switcher;
pub use switcher::{
    quick_switcher_overlay, switcher_choose, switcher_move, switcher_move_and_scroll,
};

const SWITCHER_LIMIT: usize = 50;
const CHAT_MATCH_LIMIT: usize = 8;
const AVATAR_SCALE: f32 = 2.0;

type SwitcherRankCache = (u64, usize, bool, String, Rc<Vec<usize>>);

thread_local! {
    static SWITCHER_RANK_CACHE: RefCell<Option<SwitcherRankCache>> =
        const { RefCell::new(None) };
}

fn cached_switcher_indices(s: &AppUiState, query: &str) -> Rc<Vec<usize>> {
    let version = s.chat_list.chats_version;
    let len = s.chat_list.chats.len();
    let show_locked = s.locked_chats_accessible();
    let cached = SWITCHER_RANK_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|(cached_version, cached_len, cached_locked, cached_query, indices)| {
                (*cached_version == version
                    && *cached_len == len
                    && *cached_locked == show_locked
                    && cached_query == query)
                    .then(|| Rc::clone(indices))
            })
    });
    if let Some(indices) = cached {
        return indices;
    }
    let indices = Rc::new(rank_switcher_indices(s, query));
    SWITCHER_RANK_CACHE.with(|cache| {
        *cache.borrow_mut() = Some((
            version,
            len,
            show_locked,
            query.to_owned(),
            Rc::clone(&indices),
        ));
    });
    indices
}

pub fn filter_chats_for_switcher<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    let indices = cached_switcher_indices(s, query);
    indices
        .iter()
        .filter_map(|&index| s.chat_list.chats.get(index))
        .collect()
}

fn switcher_preview<'a>(s: &AppUiState, chat: &'a ChatSummary) -> Cow<'a, str> {
    if chat.last_mentions.is_empty() {
        Cow::Borrowed(chat.last_message_preview.as_str())
    } else {
        Cow::Owned(format_chat_preview(s, chat))
    }
}

fn rank_switcher_indices(s: &AppUiState, query: &str) -> Vec<usize> {
    let show_locked = s.locked_chats_accessible();
    let chats = &s.chat_list.chats;
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut out: Vec<usize> = (0..chats.len())
            .filter(|&i| !chats[i].archived && (show_locked || !chats[i].locked))
            .collect();
        let split = out.len();
        out.extend(
            (0..chats.len()).filter(|&i| chats[i].archived && (show_locked || !chats[i].locked)),
        );
        if !out[..split].is_sorted_by(|&a, &b| chats[a].sort_key() <= chats[b].sort_key())
            || !out[split..].is_sorted_by(|&a, &b| chats[a].sort_key() <= chats[b].sort_key())
        {
            out[..split].sort_by(|&a, &b| chats[a].sort_key().cmp(&chats[b].sort_key()));
            out[split..].sort_by(|&a, &b| chats[a].sort_key().cmp(&chats[b].sort_key()));
        }
        return out;
    }

    let q = trimmed.to_lowercase();
    let ascii_q = q.is_ascii();
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    let phone_query =
        !digits.is_empty() && q.chars().all(|c| c.is_ascii_digit() || "+-() ".contains(c));

    let mut ranked: Vec<(u8, usize)> = chats
        .iter()
        .enumerate()
        .filter_map(|(index, chat)| {
            if chat.locked && !show_locked {
                return None;
            }
            let rank = if ascii_q {
                if let Some(rank) = title_rank_ascii(chat, &q) {
                    rank
                } else {
                    let preview = switcher_preview(s, chat);
                    preview_rank_ascii(chat, &preview, &q, phone_query, &digits)?
                }
            } else if let Some(rank) = title_rank_unicode(chat, &q) {
                rank
            } else {
                let preview = switcher_preview(s, chat);
                preview_rank_unicode(chat, &preview, &q, phone_query, &digits)?
            };
            Some((rank * 2 + u8::from(chat.archived), index))
        })
        .collect();
    if !ranked.is_sorted_by(|x, y| {
        x.0 < y.0 || (x.0 == y.0 && chats[x.1].sort_key() <= chats[y.1].sort_key())
    }) {
        ranked.sort_by(|(ra, a), (rb, b)| {
            ra.cmp(rb)
                .then_with(|| chats[*a].sort_key().cmp(&chats[*b].sort_key()))
        });
    }
    ranked.into_iter().map(|(_, index)| index).collect()
}

fn starts_with_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    haystack.len() >= needle_lower.len()
        && haystack.as_bytes()[..needle_lower.len()].eq_ignore_ascii_case(needle_lower.as_bytes())
}

fn contains_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    let (hay, needle) = (haystack.as_bytes(), needle_lower.as_bytes());
    needle.len() <= hay.len()
        && hay
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

fn title_rank_ascii(chat: &ChatSummary, q: &str) -> Option<u8> {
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
    None
}

fn preview_rank_ascii(
    chat: &ChatSummary,
    preview: &str,
    q: &str,
    phone_query: bool,
    digits: &str,
) -> Option<u8> {
    if contains_ignore_ascii_case(preview, q) || (phone_query && chat.id.as_str().contains(digits))
    {
        return Some(3);
    }
    None
}

fn title_rank_unicode(chat: &ChatSummary, q: &str) -> Option<u8> {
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
    None
}

fn preview_rank_unicode(
    chat: &ChatSummary,
    preview: &str,
    q: &str,
    phone_query: bool,
    digits: &str,
) -> Option<u8> {
    if preview.to_lowercase().contains(q) || (phone_query && chat.id.as_str().contains(digits)) {
        return Some(3);
    }
    None
}

fn chat_matches<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    if query.is_empty() {
        return Vec::new();
    }
    filter_chats_for_switcher(s, query)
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

fn visible_search_hits(s: &AppUiState) -> Vec<&SearchHit> {
    let show_locked = s.locked_chats_accessible();
    s.search
        .search_hits
        .iter()
        .filter(|hit| show_locked || s.chat_by_id(&hit.chat_id).is_none_or(|c| !c.locked))
        .collect()
}

fn search_entries(s: &AppUiState) -> Vec<SearchEntry> {
    let query = s.search.search_input.text.trim().to_owned();
    chat_matches(s, &query)
        .into_iter()
        .map(|c| SearchEntry::Chat(c.id.clone()))
        .chain(
            visible_search_hits(s)
                .into_iter()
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
    s.search.search_cursor =
        (s.search.search_cursor.min(last as usize) as isize + delta).clamp(0, last) as usize;
    tx.scroll_into_view_in("search-scroll", entries[s.search.search_cursor].key());
}

pub fn search_open_cursor(s: &mut AppUiState) -> bool {
    let entries = search_entries(s);
    let Some(entry) = entries
        .into_iter()
        .nth(s.search.search_cursor)
        .or_else(|| search_entries(s).into_iter().next())
    else {
        return false;
    };
    match entry {
        SearchEntry::Chat(chat) => open_chat_from_search(s, chat),
        SearchEntry::Hit(chat, message) => open_search_hit(s, chat, message),
    }
    true
}

pub fn search_results_list(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let query = s.search.search_input.text.trim().to_owned();
    let now = now_ts();
    let chats = chat_matches(s, &query);
    let hits = visible_search_hits(s);
    let cursor = s
        .search
        .search_cursor
        .min((chats.len() + hits.len()).saturating_sub(1));

    let mut list = col().key("search-results").w_full().py(4.0);

    if !chats.is_empty() {
        list = list.child(section_label("Chats", t));
        for (i, chat) in chats.iter().enumerate() {
            list = list.child(chat_match_row(s, chat, &query, t, now, i == cursor));
        }
    }

    list = list.child(section_label("Messages", t));
    let active_filter = s.search.search_filter.value();
    if hits.is_empty() {
        let detail = if query.is_empty() {
            match active_filter {
                Some(filter) => format!(
                    "No {} found in your chats yet.",
                    filter.label().to_lowercase()
                ),
                None => "Type to search messages.".to_owned(),
            }
        } else {
            format!("Nothing matches “{query}” yet.")
        };
        let mut empty = col()
            .key("search-no-messages")
            .w_full()
            .px(24.0)
            .py(20.0)
            .gap(4.0)
            .center()
            .child(
                text("No messages found")
                    .font(typo::HEADING)
                    .color(t.text_secondary),
            )
            .child(
                text(detail)
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .wrap_anywhere()
                    .w_full()
                    .align(rune::Align::Center),
            );
        if let Some(filter) = active_filter {
            let button = Button::new("Clear filter")
                .variant(ButtonVariant::Outline)
                .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                    tx.blur();
                    s.search.search_input.focused = false;
                    s.toggle_search_filter(filter);
                })
                .build(&t.kit)
                .key("search-clear-filter");
            empty = empty.child(el().pt(10.0).child(button));
        }
        list = list.child(empty);
    } else {
        let offset = chats.len();
        for (i, hit) in hits.iter().enumerate() {
            list = list.child(hit_row(hit, t, now, offset + i == cursor));
        }
    }

    col()
        .key("search-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .child(list)
        .scroll_bar(&t.kit)
}

pub fn search_filter_chips(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut strip = row()
        .key("search-filter-pills")
        .role("tablist")
        .label("Search type filters")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(5.0)
        .flex_wrap();
    for filter in SearchMediaFilter::ALL {
        let selected = s.search.search_filter.is_only(filter);
        let fill = if selected {
            t.accent.alpha(if t.dark { 0.24 } else { 0.16 })
        } else {
            t.text.alpha(0.06)
        };
        let ink = if selected { t.accent } else { t.text_secondary };
        strip = strip.child(
            el().key(format!("search-filter-{}", filter.as_str()))
                .role("tab")
                .label(filter.label())
                .a11y_selected(selected)
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(rune::Cursor::Pointer)
                .h(26.0)
                .px(9.0)
                .center_y()
                .radius(13.0)
                .fill(fill)
                .border(
                    1.0,
                    if selected {
                        t.accent.alpha(0.6)
                    } else {
                        t.separator
                    },
                )
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| s.toggle_search_filter(filter))
                .child(text(filter.label()).font(typo::META_STRONG).color(ink)),
        );
    }
    strip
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
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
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
                                    highlighted(
                                        &chat.title,
                                        &find_ranges(&chat.title, query),
                                        typo::ROW_TITLE,
                                        t.text,
                                        t.accent,
                                    )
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
                            text(format_chat_preview(s, chat))
                                .font(typo::UI)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                ),
        )
}

fn hit_row(hit: &SearchHit, t: &WhatsAppTheme, now: i64, selected: bool) -> El {
    let chat_title = phone_display(&hit.chat_title);
    let (outer, inner) = result_shell(
        SearchEntry::Hit(hit.chat_id.clone(), hit.message_id.clone()).key(),
        format!("{chat_title}: {}", hit.snippet),
        t,
        selected,
    );
    let chat = hit.chat_id.clone();
    let message = hit.message_id.clone();
    let sender = if hit.sender_name.is_empty() {
        String::new()
    } else {
        format!("{}: ", phone_display(&hit.sender_name))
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
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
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
                                text(chat_title)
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

fn highlighted(
    content: &str,
    ranges: &[(usize, usize)],
    font: TextStyle,
    base: Color,
    strong: Color,
) -> El {
    let mut spans = Vec::new();
    let mut last_end = 0;
    for &(a, b) in ranges {
        if a < last_end
            || b > content.len()
            || !content.is_char_boundary(a)
            || !content.is_char_boundary(b)
        {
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
    s.search.search_input.focused = false;
    s.select_chat(chat);
}

pub fn open_search_hit(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    clear_search(s);
    s.search.search_input.focused = false;
    if s.chat_by_id(&chat).is_some_and(|c| c.locked) && !s.locked_chats_accessible() {
        s.select_chat(chat);
        return;
    }
    s.select_chat(chat.clone());
    s.set_highlighted_message(Some(message_id.clone()));
    s.request_messages_around(chat, message_id, 50);
}
