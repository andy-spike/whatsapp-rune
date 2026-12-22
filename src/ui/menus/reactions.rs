use rune::{Cursor, El, col, el, icon, row, text};
use rune_kit::{Placement, ScrollBar, glyphs, popover};

use crate::bridge::UiCommand;
use crate::domain::Reaction;
use crate::theme::WhatsAppTheme;
use crate::ui::chat::own_user_id;
use crate::ui::composer::reaction_emoji_picker;
use crate::ui::format::phone_display;
use crate::ui::state::{AppUiState, ComposerEvent};
use crate::ui::typo;
use crate::ui::widgets::{icon_disc, initials_of, photo_avatar};

pub const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

const REACTION_EMOJI: rune::tok::TextStyle = rune::tok::TextStyle::new(19.0, 400.0);

fn close_reactions(s: &mut AppUiState) {
    s.close_reaction_picker();
}

pub(super) fn reaction_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id, expanded)) = s.composer.reaction.picker_target() else {
        return;
    };
    let own = s
        .session
        .own_user_id
        .clone()
        .or_else(|| s.chat.messages.get(chat).and_then(|l| own_user_id(l)));
    let current = s.message(chat, id).and_then(|m| {
        m.reactions
            .iter()
            .find(|r| own.as_ref() == Some(&r.sender_id))
            .map(|r| r.emoji.clone())
    });

    let outgoing = s.message(chat, id).is_some_and(|m| m.outgoing);
    let mut pill = row().gap(0.0).center_y();
    for (i, emoji) in QUICK_REACTIONS.iter().enumerate() {
        let mine = current.as_deref() == Some(*emoji);
        let (c, m) = (chat.clone(), id.clone());
        let send = if mine {
            String::new()
        } else {
            (*emoji).to_owned()
        };
        let mut button = el()
            .key(format!("react-{i}"))
            .size(34.0, 34.0)
            .radius(17.0)
            .center()
            .role("button")
            .label(if mine {
                format!("Remove reaction {emoji}")
            } else {
                format!("React with {emoji}")
            })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text(*emoji).font(REACTION_EMOJI))
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::React {
                    chat: c.clone(),
                    message_id: m.clone(),
                    emoji: send.clone(),
                });
                close_reactions(s);
            });
        if mine {
            button = button.fill(t.row_selected);
        }
        pill = pill.child(button);
    }
    let mut more = el()
        .key("react-more")
        .size(34.0, 34.0)
        .radius(17.0)
        .center()
        .role("button")
        .label(if expanded {
            "Hide all emojis"
        } else {
            "More reactions"
        })
        .help("All emojis")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(icon(&glyphs::PLUS, 15.0).color(if expanded { t.accent } else { t.text_secondary }))
        .on_press(|s: &mut AppUiState| {
            s.composer_step(ComposerEvent::ToggleReactionPickerExpanded);
        });
    if expanded {
        more = more.fill(t.row_selected);
    }
    pill = pill
        .child(more)
        .child(el().w(1.0).h(20.0).mx(3.0).fill(t.separator))
        .child(
            icon_disc(
                "react-close",
                28.0,
                "Close",
                &glyphs::CLOSE,
                12.0,
                t.text_secondary,
            )
            .hover(t.tok.hover)
            .on_press(close_reactions),
        );

    let mut content = col().gap(2.0);
    if expanded {
        content = content.w(352.0);
    }
    content = content.child(pill.padding(4.0).key("reaction-quick-row"));
    if expanded {
        content = content
            .child(rune::rule(1.0, t.separator).key("reaction-picker-rule"))
            .child(reaction_emoji_picker(s, t));
    }
    let surface = popover::raised(&t.kit, content, if expanded { 16.0 } else { 21.0 })
        .key("reaction-picker")
        .role("dialog")
        .label("Reactions")
        .modal(true, close_reactions);
    let placement = if outgoing {
        Placement::TopEnd
    } else {
        Placement::TopStart
    };
    layer.push(popover::anchored(
        &t.kit,
        surface,
        &format!("hover-actions/{id}"),
        placement,
        6.0,
    ));
}

fn close_reaction_details(s: &mut AppUiState) {
    s.close_reaction_details();
}

fn reaction_display_name(s: &AppUiState, reaction: &Reaction) -> String {
    if let Some(name) = reaction
        .sender_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return phone_display(name);
    }
    if let Some(contact) = s.contacts.items.get(&reaction.sender_id) {
        return phone_display(&contact.display_name());
    }
    let raw = reaction.sender_id.as_str();
    let user = raw.split('@').next().unwrap_or(raw);
    if raw.ends_with("@s.whatsapp.net") {
        phone_display(&format!("+{user}"))
    } else {
        user.to_owned()
    }
}

fn reaction_filter_tab(
    key: String,
    label: String,
    selected: bool,
    t: &WhatsAppTheme,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut tab = row()
        .key(key)
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(14.0)
        .role("tab")
        .a11y_selected(selected)
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(text(label).font(typo::LABEL).color(if selected {
            t.accent
        } else {
            t.text_secondary
        }))
        .on_press(on_press);
    if selected {
        tab = tab.fill(t.accent.alpha(0.14));
    }
    tab
}

