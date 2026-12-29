use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Cursor, El, GrowthSpec, TextEdit, col, el, icon, memo, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatSummary, MessageId};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ForwardDialogState};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, format_chat_preview, row_surface};

pub fn open_forward_dialog(s: &mut AppUiState, from_chat: ChatId, message_ids: Vec<MessageId>) {
    open_forward_dialog_sources(s, vec![(from_chat, message_ids)]);
}

pub fn open_forward_dialog_sources(
    s: &mut AppUiState,
    sources: Vec<(ChatId, Vec<MessageId>)>,
) {
    let filtered: Vec<(ChatId, Vec<MessageId>)> = sources
        .into_iter()
        .filter_map(|(chat, ids)| {
            let ids: Vec<MessageId> = ids
                .into_iter()
                .filter(|id| s.message(&chat, id).is_none_or(|m| !m.view_once && !m.deleted))
                .collect();
            (!ids.is_empty()).then_some((chat, ids))
        })
        .collect();
    if filtered.is_empty() {
        return;
    }
    let mut query = TextEdit::default();
    query.focused = true;
    s.dialogs.forward_dialog.open(ForwardDialogState {
        sources: filtered,
        query,
        selected: Default::default(),
    });
}

fn close_forward(s: &mut AppUiState) {
    s.dialogs.forward_dialog.close();
}

fn forward_candidate_indices(s: &AppUiState, query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let mut list: Vec<usize> = s
        .chat_list
        .chats
        .iter()
        .enumerate()
        .filter(|(_, chat)| !chat.archived && !chat.locked)
        .filter(|(_, chat)| q.is_empty() || chat.title.to_lowercase().contains(&q))
        .map(|(index, _)| index)
        .collect();
    list.sort_by(|&a, &b| {
        s.chat_list.chats[a]
            .sort_key()
            .cmp(&s.chat_list.chats[b].sort_key())
    });
    list
}

pub fn forward_candidates<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    forward_candidate_indices(s, query)
        .into_iter()
        .filter_map(|index| s.chat_list.chats.get(index))
        .collect()
}

fn submit_forward(s: &mut AppUiState) {
    let Some(fd) = s.dialogs.forward_dialog.take() else {
        return;
    };
    if fd.selected.is_empty() {
        s.dialogs.forward_dialog.open(fd);
        return;
    }
    let mut to: Vec<ChatId> = s
        .chat_list
        .chats
        .iter()
        .filter(|c| fd.selected.contains(&c.id))
        .map(|c| c.id.clone())
        .collect();
    for id in &fd.selected {
        if !to.contains(id) {
            to.push(id.clone());
        }
    }
    let n = to.len();
    let single_chat = fd.sources.len() == 1;
    let single_source = fd
        .sources
        .first()
        .map(|(chat, _)| chat.clone());
    let single_count = fd
        .sources
        .first()
        .map_or(0, |(_, ids)| ids.len());
    for (from_chat, message_ids) in fd.sources {
        s.dispatch(UiCommand::ForwardMessages {
            from: from_chat,
            message_ids,
            to: to.clone(),
        });
    }
    if let Some(from) = &single_source
        && s.selection_active_for(from)
    {
        s.cancel_message_selection();
    }
    s.push_toast(
        if n == 1 && single_chat && single_count == 1 {
            "Message forwarded".to_owned()
        } else if n == 1 {
            "Messages forwarded".to_owned()
        } else {
            format!("Messages forwarded to {n} chats")
        },
        false,
    );
}

