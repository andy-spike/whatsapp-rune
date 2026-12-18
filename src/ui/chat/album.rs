use std::hash::{Hash, Hasher};

use rune::{Color, El, PointerPress, col, icon, row, text};
use rune_kit::glyphs;

use crate::domain::MessageItem;
use crate::ui::state::{AppUiState, ContextMenuState, ContextMenuTarget};

use super::bubbles::{date_divider, group_sender_avatar_slot};
use super::footer::footer;
use super::rows::{RowContext, message_row_version};
use super::{META, message_key};

pub(super) fn album_row_version(
    s: &AppUiState,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    0xA1B0u16.hash(&mut h);
    msgs.len().hash(&mut h);
    new_day.hash(&mut h);
    continued.hash(&mut h);
    if new_day {
        (ctx.now / 3600).hash(&mut h);
    }
    for msg in msgs {
        message_row_version(s, msg, ctx, false, false).hash(&mut h);
    }
    h.finish()
}

pub(super) fn album_message_row(
    s: &AppUiState,
    first: &MessageItem,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let key = message_key(&first.id);
    let inner = album_row_content(s, first, msgs, ctx, continued);
    if new_day {
        col()
            .key(key)
            .w_full()
            .child(date_divider(t, first.timestamp, ctx.now))
            .child(inner)
    } else {
        inner.key(key)
    }
}

fn album_row_content(
    s: &AppUiState,
    first: &MessageItem,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let mut stack = col().max_w(ctx.bubble_max_w).min_w(0.0).shrink();
    stack = if first.outgoing {
        stack.items_end()
    } else {
        stack.self_start()
    };
    let fill = if first.outgoing {
        t.bubble_outgoing
    } else {
        t.bubble_incoming
    };
    let chat_id = first.chat_id.clone();
    let message_id = first.id.clone();
    let mut card = col()
        .key(format!("album/{}", first.id))
        .max_w(ctx.bubble_max_w)
        .min_w(0.0)
        .shrink()
        .corners([9.0; 4])
        .fill(fill)
        .px(4.0)
        .pt(4.0)
        .pb(4.0)
        .gap(3.0)
        .shadow(
            1.0,
            1.5,
            Color::BLACK.alpha(if t.dark { 0.25 } else { 0.10 }),
        )
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.dialogs.context_menu.open(ContextMenuState {
                target: ContextMenuTarget::Message {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                },
                at,
            });
        });
    if ctx.is_group && !first.outgoing && !continued {
        card = card.child(super::sender::sender_header(s, t, first));
    }
    if first.forwarded {
        card = card.child(
            row()
                .key(format!("forwarded/{}", first.id))
                .gap(4.0)
                .center_y()
                .child(icon(&glyphs::ARROW_RIGHT, 11.0).color(t.text_secondary))
                .child(
                    text("Forwarded")
                        .font(META.italic())
                        .color(t.text_secondary),
                ),
        );
    }
    let album_max = (ctx.bubble_max_w - 22.0).clamp(160.0, 340.0);
    let tile = ((album_max - 2.0) / 2.0).clamp(72.0, 150.0);
    let mut grid = col().gap(2.0);
    for chunk in msgs.chunks(2) {
        let mut line = row().gap(2.0);
        for msg in chunk {
            line = line.child(crate::ui::media::album_tile(msg, s, t, ctx.scale, tile));
        }
        grid = grid.child(line);
    }
    let last = msgs.last().copied().unwrap_or(first);
    card = card.child(grid).child(footer(s, t, last).self_end());
    stack = stack.child(card);
    let row_pl = if ctx.is_group && !first.outgoing {
        (ctx.pane_px - 8.0).max(12.0)
    } else {
        ctx.pane_px
    };
    let mut line = row()
        .w_full()
        .pl(row_pl)
        .pr(ctx.pane_px)
        .pt(if continued { 2.0 } else { 8.0 })
        .gap(6.0)
        .center_y()
        .hover_group();
    if first.outgoing {
        line = line.justify_end().child(stack);
    } else {
        if ctx.is_group {
            line = line.child(group_sender_avatar_slot(s, first, ctx, continued, false));
        }
        line = line.child(stack);
    }
    line
}
