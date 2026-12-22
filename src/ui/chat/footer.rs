use rune::{Color, El, icon, oklch, row, text};
use rune_kit::glyphs;

use crate::bridge::UiCommand;
use crate::domain::{MessageItem, MessageKind, ReceiptState};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{RETRY_ICON, TICK_DOUBLE, TICK_SINGLE, format_time};
use crate::ui::state::AppUiState;
use crate::ui::typo;

use super::{META, REPLY_ICON};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterTone {
    Bubble,
    OnMedia,
    Floating,
}

pub(super) fn footer(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    tone: FooterTone,
) -> El {
    let ink = match tone {
        FooterTone::Bubble | FooterTone::Floating => t.bubble_meta,
        FooterTone::OnMedia => Color::WHITE,
    };
    let mut f = row().gap(4.0).center_y().h(16.0);
    if msg.edited && !msg.deleted {
        f = f.child(
            text("edited")
                .font(META.italic())
                .color(ink),
        );
    }
    if msg.starred {
        f = f.child(icon(&glyphs::STAR_FILLED, 11.0).color(ink));
    }
    if msg.kept {
        f = f.child(text("kept").font(META.italic()).color(ink));
    }
    let count = s.comment_count(&msg.chat_id, &msg.id);
    let announcement = s.is_announcement_chat(&msg.chat_id);
    if !msg.deleted && !matches!(msg.kind, MessageKind::System(_)) && (announcement || count > 0) {
        let label = match count {
            0 => "Comment".to_owned(),
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        };
        let chat = msg.chat_id.clone();
        let id = msg.id.clone();
        f = f.child(
            row()
                .key(format!("comments-open/{}", msg.id))
                .h(15.0)
                .px(5.0)
                .gap(3.0)
                .center_y()
                .radius(7.5)
                .fill(ink.alpha(0.12))
                .hover(t.row_selected)
                .press(t.tok.press)
                .role("button")
                .label(format!("{label} on this post"))
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.open_comments(chat.clone(), id.clone());
                })
                .child(icon(&REPLY_ICON, 10.0).color(t.link))
                .child(text(label).font(typo::META_STRONG).color(t.link)),
        );
    }
    f = f.child(
        text(format_time(msg.timestamp))
            .font(META)
            .color(ink),
    );
    if msg.outgoing && !msg.deleted && !matches!(msg.kind, MessageKind::Call { .. }) {
        f = f.child(receipt(t, msg, tone, ink));
    }
    match tone {
        FooterTone::Bubble => f,
        FooterTone::OnMedia => f
            .h(20.0)
            .px(7.0)
            .radius(10.0)
            .fill(Color::BLACK.alpha(0.55)),
        FooterTone::Floating => f
            .h(20.0)
            .px(7.0)
            .radius(10.0)
            .fill(if msg.outgoing {
                t.bubble_outgoing
            } else {
                t.bubble_incoming
            }),
    }
}

fn receipt(t: &WhatsAppTheme, msg: &MessageItem, tone: FooterTone, ink: Color) -> El {
    match msg.receipt {
        ReceiptState::Pending => icon(&glyphs::CLOCK, 12.0)
            .color(ink)
            .key(format!("receipt/{}", msg.id))
            .label("Pending"),
        ReceiptState::Sent => icon(&TICK_SINGLE, 16.0).color(ink).label("Sent"),
        ReceiptState::Delivered => icon(&TICK_DOUBLE, 16.0)
            .color(ink)
            .label("Delivered"),
        ReceiptState::Read => icon(&TICK_DOUBLE, 16.0)
            .color(if tone == FooterTone::OnMedia {
                oklch(0.80, 0.12, 232.0)
            } else {
                t.read_tick
            }).label("Read"),
        ReceiptState::Failed => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            row()
                .key(format!("retry/{}", msg.id))
                .gap(3.0)
                .center_y()
                .px(4.0)
                .mr(-4.0)
                .radius(4.0)
                .hover(t.danger.alpha(0.12))
                .role("button")
                .label("Not sent. Retry")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .child(icon(&RETRY_ICON, 12.0).color(t.danger))
                .child(text("Retry").font(typo::META_STRONG).color(t.danger))
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::RetrySend {
                        chat: chat.clone(),
                        message_id: message_id.clone(),
                    });
                })
        }
    }
}
