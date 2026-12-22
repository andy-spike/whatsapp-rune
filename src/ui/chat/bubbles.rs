use rune::tok::TextStyle;
use rune::{Color, El, Icon, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::glyphs;

use crate::domain::{ChatId, ContactInfo, MessageItem, MessageKind, QuotedMessage, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    EMOJI_ICON, MESSAGE_TEXT, format_date_divider, is_big_emoji, label_mentions,
};
use crate::ui::state::{
    AppUiState, ComposerEvent, ContextMenuState, ContextMenuTarget, message_selectable,
};
use crate::ui::widgets::{formatted_body_trailing, initials_of, mention_labels, photo_avatar};

use super::cards::{link_preview_card, quote_card};
use super::footer::{FooterTone, footer};
use super::reactions::reactions_row;
use super::rows::RowContext;
use super::sender::{sender_display_name, sender_header};
use super::shell::{
    BubbleBody, TEXT_INSET, TURN_GAP, bubble_shell, forwarded_label, row_gap, row_inset,
};
use super::{META, MORE_ICON, PILL, REPLY_ICON, message_key};

const LINK_PREVIEW_W: f32 = 340.0;
const BIG_EMOJI: TextStyle = TextStyle::new(34.0, 400.0).lh(42.0);

pub fn formatted_preview(s: &AppUiState, msg: &MessageItem) -> String {
    label_mentions(&msg.preview(), &mention_labels(s, msg))
}

pub(super) const GROUP_AVATAR_SIZE: f32 = 28.0;
pub(super) const GROUP_AVATAR_SLOT_W: f32 = 33.0;

pub(super) fn sender_avatar_path<'a>(
    s: &'a AppUiState,
    sender_id: &UserId,
) -> Option<&'a std::path::Path> {
    s.contacts
        .items
        .get(sender_id)
        .and_then(|c| c.avatar_path.as_deref())
        .or_else(|| {
            s.chat_by_str(sender_id.as_str())
                .and_then(|c| c.avatar_path.as_deref())
        })
}

pub(super) fn group_sender_avatar_slot(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    continued: bool,
    selecting: bool,
) -> El {
    if continued {
        return el().w(GROUP_AVATAR_SLOT_W);
    }
    let display_name = {
        let shown = sender_display_name(s, msg);
        if shown.is_empty() {
            s.contacts
                .items
                .get(&msg.sender_id)
                .map(ContactInfo::display_name)
                .unwrap_or_else(|| msg.sender_id.as_str().to_owned())
        } else {
            shown
        }
    };
    let initials = initials_of(&display_name);
    let avatar = photo_avatar(
        s,
        ctx.theme,
        msg.sender_id.as_str(),
        &initials,
        sender_avatar_path(s, &msg.sender_id),
        GROUP_AVATAR_SIZE,
        ctx.scale,
    );
    let mut slot = el()
        .key(format!("sender-avatar/{}", msg.id))
        .w(GROUP_AVATAR_SLOT_W)
        .self_start()
        .child(avatar);
    if !selecting {
        let chat_id = msg.chat_id.clone();
        let sender_id = msg.sender_id.clone();
        slot = slot
            .role("button")
            .label(format!("Open info for {display_name}"))
            .help(display_name)
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut AppUiState| {
                if s.groups
                    .group_info
                    .get(&chat_id)
                    .is_some_and(|g| g.participants.iter().any(|p| p.id == sender_id))
                {
                    s.groups
                        .participant_menu
                        .open((chat_id.clone(), sender_id.clone()));
                } else if s.chat_by_str(sender_id.as_str()).is_some() {
                    s.select_chat(ChatId::new(sender_id.0.clone()));
                }
            });
    }
    slot
}

