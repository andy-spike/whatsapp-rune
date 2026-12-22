use std::hash::{Hash, Hasher};

use rune::{El, col, el, row};

use crate::domain::MessageItem;
use crate::ui::state::AppUiState;

use super::bubbles::{date_divider, group_sender_avatar_slot};
use super::footer::{FooterTone, footer};
use super::rows::{RowContext, message_row_version};
use super::message_key;
use super::shell::{BubbleBody, bubble_shell, forwarded_label, row_gap, row_inset};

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
    let inset = BubbleBody::Media.header_inset();
    let mut card = bubble_shell(s, first, ctx, BubbleBody::Media, continued);
    if ctx.is_group && !first.outgoing && !continued {
        card = card.child(
            super::sender::sender_header(s, t, first)
                .px(inset)
                .pt(3.0),
        );
    }
    if first.forwarded {
        card = card.child(forwarded_label(t, first).px(inset));
    }
    let album_max = (ctx.bubble_max_w - 22.0).clamp(160.0, 340.0);
    let tile = ((album_max - 2.0) / 2.0).clamp(72.0, 150.0);
    let mut grid = col().gap(2.0).clip_rounded(9.0);
    for chunk in msgs.chunks(2) {
        let mut line = row().gap(2.0);
        let width = if chunk.len() == 1 {
            2.0 * tile + 2.0
        } else {
            tile
        };
        for msg in chunk {
            line = line.child(crate::ui::media::album_tile(
                msg,
                s,
                t,
                ctx.scale,
                (width, tile),
            ));
        }
        grid = grid.child(line);
    }
    let last = msgs.last().copied().unwrap_or(first);
    card = card.child(
        el().child(grid)
            .child(footer(s, t, last, FooterTone::OnMedia).pin(None, None, Some(6.0), Some(6.0))),
    );
    stack = stack.child(card);
    let mut line = row()
        .w_full()
        .pl(row_inset(ctx, first.outgoing))
        .pr(ctx.pane_px)
        .pt(row_gap(continued))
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
