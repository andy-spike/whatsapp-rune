//! Root view for the WhatsApp Rune desktop client.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use rune::tok::{self, Theme, radius, type_};
use rune::{Color, Cx, El, ScrollSpec, col, el, oklch, row, text};

use crate::state::{ConnectionStatus, Conversation, Message, State};

fn whatsapp_accent(dark: bool) -> Color {
    if dark {
        oklch(0.72, 0.16, 152.0)
    } else {
        oklch(0.56, 0.15, 152.0)
    }
}

fn outgoing_bubble_fill(dark: bool) -> Color {
    if dark {
        oklch(0.31, 0.06, 158.0)
    } else {
        oklch(0.92, 0.05, 148.0)
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = !s.force_light && cx.system_dark();
    let t = tok::theme(dark);
    let accent = whatsapp_accent(dark);

    row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(sidebar(s, t, accent))
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(chat_pane(s, t, accent, dark))
}

fn sidebar(s: &State, t: Theme, accent: Color) -> El {
    let status_dot = el().size(8.0, 8.0).radius(4.0).fill(match s.status {
        ConnectionStatus::Connected => accent,
        ConnectionStatus::Connecting => oklch(0.76, 0.14, 82.0),
        ConnectionStatus::Unlinked => t.text_secondary,
    });

    let status_pill = row()
        .key("status-pill")
        .gap(6.0)
        .px(10.0)
        .h(24.0)
        .radius(12.0)
        .center_y()
        .fill(t.card)
        .child(status_dot)
        .child(
            text(s.status.label())
                .font(type_::SECTION)
                .color(t.text_secondary),
        );

    let header = row()
        .w_full()
        .h(56.0)
        .px(16.0)
        .justify_between()
        .center_y()
        .child(text("WhatsApp").font(type_::TITLE).color(t.text))
        .child(status_pill);

    let mut list = col().key("chat-list").w_full().px(8.0).gap(4.0);
    for chat in &s.conversations {
        let active = chat.id == s.active_chat_id;
        list = list.child(chat_row(chat, active, t, accent));
    }

    col()
        .key("sidebar")
        .w(300.0)
        .h_full()
        .fill(t.bg)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            list.py(8.0)
                .scroll(ScrollSpec::default())
                .grow(1.0)
                .shrink()
                .min_h(0.0),
        )
}

fn chat_row(chat: &Conversation, active: bool, t: Theme, accent: Color) -> El {
    let id = chat.id;

    let avatar = el()
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .fill(if active { accent } else { t.control_off })
        .child(
            text(chat.initials.clone())
                .font(type_::LABEL)
                .color(if active { t.bg } else { t.text }),
        );

    let top = row()
        .w_full()
        .justify_between()
        .center_y()
        .child(text(chat.name.clone()).font(type_::TITLE).color(t.text))
        .child(
            text(chat.last_timestamp().to_string())
                .font(type_::SECTION)
                .color(t.text_secondary),
        );

    let mut bottom = row()
        .w_full()
        .min_w(0.0)
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(
            text(chat.preview().to_string())
                .font(type_::BODY)
                .color(t.text_secondary)
                .grow(1.0)
                .truncate(),
        );

    if chat.unread > 0 {
        bottom = bottom.child(
            el().key(format!("unread-{id}"))
                .px(7.0)
                .h(18.0)
                .radius(9.0)
                .center()
                .fill(accent)
                .child(
                    text(chat.unread.to_string())
                        .font(type_::SECTION)
                        .color(t.bg),
                ),
        );
    }

    row()
        .key(format!("chat-{id}"))
        .role("button")
        .label(chat.name.clone())
        .focusable(true)
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(10.0)
        .center_y()
        .radius(radius::MD)
        .fill(if active { t.card } else { Color::default() })
        .hover(t.hover)
        .press(t.press)
        .on_press(move |s: &mut State| s.select_chat(id))
        .child(avatar)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(top)
                .child(bottom),
        )
}

fn chat_pane(s: &State, t: Theme, accent: Color, dark: bool) -> El {
    let Some(chat) = s.active_chat() else {
        return col()
            .grow(1.0)
            .h_full()
            .center()
            .child(
                text("Select a conversation")
                    .font(type_::TITLE)
                    .color(t.text_secondary),
            );
    };

    let header = row()
        .key("chat-header")
        .w_full()
        .h(56.0)
        .px(20.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .gap(2.0)
                .child(text(chat.name.clone()).font(type_::TITLE).color(t.text))
                .child(
                    text("Local preview — link WhatsApp device to sync live chats")
                        .font(type_::SECTION)
                        .color(t.text_secondary),
                ),
        );

    let mut timeline = col()
        .key("message-timeline")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(10.0);

    for msg in &chat.messages {
        timeline = timeline.child(message_bubble(msg, t, dark));
    }

    let composer = row()
        .key("composer")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .center_y()
        .child(
            row()
                .grow(1.0)
                .h(40.0)
                .px(14.0)
                .radius(radius::LG)
                .center_y()
                .fill(t.card)
                .child(
                    text("Message composer will connect once WhatsApp transport is wired...")
                        .font(type_::BODY)
                        .color(t.text_secondary),
                ),
        )
        .child(
            el().key("send-button")
                .h(40.0)
                .px(16.0)
                .radius(radius::LG)
                .center()
                .fill(accent)
                .child(text("Send").font(type_::LABEL).color(t.bg)),
        );

    col()
        .key("chat-pane")
        .grow(1.0)
        .shrink()
        .h_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            timeline
                .scroll(ScrollSpec::stick_bottom())
                .grow(1.0)
                .shrink()
                .min_h(0.0),
        )
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(composer)
}

fn message_bubble(msg: &Message, t: Theme, dark: bool) -> El {
    let bubble_fill = if msg.outgoing {
        outgoing_bubble_fill(dark)
    } else {
        t.card
    };

    let bubble = col()
        .key(format!("msg-{}", msg.id))
        .max_w(520.0)
        .px(14.0)
        .py(10.0)
        .gap(4.0)
        .radius(radius::LG)
        .fill(bubble_fill)
        .child(text(msg.body.clone()).font(type_::BODY).color(t.text))
        .child(
            row().w_full().justify_end().child(
                text(msg.timestamp.clone())
                    .font(type_::SECTION)
                    .color(t.text_secondary),
            ),
        );

    let line = row().w_full();
    if msg.outgoing {
        line.justify_end().child(bubble)
    } else {
        line.justify_start().child(bubble)
    }
}