pub(super) fn reaction_details_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id, selected)) = s.composer.reaction.details() else {
        return;
    };
    let Some(msg) = s.message(chat, id).filter(|m| !m.deleted) else {
        return;
    };
    let reactions: Vec<&Reaction> = msg
        .reactions
        .iter()
        .filter(|r| !r.emoji.is_empty())
        .collect();
    if reactions.is_empty() {
        return;
    }
    let own = s
        .session
        .own_user_id
        .clone()
        .or_else(|| s.chat.messages.get(chat).and_then(|l| own_user_id(l)));
    let mut counts: Vec<(String, usize)> = Vec::new();
    for reaction in &reactions {
        if let Some(entry) = counts
            .iter_mut()
            .find(|(emoji, _)| emoji == &reaction.emoji)
        {
            entry.1 += 1;
        } else {
            counts.push((reaction.emoji.clone(), 1));
        }
    }
    let total = reactions.len();
    let active = selected
        .map(str::to_owned)
        .filter(|emoji| counts.iter().any(|(candidate, _)| candidate == emoji));
    let mut tabs = row()
        .key("reaction-details-tabs")
        .w_full()
        .gap(4.0)
        .px(10.0)
        .py(8.0)
        .flex_wrap();
    let (all_chat, all_id) = (chat.clone(), id.clone());
    tabs = tabs.child(reaction_filter_tab(
        "reaction-filter/all".to_owned(),
        format!("All {total}"),
        active.is_none(),
        t,
        move |s: &mut AppUiState| {
            let _ = (&all_chat, &all_id);
            s.composer_step(ComposerEvent::SetReactionDetailsFilter(None));
        },
    ));
    for (emoji, count) in &counts {
        let (tab_chat, tab_id, tab_emoji) = (chat.clone(), id.clone(), emoji.clone());
        tabs = tabs.child(reaction_filter_tab(
            format!("reaction-filter/{emoji}"),
            format!("{emoji} {count}"),
            active.as_deref() == Some(emoji.as_str()),
            t,
            move |s: &mut AppUiState| {
                let _ = (&tab_chat, &tab_id);
                s.composer_step(ComposerEvent::SetReactionDetailsFilter(Some(
                    tab_emoji.clone(),
                )));
            },
        ));
    }
    let mut list = col()
        .key("reaction-details-list")
        .w_full()
        .gap(2.0)
        .padding(4.0);
    for reaction in reactions.iter().filter(|r| {
        active
            .as_deref()
            .is_none_or(|emoji| r.emoji.as_str() == emoji)
    }) {
        let name = reaction_display_name(s, reaction);
        let mine = own.as_ref() == Some(&reaction.sender_id);
        let avatar_path = s
            .contacts
            .items
            .get(&reaction.sender_id)
            .and_then(|c| c.avatar_path.as_deref());
        let mut info = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(
            text(name.clone())
                .font(typo::ROW_TITLE)
                .color(t.text)
                .truncate(),
        );
        let mut row_el = row()
            .key(format!(
                "reaction-detail/{}/{}/{}",
                id, reaction.sender_id, reaction.emoji
            ))
            .w_full()
            .min_h(48.0)
            .px(8.0)
            .py(5.0)
            .gap(10.0)
            .center_y()
            .radius(8.0);
        if mine {
            info = info.child(
                text("Click to remove")
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .truncate(),
            );
            let (target_chat, target_id) = (chat.clone(), id.clone());
            row_el = row_el
                .role("button")
                .label(format!("Remove your {} reaction", reaction.emoji))
                .focusable(true)
                .press_on_return()
                .hover(t.row_selected)
                .press(t.tok.press)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::React {
                        chat: target_chat.clone(),
                        message_id: target_id.clone(),
                        emoji: String::new(),
                    });
                    s.close_reaction_details();
                });
        }
        list = list.child(
            row_el
                .child(photo_avatar(
                    s,
                    t,
                    reaction.sender_id.as_str(),
                    &initials_of(&name),
                    avatar_path,
                    32.0,
                    2.0,
                ))
                .child(info)
                .child(
                    text(reaction.emoji.clone())
                        .font(REACTION_EMOJI)
                        .color(t.text),
                ),
        );
    }
    let body = col()
        .key("reaction-details-body")
        .w(280.0)
        .gap(0.0)
        .child(tabs)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("reaction-details-scroll")
                .w_full()
                .max_h(260.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .scroll_bar(&t.kit)
                .child(list),
        );
    let surface = popover::raised(&t.kit, body, 14.0)
        .key("reaction-details")
        .role("dialog")
        .label("Reactions")
        .modal(true, close_reaction_details);
    let placement = if msg.outgoing {
        Placement::BottomEnd
    } else {
        Placement::BottomStart
    };
    layer.push(popover::anchored(
        &t.kit,
        surface,
        &format!("reactions/{id}"),
        placement,
        6.0,
    ));
}