pub(super) fn forward_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(fd) = s.dialogs.forward_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let search = TextInput::new(&fd.query)
        .placeholder("Search chats")
        .label("Search chats to forward to")
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(
            |s: &mut AppUiState| match s.dialogs.forward_dialog.state_mut() {
                Some(fd) => &mut fd.query,
                None => &mut s.composer.emoji_search,
            },
        )
        .on_submit(|s: &mut AppUiState, _tx| submit_forward(s))
        .build(k);
    let search_row = row()
        .key("forward-search")
        .w_full()
        .h(48.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .child(icon(&glyphs::SEARCH, 16.0).color(t.text_secondary))
        .child(el().grow(1.0).shrink().min_w(0.0).child(search));

    let candidates = forward_candidate_indices(s, &fd.query.text);
    let mut list = col().key("forward-list").w_full().gap(2.0).px(8.0).pb(8.0);
    if candidates.is_empty() {
        list = list.child(
            el().key("forward-empty").w_full().py(40.0).center().child(
                text("No chats found")
                    .font(typo::UI)
                    .color(t.text_secondary),
            ),
        );
    } else {
        list = list.child(
            el().w_full().px(10.0).pt(10.0).pb(6.0).child(
                text(if fd.query.text.trim().is_empty() {
                    "Recent chats"
                } else {
                    "Chats"
                })
                .font(typo::SECTION)
                .color(t.text_secondary),
            ),
        );
        let candidate_count = candidates.len();
        let mut version_hasher = DefaultHasher::new();
        candidate_count.hash(&mut version_hasher);
        s.chat_list.chats_version.hash(&mut version_hasher);
        fd.query.text.hash(&mut version_hasher);
        for &index in &candidates {
            if let Some(chat) = s.chat_list.chats.get(index) {
                chat.id.hash(&mut version_hasher);
            }
        }
        let version = version_hasher.finish();
        let candidates = Rc::new(candidates);
        let key_candidates = Rc::clone(&candidates);
        let build_candidates = candidates;
        let theme: &'static WhatsAppTheme =
            WhatsAppTheme::cached_with_prefs(t.dark, t.increase_contrast);
        list = list.child(
            col()
                .key("forward-rows")
                .w_full()
                .gap(2.0)
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .virtual_rows(
                    candidate_count,
                    58.0,
                    move |s: &AppUiState, index| -> Cow<'_, str> {
                        match key_candidates
                            .get(index)
                            .and_then(|&chat_index| s.chat_list.chats.get(chat_index))
                        {
                            Some(chat) => Cow::Owned(format!("fwd-{}", chat.id)),
                            None => Cow::Owned(format!("fwd-missing-{index}")),
                        }
                    },
                    move |s: &AppUiState, index| match build_candidates
                        .get(index)
                        .and_then(|&chat_index| s.chat_list.chats.get(chat_index))
                    {
                        Some(chat) => {
                            let checked = s
                                .dialogs
                                .forward_dialog
                                .state()
                                .is_some_and(|fd| fd.selected.contains(&chat.id));
                            let row_key = format!("fwd-{}", chat.id);
                            let row_version = forward_row_version(s, chat, checked, theme);
                            memo(row_key, row_version, || {
                                forward_row(s, chat, checked, theme)
                            })
                        }
                        None => el().h(58.0),
                    },
                ),
        );
    }

    let n = fd.selected.len();
    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(match n {
                0 => "Choose one or more chats".to_owned(),
                1 => "1 chat selected".to_owned(),
                n => format!("{n} chats selected"),
            })
            .font(typo::CAPTION)
            .color(t.text_secondary),
        )
        .child(el().grow(1.0))
        .child(
            el().key("forward-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_forward)
                    .build(k),
            ),
        )
        .child(
            el().key("forward-submit").child(
                Button::new(if n == 0 {
                    "Forward".to_owned()
                } else {
                    format!("Forward ({n})")
                })
                .variant(ButtonVariant::Submit)
                .disabled(n == 0)
                .on_press(submit_forward)
                .build(k),
            ),
        );

    let body = col()
        .w_full()
        .child(rune::rule(1.0, t.separator))
        .child(search_row)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("forward-scroll")
                .w_full()
                .h(380.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        );

    Dialog::new("forward-dialog", "Forward to")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(false)
        .child(body)
        .footer(footer)
        .footer_fill(t.chat_bg)
        .on_close(close_forward)
        .build(k, layer);
}

pub(super) fn selection_mark(checked: bool, t: &WhatsAppTheme) -> El {
    let mark = el().size(20.0, 20.0).radius(10.0).center();
    if checked {
        mark.fill(t.accent)
            .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent))
    } else {
        mark.border(1.5, t.text_secondary.alpha(0.7))
    }
}

fn forward_row_version(
    s: &AppUiState,
    chat: &ChatSummary,
    checked: bool,
    t: &WhatsAppTheme,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    chat.id.hash(&mut hasher);
    (chat.kind == crate::domain::ChatKind::Group).hash(&mut hasher);
    chat.title.hash(&mut hasher);
    chat.initials.hash(&mut hasher);
    chat.avatar_path.hash(&mut hasher);
    if chat.last_mentions.is_empty() {
        chat.last_message_preview.hash(&mut hasher);
    } else {
        format_chat_preview(s, chat).hash(&mut hasher);
    }
    checked.hash(&mut hasher);
    t.dark.hash(&mut hasher);
    t.increase_contrast.hash(&mut hasher);
    s.runtime.image_cache.is_some().hash(&mut hasher);
    hasher.finish()
}

fn forward_row(s: &AppUiState, chat: &ChatSummary, checked: bool, t: &WhatsAppTheme) -> El {
    let id = chat.id.clone();
    let (fill, hover) = row_surface(t, checked);
    let resolved = format_chat_preview(s, chat);
    let subtitle = if resolved.is_empty() {
        " ".to_owned()
    } else {
        resolved
    };
    row()
        .key(format!("fwd-{}", chat.id))
        .role("checkbox")
        .label(chat.title.clone())
        .checked(checked)
        .focusable(true)
        .press_on_return()
        .w_full()
        .h(56.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(fill)
        .hover(hover)
        .press(t.tok.press)
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| {
            s.toggle_forward_target(&id);
        })
        .child(chat_avatar(s, chat, t, 40.0, 2.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(chat.title.clone())
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(selection_mark(checked, t))
}
