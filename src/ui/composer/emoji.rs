use std::borrow::Cow;
use crate::ui::widgets::A11yActions;
use std::sync::OnceLock;

use rune::tok::TextStyle;
use rune::{El, TextEdit, col, el, row, text};
use rune_kit::{TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ComposerEvent};
use crate::ui::typo;

use super::actions::insert_emoji;
use super::{SMALL, SMALL_STRONG};

pub const EMOJI_CATEGORIES: [(&str, &str, emojis::Group); 8] = [
    ("Smileys", "😀", emojis::Group::SmileysAndEmotion),
    ("People", "👋", emojis::Group::PeopleAndBody),
    ("Nature", "🐻", emojis::Group::AnimalsAndNature),
    ("Food", "🍔", emojis::Group::FoodAndDrink),
    ("Travel", "✈️", emojis::Group::TravelAndPlaces),
    ("Activities", "⚽", emojis::Group::Activities),
    ("Objects", "💡", emojis::Group::Objects),
    ("Symbols", "🔣", emojis::Group::Symbols),
];

const EMOJI_SEARCH_LIMIT: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum EmojiPickerTarget {
    Composer,
    Reaction,
}

fn emoji_prefix(target: EmojiPickerTarget) -> &'static str {
    match target {
        EmojiPickerTarget::Composer => "composer",
        EmojiPickerTarget::Reaction => "reaction",
    }
}

fn emoji_item_key(target: EmojiPickerTarget, glyph: &str) -> String {
    match target {
        EmojiPickerTarget::Composer => format!("emoji/{glyph}"),
        EmojiPickerTarget::Reaction => format!("reaction/emoji/{glyph}"),
    }
}

fn emoji_search_field(s: &AppUiState, target: EmojiPickerTarget) -> &TextEdit {
    match target {
        EmojiPickerTarget::Composer => &s.composer.emoji_search,
        EmojiPickerTarget::Reaction => &s.composer.reaction_emoji_search,
    }
}

fn emoji_search_field_mut(s: &mut AppUiState, target: EmojiPickerTarget) -> &mut TextEdit {
    match target {
        EmojiPickerTarget::Composer => &mut s.composer.emoji_search,
        EmojiPickerTarget::Reaction => &mut s.composer.reaction_emoji_search,
    }
}

fn emoji_category_index(s: &AppUiState, target: EmojiPickerTarget) -> usize {
    match target {
        EmojiPickerTarget::Composer => s.composer.emoji_category,
        EmojiPickerTarget::Reaction => s.composer.reaction_emoji_category,
    }
}

fn set_emoji_category(s: &mut AppUiState, target: EmojiPickerTarget, index: usize) {
    s.composer_step(ComposerEvent::SelectEmojiCategory {
        reaction: matches!(target, EmojiPickerTarget::Reaction),
        index,
    });
}

fn pick_emoji(s: &mut AppUiState, target: EmojiPickerTarget, glyph: &'static str) {
    match target {
        EmojiPickerTarget::Composer => insert_emoji(s, glyph),
        EmojiPickerTarget::Reaction => {
            let Some((chat, message_id)) = s
                .composer
                .reaction
                .picker_target()
                .map(|(chat, id, _)| (chat.clone(), id.clone()))
            else {
                return;
            };
            s.dispatch(UiCommand::React {
                chat,
                message_id,
                emoji: glyph.to_owned(),
            });
            s.close_reaction_picker();
        }
    }
}

pub(crate) fn reaction_emoji_picker(s: &AppUiState, t: &WhatsAppTheme) -> El {
    emoji_picker_panel(s, t, EmojiPickerTarget::Reaction)
}

fn emoji_picker_panel(s: &AppUiState, t: &WhatsAppTheme, target: EmojiPickerTarget) -> El {
    let prefix = emoji_prefix(target);
    col()
        .key(format!("{prefix}/emoji-body"))
        .instant_changes()
        .w_full()
        .h(380.0)
        .gap(6.0)
        .pt(10.0)
        .child(emoji_picker_content(s, t, target))
}