pub(super) fn date_divider(t: &WhatsAppTheme, ts: i64, now: i64) -> El {
    row()
        .key(format!("day/{ts}"))
        .w_full()
        .center()
        .pt(18.0)
        .pb(2.0)
        .child(
            el().px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(t.header)
                .shadow(1.0, 2.0, Color::BLACK.alpha(0.08))
                .child(
                    text(format_date_divider(ts, now))
                        .font(PILL)
                        .color(t.text_secondary),
                ),
        )
}
pub(super) fn message_row(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let key = message_key(&msg.id);
    let inner = if let MessageKind::System(body) = &msg.kind
        && !msg.deleted
    {
        row().w_full().center().pt(TURN_GAP).px(ctx.pane_px).child(
            el().px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(t.header)
                .max_w(ctx.bubble_max_w)
                .min_w(0.0)
                .shrink()
                .child(
                    text(body.clone())
                        .font(PILL)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full()
                        .min_w(0.0)
                        .align(rune::Align::Center),
                ),
        )
    } else {
        let selecting = s.selection_active_for(&msg.chat_id);
        let selectable = message_selectable(msg);
        let selected = s.is_message_selected(&msg.chat_id, &msg.id);
        let mut stack = col().max_w(ctx.bubble_max_w).min_w(0.0).shrink();
        stack = if msg.outgoing {
            stack.items_end()
        } else {
            stack.self_start()
        };
        stack = stack.child(bubble(
            s,
            msg,
            ctx,
            ctx.is_group && !msg.outgoing && !continued,
            continued,
        ));
        if let Some(reactions) = reactions_row(t, msg, ctx.own, ctx.bubble_max_w) {
            stack = stack.child(reactions);
        }

        let reacting = s.composer.reaction.is_picker_for(&msg.chat_id, &msg.id);
        let actions = (!msg.deleted && !selecting).then(|| {
            let bar = hover_actions(s, t, msg);
            if reacting {
                bar
            } else {
                bar.group_opacity(0.0, 1.0)
            }
        });

        let mut line = row()
            .w_full()
            .pl(row_inset(ctx, msg.outgoing && !selecting))
            .pr(ctx.pane_px)
            .pt(row_gap(continued))
            .gap(6.0)
            .center_y()
            .hover_group();
        if selecting && selectable {
            let (select_chat, select_id) = (msg.chat_id.clone(), msg.id.clone());
            let mut mark = el()
                .key(format!("select/{}", msg.id))
                .size(22.0, 22.0)
                .radius(11.0)
                .center()
                .role("checkbox")
                .label("Select message")
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press({
                    let (chat, id) = (select_chat.clone(), select_id.clone());
                    move |s: &mut AppUiState| {
                        s.toggle_message_selection(&chat, &id);
                    }
                });
            if selected {
                mark = mark
                    .fill(t.accent)
                    .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent));
            } else {
                mark = mark
                    .border(1.5, t.text_secondary.alpha(0.75))
                    .fill(t.header.alpha(0.35));
            }
            line = line
                .role("button")
                .label("Select message")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.toggle_message_selection(&select_chat, &select_id);
                })
                .child(mark);
        }
        if msg.outgoing {
            line = if selecting {
                line.child(el().grow(1.0))
            } else {
                line.justify_end()
            };
            if let Some(bar) = actions {
                line = line.child(bar);
            }
            line.child(stack)
        } else {
            if ctx.is_group {
                line = line.child(group_sender_avatar_slot(s, msg, ctx, continued, selecting));
            }
            line = line.child(stack);
            if let Some(bar) = actions {
                line = line.child(bar);
            }
            line
        }
    };

    if new_day {
        col()
            .key(key)
            .w_full()
            .child(date_divider(t, msg.timestamp, ctx.now))
            .child(inner)
    } else {
        inner.key(key)
    }
}
fn hover_actions(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let chat_react = msg.chat_id.clone();
    let id_react = msg.id.clone();
    let mut quote = QuotedMessage::from_message(
        msg,
        if msg.outgoing {
            "You"
        } else {
            msg.sender_name.as_str()
        },
    );
    quote.preview = formatted_preview(s, msg);
    let chat_more = msg.chat_id.clone();
    let id_more = msg.id.clone();

    let btn = |key: String, glyph: &'static Icon, label: &'static str| {
        el().key(key)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .role("button")
            .label(label)
            .help(label)
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .preserve_focus_on_press(true)
            .child(icon(glyph, 15.0).color(t.text_secondary))
    };

    row()
        .key(format!("hover-actions/{}", msg.id))
        .h(28.0)
        .px(2.0)
        .gap(0.0)
        .center_y()
        .radius(14.0)
        .fill(t.bubble_incoming)
        .border(1.0, t.bubble_border)
        .shadow(
            1.0,
            6.0,
            Color::BLACK.alpha(if t.dark { 0.30 } else { 0.08 }),
        )
        .child(
            btn(format!("hover-react/{}", msg.id), &EMOJI_ICON, "React").on_press(
                move |s: &mut AppUiState| {
                    s.open_reaction_picker(chat_react.clone(), id_react.clone());
                },
            ),
        )
        .child(
            btn(format!("hover-reply/{}", msg.id), &REPLY_ICON, "Reply").on_press(
                move |s: &mut AppUiState| {
                    s.cancel_edit_preserving_draft();
                    s.composer_step(ComposerEvent::SetReply(quote.clone()));
                    s.request_focus_composer();
                },
            ),
        )
        .child(
            btn(format!("hover-more/{}", msg.id), &MORE_ICON, "More actions").on_press(
                move |s: &mut AppUiState, tx: &mut Tx| {
                    let at = tx
                        .press_point()
                        .map_or(PointerPress { x: 200.0, y: 200.0 }, |pt| PointerPress {
                            x: pt.window_x,
                            y: pt.window_y,
                        });
                    s.dialogs.context_menu.open(ContextMenuState {
                        target: ContextMenuTarget::Message {
                            chat_id: chat_more.clone(),
                            message_id: id_more.clone(),
                        },
                        at,
                    });
                },
            ),
        )
}

