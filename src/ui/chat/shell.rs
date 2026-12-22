use rune::{Color, El, Icon, PointerPress, col, icon, row, text};
use rune_kit::glyphs;

use crate::domain::{MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ContextMenuState, ContextMenuTarget};

use super::META;
use super::rows::RowContext;

pub(super) const RUN_GAP: f32 = 5.0;
pub(super) const TURN_GAP: f32 = 14.0;
pub(super) const BUBBLE_RADIUS: f32 = 12.0;
pub(super) const TEXT_INSET: f32 = 11.0;
pub(super) const MEDIA_INSET: f32 = 4.0;
const REACTION_ROOM: f32 = 8.0;
const TAIL_W: f32 = 8.0;

static TAIL_IN: Icon = Icon {
    name: "wa-tail-in",
    view: 12.0,
    body: r#"<path d="M12 0H2.1C.5 0-.4 1.8.6 3.1L12 12Z" fill="currentColor"/>"#,
};

static TAIL_OUT: Icon = Icon {
    name: "wa-tail-out",
    view: 12.0,
    body: r#"<path d="M0 0H9.9C11.5 0 12.4 1.8 11.4 3.1L0 12Z" fill="currentColor"/>"#,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BubbleBody {
    Text,
    Media,
    Sticker,
}

impl BubbleBody {
    pub(super) fn of(msg: &MessageItem) -> Self {
        if msg.deleted || msg.view_once {
            return Self::Text;
        }
        match &msg.kind {
            MessageKind::Sticker { .. } => Self::Sticker,
            MessageKind::Image { .. } | MessageKind::Video { ptv: false, .. } => Self::Media,
            _ => Self::Text,
        }
    }

    fn inset(self) -> f32 {
        match self {
            Self::Text => TEXT_INSET,
            Self::Media => MEDIA_INSET,
            Self::Sticker => 0.0,
        }
    }

    pub(super) fn header_inset(self) -> f32 {
        match self {
            Self::Media => TEXT_INSET - MEDIA_INSET,
            Self::Text | Self::Sticker => 0.0,
        }
    }
}

pub(super) fn row_gap(continued: bool) -> f32 {
    if continued { RUN_GAP } else { TURN_GAP }
}

pub(super) fn row_inset(ctx: &RowContext<'_>, outgoing: bool) -> f32 {
    if ctx.is_group && !outgoing {
        (ctx.pane_px - 8.0).max(12.0)
    } else {
        ctx.pane_px
    }
}

pub(super) fn bubble_shell(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    body: BubbleBody,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let fill = match (body, msg.outgoing) {
        (BubbleBody::Sticker, _) => t.chat_bg.alpha(0.0),
        (_, true) => t.bubble_outgoing,
        (_, false) => t.bubble_incoming,
    };
    let tailed = !continued && body != BubbleBody::Sticker;
    let r = BUBBLE_RADIUS;
    let corners = match (tailed, msg.outgoing) {
        (true, true) => [r, 0.0, r, r],
        (true, false) => [0.0, r, r, r],
        _ => [r; 4],
    };
    let reacted = !msg.deleted && msg.reactions.iter().any(|r| !r.emoji.is_empty());
    let (top, bottom) = match body {
        BubbleBody::Text => (7.0, 7.0),
        BubbleBody::Media => (MEDIA_INSET, MEDIA_INSET),
        BubbleBody::Sticker => (0.0, 0.0),
    };
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let mut b = col()
        .key(format!("bubble/{}", msg.id))
        .max_w(ctx.bubble_max_w)
        .min_w(0.0)
        .shrink()
        .corners(corners)
        .fill(fill)
        .px(body.inset())
        .pt(top)
        .pb(if reacted { bottom + REACTION_ROOM } else { bottom })
        .gap(4.0)
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.dialogs.context_menu.open(ContextMenuState {
                target: ContextMenuTarget::Message {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                },
                at,
            });
        });
    if body != BubbleBody::Sticker {
        b = b.shadow(
            1.0,
            1.5,
            Color::BLACK.alpha(if t.dark { 0.25 } else { 0.10 }),
        );
    }
    if tailed {
        let tail = |glyph| icon(glyph, TAIL_W).color(fill).a11y_hidden();
        b = b.child(if msg.outgoing {
            tail(&TAIL_OUT).pin(None, Some(0.0), Some(-TAIL_W + 0.5), None)
        } else {
            tail(&TAIL_IN).absolute(-TAIL_W + 0.5, 0.0)
        });
    }
    if s.chat.highlight.is_highlighted(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent);
    } else if s.chat.highlight.is_fading(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent.alpha(0.0));
    }
    b
}

pub(super) fn forwarded_label(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    row()
        .key(format!("forwarded/{}", msg.id))
        .gap(4.0)
        .center_y()
        .child(icon(&glyphs::ARROW_RIGHT, 11.0).color(t.bubble_meta))
        .child(text("Forwarded").font(META.italic()).color(t.bubble_meta))
}
