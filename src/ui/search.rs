//! Global search results & Ctrl+K quick-switcher modal (owned by Wave 1C).

use rune::tok::type_;
use rune::{Color, El, Span, TextEdit, TextStyle, col, el, rich, row, text};
use rune_kit::{Dialog, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatSummary, MessageId, SearchHit};
use crate::theme::WhatsAppTheme;
use crate::ui::sidebar::{avatar, clear_search, now_secs, short_timestamp};
use crate::ui::state::AppUiState;

/// Rows shown in the quick switcher.
const SWITCHER_LIMIT: usize = 50;
/// Chat-title matches shown above message hits.
const CHAT_MATCH_LIMIT: usize = 8;
/// Device scale used for avatar images where no `Cx` is at hand.
const AVATAR_SCALE: f32 = 2.0;

/// Chats matching `query` for the quick switcher, best first. Title prefix beats word prefix
/// beats title substring beats preview substring (or a phone-number match on the id); ties keep
/// chat-list order. An empty query lists every chat, archived ones last.
pub fn filter_chats_for_switcher<'a>(chats: &'a [ChatSummary], query: &str) -> Vec<&'a ChatSummary> {
    let q = query.trim().to_lowercase();
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    let phone_query = !digits.is_empty() && q.chars().all(|c| c.is_ascii_digit() || "+-() ".contains(c));

    let mut ranked: Vec<(u8, &ChatSummary)> = chats
        .iter()
        .filter_map(|chat| {
            if q.is_empty() {
                return Some((u8::from(chat.archived), chat));
            }
            let title = chat.title.to_lowercase();
            let rank = if title.starts_with(&q) {
                0
            } else if title
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| !word.is_empty() && word.starts_with(&q))
            {
                1
            } else if title.contains(&q) {
                2
            } else if chat.last_message_preview.to_lowercase().contains(&q)
                || (phone_query && chat.id.as_str().contains(&digits))
            {
                3
            } else {
                return None;
            };
            Some((rank * 2 + u8::from(chat.archived), chat))
        })
        .collect();
    ranked.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.sort_key().cmp(&b.sort_key())));
    ranked.into_iter().map(|(_, chat)| chat).collect()
}

// ---------------------------------------------------------------------------------------------
// Inline search results (sidebar body while searching)