pub(super) fn emoji_picker_content(
    s: &AppUiState,
    t: &WhatsAppTheme,
    target: EmojiPickerTarget,
) -> El {
    let prefix = emoji_prefix(target);
    let search = TextInput::new(emoji_search_field(s, target))
        .placeholder("Search emoji")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .on_action(move |s: &mut AppUiState, _tx| {
            emoji_search_field_mut(s, target).clear();
        })
        .on_edit(move |s: &mut AppUiState| emoji_search_field_mut(s, target))
        .on_submit(move |s: &mut AppUiState, _tx| {
            let query = emoji_search_field(s, target).text.trim().to_lowercase();
            let category = emoji_category_index(s, target);
            if let Some(first) = emoji_list(&query, category).first().map(|e| e.as_str()) {
                pick_emoji(s, target, first);
            }
        })
        .on_key(move |s: &mut AppUiState, key, _tx| {
            if key.key != rune::Key::Escape {
                return false;
            }
            match target {
                EmojiPickerTarget::Composer => {
                    s.composer_step(ComposerEvent::CloseEmojiPicker);
                    s.composer.emoji_search.clear();
                }
                EmojiPickerTarget::Reaction => s.close_reaction_picker(),
            }
            s.request_focus_composer();
            true
        })
        .build(&t.kit).with_a11y_actions()
        .key(format!("{prefix}/emoji-search"));

    let raw_query = emoji_search_field(s, target).text.trim();
    let query: Cow<'_, str> = if raw_query.is_empty() {
        Cow::Borrowed("")
    } else {
        Cow::Owned(raw_query.to_lowercase())
    };
    let category = emoji_category_index(s, target).min(EMOJI_CATEGORIES.len() - 1);
    let heading = if query.is_empty() {
        EMOJI_CATEGORIES[category].0
    } else {
        "Search results"
    };
    let grid_content_key = format!("{prefix}/emoji-grid-content");

    col()
        .key(format!("{prefix}/emoji-content"))
        .instant_changes()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(row().px(10.0).child(search.grow(1.0)))
        .child(emoji_tabs(query.is_empty(), category, t, target))
        .child(rune::rule(1.0, t.separator))
        .child(
            text(heading)
                .font(SMALL_STRONG)
                .color(t.text_secondary)
                .px(12.0),
        )
        .child(
            col()
                .key(format!("{prefix}/emoji-grid"))
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .pb(8.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(rune::memo(
                    grid_content_key,
                    (
                        category,
                        query.as_ref(),
                        target,
                        t.dark,
                        t.increase_contrast,
                    ),
                    || emoji_grid(&query, category, t, target),
                )),
        )
}

fn emoji_tabs(
    show_selection: bool,
    category: usize,
    t: &WhatsAppTheme,
    target: EmojiPickerTarget,
) -> El {
    let prefix = emoji_prefix(target);
    let mut tabs = row().w_full().justify_between().px(6.0);
    for (i, (label, glyph, _)) in EMOJI_CATEGORIES.iter().enumerate() {
        let selected = show_selection && i == category;
        let underline = el().w(20.0).h(2.0).radius(1.0).fill(if selected {
            t.accent
        } else {
            t.accent.alpha(0.0)
        });
        tabs = tabs.child(
            col()
                .key(format!("{prefix}/emoji-tab/{i}"))
                .center()
                .gap(3.0)
                .size(36.0, 34.0)
                .radius(6.0)
                .hover(t.separator)
                .label(*label)
                .role("tab")
                .focusable(true)
                .press_on_return()
                .opacity(if selected { 1.0 } else { 0.6 })
                .child(text(*glyph).font(TextStyle::new(17.0, 400.0)))
                .child(underline)
                .on_press(move |s: &mut AppUiState| {
                    set_emoji_category(s, target, i);
                }),
        );
    }
    tabs
}

fn category_emojis(category: usize) -> &'static [&'static emojis::Emoji] {
    static CATEGORY_EMOJIS: OnceLock<Vec<Vec<&'static emojis::Emoji>>> = OnceLock::new();
    let groups = CATEGORY_EMOJIS.get_or_init(|| {
        let mut groups = vec![Vec::new(); EMOJI_CATEGORIES.len()];
        for emoji in emojis::iter() {
            if let Some(index) = EMOJI_CATEGORIES
                .iter()
                .position(|(_, _, group)| *group == emoji.group())
            {
                groups[index].push(emoji);
            }
        }
        groups
    });
    &groups[category.min(EMOJI_CATEGORIES.len() - 1)]
}

fn emoji_list(query: &str, category: usize) -> Vec<&'static emojis::Emoji> {
    let category = category.min(EMOJI_CATEGORIES.len() - 1);
    if query.is_empty() {
        category_emojis(category).to_vec()
    } else {
        emojis::iter()
            .filter(|e| e.name().contains(query) || e.shortcodes().any(|c| c.contains(query)))
            .take(EMOJI_SEARCH_LIMIT)
            .collect()
    }
}

fn emoji_grid(query: &str, category: usize, t: &WhatsAppTheme, target: EmojiPickerTarget) -> El {
    let list = emoji_list(query, category);
    if list.is_empty() {
        return row().w_full().px(6.0).child(
            text("No emoji found")
                .font(SMALL)
                .color(t.text_secondary)
                .py(24.0)
                .w_full()
                .center(),
        );
    }
    let mut grid = row().w_full().flex_wrap().px(6.0);
    for e in list {
        let glyph = e.as_str();
        grid = grid.child(
            el().key(emoji_item_key(target, glyph))
                .size(37.0, 37.0)
                .center()
                .radius(8.0)
                .hover(t.separator)
                .label(e.name())
                .role("button")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .child(text(glyph).font(typo::EMOJI_LARGE))
                .on_press(move |s: &mut AppUiState| pick_emoji(s, target, glyph)),
        );
    }
    grid
}