fn labels_row(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let mut chips = row()
        .key(format!("labels/{}", msg.id))
        .gap(4.0)
        .flex_wrap();
    for label in s
        .labels
        .items
        .iter()
        .filter(|label| msg.label_ids.contains(&label.id))
    {
        let ink = crate::ui::labels::label_color(t, label.color);
        chips = chips.child(
            el().h(18.0)
                .px(6.0)
                .radius(9.0)
                .center()
                .fill(ink.alpha(if t.dark { 0.22 } else { 0.14 }))
                .child(text(label.name.clone()).font(META).color(ink).truncate()),
        );
    }
    chips
}

fn bubble(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    show_sender: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let body = BubbleBody::of(msg);
    let inset = body.header_inset();
    let mut b = bubble_shell(s, msg, ctx, body, continued);
    if show_sender {
        b = b.child(
            sender_header(s, t, msg)
                .px(inset)
                .pt(if inset > 0.0 { 3.0 } else { 0.0 }),
        );
    }
    if msg.forwarded && !msg.deleted {
        b = b.child(forwarded_label(t, msg).px(inset));
    }
    if let Some(quote) = msg.reply_to.as_ref().filter(|_| !msg.deleted) {
        b = b.child(quote_card(s, t, &msg.chat_id, &msg.id, quote, ctx.scale));
    }
    if !msg.deleted && !msg.label_ids.is_empty() {
        b = b.child(labels_row(s, t, msg).px(inset));
    }

    if msg.deleted {
        let label = if msg.outgoing {
            "You deleted this message"
        } else {
            "This message was deleted"
        };
        return b.child(
            row()
                .key(format!("deleted/{}", msg.id))
                .gap(6.0)
                .center_y()
                .child(icon(&glyphs::CIRCLE_X, 14.0).color(t.bubble_meta))
                .child(
                    text(label)
                        .font(MESSAGE_TEXT.italic())
                        .color(t.bubble_meta)
                        .trailing_on_last_line(10.0, footer(s, t, msg, FooterTone::Bubble)),
                ),
        );
    }
    if let (MessageKind::Text(body), false) = (&msg.kind, msg.view_once) {
        let mentions = mention_labels(s, msg);
        let footer = footer(s, t, msg, FooterTone::Bubble);
        if let Some(preview) = msg.link_preview.as_ref() {
            let width = (ctx.bubble_max_w - 2.0 * TEXT_INSET).clamp(180.0, LINK_PREVIEW_W);
            return b.child(
                col()
                    .w(width)
                    .gap(6.0)
                    .child(link_preview_card(s, t, msg, preview, ctx.scale))
                    .child(formatted_body_trailing(t, body, &mentions, Some(footer))),
            );
        }
        if is_big_emoji(body) {
            return b.child(
                text(body.trim().to_owned())
                    .font(BIG_EMOJI)
                    .w_full()
                    .trailing_on_last_line(10.0, footer),
            );
        }
        return b.child(formatted_body_trailing(t, body, &mentions, Some(footer)).min_w(0.0));
    }
    b.child(crate::ui::media::rich_media_body_scaled(
        msg,
        s,
        t,
        ctx.scale,
        ctx.media_max_w,
        |tone| footer(s, t, msg, tone),
    ))
}