pub fn search_results_list(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let query = s.search_input.text.trim().to_owned();
    let now = now_secs();
    let chats: Vec<&ChatSummary> = filter_chats_for_switcher(&s.chats, &query)
        .into_iter()
        .filter(|c| !query.is_empty() && c.title.to_lowercase().contains(&query.to_lowercase()))
        .take(CHAT_MATCH_LIMIT)
        .collect();

    let mut list = col().key("search-results").w_full().py(4.0);

    if !chats.is_empty() {
        list = list.child(section_label("Chats", t));
        for chat in chats {
            list = list.child(chat_match_row(s, chat, &query, t, now));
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
                .child(text("No messages found").font(type_::TITLE).color(t.text_secondary))
                .child(
                    text(format!("Nothing matches “{query}” yet."))
                        .font(type_::BODY)
                        .color(t.text_secondary)
                        .wrap()
                        .align(rune::Align::Center),
                ),
        );
    } else {
        for hit in &s.search_hits {
            list = list.child(hit_row(hit, t, now));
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
}

fn section_label(label: &str, t: &WhatsAppTheme) -> El {
    el().w_full().px(22.0).pt(12.0).pb(6.0).child(
        text(label.to_uppercase())
            .font(TextStyle::new(11.0, 650.0).tracking(0.6))
            .color(t.accent),
    )
}

fn result_shell(key: String, label: String, t: &WhatsAppTheme, selected: bool) -> (El, El) {
    let outer = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .px(10.0);
    let inner = row()
        .w_full()
        .px(8.0)
        .py(9.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(if selected { t.row_selected } else { Color::default() })
        .hover(if selected { t.row_selected } else { t.tok.hover })
        .press(t.tok.press);
    (outer, inner)
}

fn chat_match_row(s: &AppUiState, chat: &ChatSummary, query: &str, t: &WhatsAppTheme, now: i64) -> El {
    let (outer, inner) = result_shell(
        format!("search-chat-{}", chat.id),
        chat.title.clone(),
        t,
        s.active_chat.as_ref() == Some(&chat.id),
    );
    let id = chat.id.clone();
    outer
        .on_press(move |s: &mut AppUiState| open_chat_from_search(s, id.clone()))
        .child(
            inner
                .child(avatar(
                    s,
                    &chat.id.0,
                    &chat.initials,
                    chat.avatar_path.as_deref(),
                    chat.kind,
                    t,
                    40.0,
                    AVATAR_SCALE,
                ))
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
                                    highlighted(&chat.title, &find_ranges(&chat.title, query), TextStyle::new(14.5, 550.0), t.text, t.accent)
                                        .grow(1.0)
                                        .shrink()
                                        .min_w(0.0)
                                        .truncate(),
                                )
                                .child(
                                    text(short_timestamp(chat.last_message_ts, now))
                                        .font(TextStyle::new(11.5, 450.0))
                                        .color(t.text_secondary),
                                ),
                        )
                        .child(
                            text(chat.last_message_preview.clone())
                                .font(TextStyle::new(13.0, 400.0))
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                ),
        )
}

fn hit_row(hit: &SearchHit, t: &WhatsAppTheme, now: i64) -> El {
    let (outer, inner) = result_shell(
        format!("search-hit-{}-{}", hit.chat_id, hit.message_id),
        format!("{}: {}", hit.chat_title, hit.snippet),
        t,
        false,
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
        .on_press(move |s: &mut AppUiState| open_search_hit(s, chat.clone(), message.clone()))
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
                                    .font(TextStyle::new(14.0, 550.0))
                                    .color(t.text)
                                    .grow(1.0)
                                    .shrink()
                                    .min_w(0.0)
                                    .truncate(),
                            )
                            .child(
                                text(short_timestamp(hit.timestamp, now))
                                    .font(TextStyle::new(11.5, 450.0))
                                    .color(t.text_secondary),
                            ),
                    )
                    .child(
                        highlighted(&snippet, &ranges, TextStyle::new(13.0, 400.0), t.text_secondary, t.text)
                            .max_lines(2)
                            .w_full(),
                    ),
            ),
        )
}

/// Text with `ranges` (byte offsets) drawn bold in `strong`. Ranges off char boundaries or
/// overlapping are dropped.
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

/// Case-insensitive byte ranges of `needle` in `hay` (ASCII-case folding keeps offsets exact).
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
    s.select_chat(chat);
}

/// Opens the hit's chat centred on the matched message and leaves search.
pub fn open_search_hit(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    clear_search(s);
    s.select_chat(chat.clone());
    s.highlighted_message = Some(message_id.clone());
    s.dispatch(UiCommand::LoadMessagesAround {
        chat,
        message_id,
        limit: 50,
    });
}

// ---------------------------------------------------------------------------------------------
// Quick switcher

pub(crate) fn close_switcher(s: &mut AppUiState) {
    s.quick_switcher_open = false;
    s.quick_switcher_index = 0;
    s.quick_switcher_input = TextEdit::default();
}

/// Opens the chat at `index` of the switcher's filtered list and closes the switcher.
pub fn switcher_choose(s: &mut AppUiState, index: usize) {
    let chosen = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
        .get(index)
        .map(|c| c.id.clone());
    if let Some(id) = chosen {
        close_switcher(s);
        s.select_chat(id);
    }
}

/// Moves the switcher's highlighted row by `delta`, clamped to the filtered list.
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

pub fn quick_switcher_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.quick_switcher_open {
        return;
    }
    let k = &t.kit;
    let matches = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text);
    let total = matches.len();
    let index = s.quick_switcher_index.min(total.saturating_sub(1));

    let input = TextInput::new(&s.quick_switcher_input)
        .placeholder("Jump to a chat…")
        .label("Jump to chat")
        .leading_icon(&glyphs::SEARCH)
        .large()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.quick_switcher_input)
        .on_change(|s: &mut AppUiState, _tx| s.quick_switcher_index = 0)
        .on_submit(|s: &mut AppUiState, _tx| {
            let i = s.quick_switcher_index;
            switcher_choose(s, i);
        })
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            rune::Key::Down => {
                switcher_move(s, 1);
                true
            }
            rune::Key::Up => {
                switcher_move(s, -1);
                true
            }
            rune::Key::Escape => {
                close_switcher(s);
                true
            }
            _ => false,
        })
        .build(k);

    let mut rows = col().key("switcher-rows").w_full().gap(2.0);
    if matches.is_empty() {
        rows = rows.child(
            el().key("switcher-empty").w_full().py(28.0).center().child(
                text("No matching chats")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            ),
        );
    }
    let query = s.quick_switcher_input.text.trim();
    for (i, chat) in matches.iter().take(SWITCHER_LIMIT).enumerate() {
        rows = rows.child(switcher_row(s, chat, i == index, query, t));
    }

    let body = col()
        .key("quick-switcher-body")
        .w_full()
        .gap(10.0)
        .child(input)
        .child(
            col()
                .key("switcher-scroll")
                .w_full()
                .h(360.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(rows),
        )
        .child(
            row()
                .w_full()
                .gap(14.0)
                .pt(2.0)
                .child(hint("↑ ↓", "navigate", t))
                .child(hint("↵", "open", t))
                .child(hint("esc", "close", t))
                .child(el().grow(1.0))
                .child(
                    text(format!("{total} chat{}", if total == 1 { "" } else { "s" }))
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
        );

    Dialog::new("quick-switcher", "Jump to chat")
        .open(true)
        .header(false)
        .width(520.0)
        .fit()
        .click_outside(true)
        .child(body)
        .on_close(close_switcher)
        .build(k, layer);
}

fn hint(keys: &str, what: &str, t: &WhatsAppTheme) -> El {
    row()
        .gap(5.0)
        .center_y()
        .child(
            el().h(18.0)
                .px(5.0)
                .radius(4.0)
                .center()
                .fill(t.row_selected)
                .child(text(keys.to_owned()).font(TextStyle::new(11.0, 600.0)).color(t.text_secondary)),
        )
        .child(text(what.to_owned()).font(type_::LABEL).color(t.text_secondary))
}

fn switcher_row(
    s: &AppUiState,
    chat: &ChatSummary,
    selected: bool,
    query: &str,
    t: &WhatsAppTheme,
) -> El {
    let id = chat.id.clone();
    let mut meta = row().gap(6.0).center_y();
    if chat.archived {
        meta = meta.child(text("Archived").font(type_::LABEL).color(t.text_secondary));
    }
    if chat.unread_count > 0 {
        meta = meta.child(
            row()
                .h(18.0)
                .min_w(18.0)
                .px(5.0)
                .radius(9.0)
                .center()
                .fill(t.accent)
                .child(
                    text(chat.unread_count.min(999).to_string())
                        .font(TextStyle::new(11.0, 700.0))
                        .color(t.on_accent),
                ),
        );
    }
    row()
        .key(format!("switcher-{}", chat.id))
        .role("option")
        .label(chat.title.clone())
        .w_full()
        .h(52.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(if selected { t.row_selected } else { Color::default() })
        .hover(if selected { t.row_selected } else { t.tok.hover })
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            // Find by id, never by the row index: the list may have changed.
            let pos = filter_chats_for_switcher(&s.chats, &s.quick_switcher_input.text)
                .iter()
                .position(|c| c.id == id);
            if let Some(pos) = pos {
                switcher_choose(s, pos);
            }
        })
        .child(avatar(
            s,
            &chat.id.0,
            &chat.initials,
            chat.avatar_path.as_deref(),
            chat.kind,
            t,
            34.0,
            AVATAR_SCALE,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(
                    highlighted(&chat.title, &find_ranges(&chat.title, query), TextStyle::new(14.0, 550.0), t.text, t.accent)
                        .truncate(),
                )
                .child(
                    text(chat.last_message_preview.clone())
                        .font(TextStyle::new(12.5, 400.0))
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(meta)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        // Must not panic on a non-boundary range.
        let _ = highlighted("héllo", &[(1, 2), (0, 99)], type_::BODY, Color::default(), Color::default());
    }
}
