//! Conversation pane & message timeline (owned by Wave 1D).
//!
//! [`chat_pane_view`] is the whole right-hand side: header, timeline and the composer from
//! [`crate::ui::composer`]. Media renderers ([`media_body`]) are public so Wave 2A can swap the
//! placeholder tiles for real thumbnails and players.

use std::path::Path;

use rune::tok::TextStyle;
use rune::{Color, Cx, El, PointerPress, ScrollSpec, Tx, col, el, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Spinner, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatKind, ChatSummary, MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind,
    PresenceState, QuotedMessage, ReceiptState, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::composer::composer_view;
use crate::ui::format::{
    DOCUMENT_ICON, DOWNLOAD_ICON, IMAGE_ICON, INFO_ICON, MESSAGE_TEXT, PAUSE_ICON, PLAY_ICON,
    RETRY_ICON, TICK_DOUBLE, TICK_SINGLE, format_date_divider, format_duration, format_file_size,
    format_last_seen, format_time, now_ts, render_formatted_text, same_local_day,
};
use crate::ui::state::{
    AppUiState, ContextMenuState, ContextMenuTarget, DEFAULT_MESSAGE_PAGE_SIZE, LightboxState,
};

/// Key of the scrolling message list.
pub const TIMELINE_KEY: &str = "chat/timeline";
/// Element the header's search button focuses (the sidebar's search field wrapper).
pub const SEARCH_FOCUS_KEY: &str = "sidebar-search";

const BUBBLE_MAX_W: f32 = 560.0;
const PANE_PX: f32 = 56.0;
const MEDIA_W: f32 = 280.0;

const TITLE: TextStyle = TextStyle::new(15.0, 600.0);
const SUBTITLE: TextStyle = TextStyle::new(12.5, 400.0);
const META: TextStyle = TextStyle::new(11.0, 400.0);
const SENDER: TextStyle = TextStyle::new(12.5, 600.0);
const PILL: TextStyle = TextStyle::new(12.0, 500.0);

/// Message key in the timeline, for `Tx::scroll_into_view`.
pub fn message_key(id: &MessageId) -> String {
    format!("msg/{id}")
}

// ---------------------------------------------------------------------------------------------
// Pane
// ---------------------------------------------------------------------------------------------

pub fn chat_pane_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let Some(chat_id) = s.active_chat.clone() else {
        return empty_state(t);
    };
    let summary = s.active_chat_summary();
    col()
        .key("chat-pane")
        .w_full()
        .h_full()
        .min_h(0.0)
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .child(header(s, t, &chat_id, summary))
        .child(timeline(s, t, &chat_id, summary))
        .child(composer_view(s, t, cx, layer))
}

fn empty_state(t: &WhatsAppTheme) -> El {
    let badge = el()
        .size(88.0, 88.0)
        .radius(44.0)
        .center()
        .fill(t.accent.alpha(0.12))
        .child(icon(&crate::ui::format::SEND_ICON, 40.0).color(t.accent));
    let kbd = |label: &str| {
        el().px(6.0)
            .py(2.0)
            .radius(5.0)
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .child(text(label).font(TextStyle::new(11.5, 600.0)).color(t.text))
    };
    let hint = row()
        .center_y()
        .gap(4.0)
        .child(text("Press").font(SUBTITLE).color(t.text_secondary))
        .child(kbd("Ctrl"))
        .child(kbd("K"))
        .child(
            text("to jump to a chat")
                .font(SUBTITLE)
                .color(t.text_secondary),
        );
    let lock = row()
        .center_y()
        .gap(6.0)
        .child(icon(&glyphs::LOCK, 13.0).color(t.text_secondary))
        .child(
            text("Your personal messages are end-to-end encrypted")
                .font(META)
                .color(t.text_secondary),
        );
    col()
        .key("chat-empty")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .border_sides([0.0, 0.0, 6.0, 0.0], t.accent)
        .center()
        .gap(14.0)
        .padding(32.0)
        .child(col().grow(1.0))
        .child(badge)
        .child(text("WhatsApp for Desktop").font(TextStyle::new(28.0, 300.0)).color(t.text))
        .child(
            text("Send and receive messages from your computer. Your phone stays the source of truth.")
                .font(TextStyle::new(13.5, 400.0))
                .color(t.text_secondary)
                .max_w(420.0)
                .wrap(),
        )
        .child(hint)
        .child(col().grow(1.0))
        .child(lock)
}

// ---------------------------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------------------------

fn header(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
) -> El {
    let k = &t.kit;
    let title = summary.map_or_else(
        || chat_id.as_str().split('@').next().unwrap_or("").to_owned(),
        |c| c.title.clone(),
    );
    let initials = summary.map_or_else(|| initials_of(&title), |c| c.initials.clone());
    let is_group = summary.map_or(chat_id.as_str().ends_with("@g.us"), |c| {
        c.kind == ChatKind::Group
    });
    let (subtitle, live) = header_subtitle(s, chat_id, summary, is_group);

    let mut info = col()
        .grow(1.0)
        .shrink()
        .gap(1.0)
        .child(text(title).font(TITLE).color(t.text).truncate());
    if !subtitle.is_empty() {
        info = info.child(
            text(subtitle)
                .key("chat/subtitle")
                .font(SUBTITLE)
                .color(if live { t.accent } else { t.text_secondary })
                .truncate(),
        );
    }
    let toggle_info = move |s: &mut AppUiState| toggle_info_drawer(s, is_group);
    let identity = row()
        .key("chat/identity")
        .grow(1.0)
        .shrink()
        .center_y()
        .gap(12.0)
        .cursor(rune::Cursor::Pointer)
        .on_press(toggle_info)
        .child(avatar(t, chat_id.as_str(), &initials, 40.0))
        .child(info);

    let search = IconButton::new(&glyphs::SEARCH)
        .variant(IconButtonVariant::GhostMuted)
        .label("Search in chat")
        .on_press_tx(|s: &mut AppUiState, tx| {
            let query = s.search_input.text.clone();
            if !query.trim().is_empty() {
                let chat = s.active_chat.clone();
                s.trigger_search(query, chat);
            }
            tx.focus(SEARCH_FOCUS_KEY, false);
        })
        .build(k)
        .key("chat/search");
    let info_button = IconButton::new(&INFO_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label(if is_group {
            "Group info"
        } else {
            "Contact info"
        })
        .pressed(s.info_drawer_open)
        .on_press(toggle_info)
        .build(k)
        .key("chat/info-toggle");

    row()
        .key("chat/header")
        .w_full()
        .h(60.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(identity)
        .child(search)
        .child(info_button)
}

/// Flips the info drawer, fetching group metadata as it opens.
pub fn toggle_info_drawer(s: &mut AppUiState, is_group: bool) {
    s.info_drawer_open = !s.info_drawer_open;
    if s.info_drawer_open
        && is_group
        && let Some(chat) = s.active_chat.clone()
    {
        s.dispatch(UiCommand::FetchGroupInfo { chat });
    }
}

/// The header's second line and whether it is live activity (drawn in the accent colour).
pub fn header_subtitle(
    s: &AppUiState,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
    is_group: bool,
) -> (String, bool) {
    let presence = s.presences.get(chat_id).copied();
    let typing = summary.map(|c| c.typing_users.as_slice()).unwrap_or(&[]);
    if !typing.is_empty() {
        let verb = if presence == Some(PresenceState::Recording) {
            "recording audio…"
        } else {
            "typing…"
        };
        if !is_group {
            return (verb.into(), true);
        }
        let names = match typing {
            [one] => format!("{one} is"),
            [a, b] => format!("{a} and {b} are"),
            [a, rest @ ..] => format!("{a} and {} others are", rest.len()),
            [] => unreachable!(),
        };
        return (format!("{names} {verb}"), true);
    }
    match presence {
        Some(PresenceState::Composing) if !is_group => return ("typing…".into(), true),
        Some(PresenceState::Recording) if !is_group => return ("recording audio…".into(), true),
        _ => {}
    }
    if is_group {
        return match s.group_info.get(chat_id) {
            Some(info) => {
                let mut names: Vec<String> = info
                    .participants
                    .iter()
                    .take(5)
                    .map(|p| {
                        p.name.clone().unwrap_or_else(|| {
                            p.id.as_str().split('@').next().unwrap_or("").to_owned()
                        })
                    })
                    .collect();
                if info.participants.len() > 5 {
                    names.push(format!("+{} more", info.participants.len() - 5));
                }
                if names.is_empty() {
                    ("No participants".into(), false)
                } else {
                    (
                        format!(
                            "{} participants · {}",
                            info.participants.len(),
                            names.join(", ")
                        ),
                        false,
                    )
                }
            }
            None => ("Click here for group info".into(), false),
        };
    }
    match presence {
        Some(PresenceState::Available) => ("online".into(), false),
        Some(PresenceState::LastSeen(ts)) => (format_last_seen(ts, now_ts()), false),
        _ => (String::new(), false),
    }
}

fn initials_of(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A stable, legible colour per participant (group sender names, quote bars, avatars).
pub fn identity_color(t: &WhatsAppTheme, id: &str) -> Color {
    const HUES: [f32; 10] = [
        20.0, 48.0, 85.0, 140.0, 175.0, 205.0, 240.0, 275.0, 310.0, 340.0,
    ];
    let hue = HUES[(hash(id) % HUES.len() as u64) as usize];
    if t.dark {
        oklch(0.78, 0.12, hue)
    } else {
        oklch(0.50, 0.15, hue)
    }
}

fn avatar(t: &WhatsAppTheme, id: &str, initials: &str, size: f32) -> El {
    let tint = identity_color(t, id);
    el().size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(tint.alpha(0.22))
        .child(
            text(initials.to_owned())
                .font(TextStyle::new(size * 0.38, 600.0))
                .color(tint),
        )
}

// ---------------------------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------------------------

fn timeline(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
) -> El {
    let msgs = s.messages.get(chat_id).map(Vec::as_slice).unwrap_or(&[]);
    let is_group = summary.map_or(chat_id.as_str().ends_with("@g.us"), |c| {
        c.kind == ChatKind::Group
    });
    let own = own_user_id(msgs);
    let now = now_ts();
    let has_more = s.has_more.get(chat_id).copied();

    let mut list = col().key("chat/messages").w_full().pt(12.0).pb(16.0);
    if msgs.is_empty() && has_more.is_none() {
        list = list.child(
            row()
                .w_full()
                .py(40.0)
                .center()
                .child(Spinner::new().build(&t.kit)),
        );
    } else if has_more != Some(false) && !msgs.is_empty() {
        list = list.child(load_older(s, t, chat_id));
    } else {
        list = list.child(encryption_notice(t));
    }

    for (i, msg) in msgs.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| &msgs[j]);
        let new_day = prev.is_none_or(|p| !same_local_day(p.timestamp, msg.timestamp));
        if new_day {
            list = list.child(date_divider(t, msg.timestamp, now));
        }
        let continued = !new_day
            && prev.is_some_and(|p| {
                p.sender_id == msg.sender_id
                    && p.outgoing == msg.outgoing
                    && !matches!(p.kind, MessageKind::System(_))
                    && msg.timestamp - p.timestamp < 15 * 60
            });
        list = list.child(message_row(s, t, msg, is_group, continued, own.as_ref()));
    }

    col()
        .key(TIMELINE_KEY)
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::stick_bottom())
        .child(list)
}

fn load_older(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let slot = row().key("chat/older").w_full().h(40.0).center();
    if s.loading_older.contains(chat_id) {
        return slot.child(Spinner::new().size(18.0).build(&t.kit));
    }
    let chat = chat_id.clone();
    slot.child(
        Button::new("Load older messages")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState| s.request_older_messages(&chat))
            .build(&t.kit)
            .key("chat/load-older"),
    )
}

fn encryption_notice(t: &WhatsAppTheme) -> El {
    row().w_full().center().pb(8.0).child(
        row()
            .key("chat/e2e")
            .max_w(420.0)
            .px(12.0)
            .py(6.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .fill(t.warning.alpha(if t.dark { 0.14 } else { 0.16 }))
            .child(icon(&glyphs::LOCK, 12.0).color(t.text_secondary))
            .child(
                text(
                    "Messages are end-to-end encrypted. No one outside of this chat can read them.",
                )
                .font(META)
                .color(t.text_secondary)
                .wrap()
                .shrink(),
            ),
    )
}

fn date_divider(t: &WhatsAppTheme, ts: i64, now: i64) -> El {
    row()
        .key(format!("day/{ts}"))
        .w_full()
        .center()
        .py(10.0)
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

/// Our own user id, learned from any outgoing message.
pub fn own_user_id(msgs: &[MessageItem]) -> Option<UserId> {
    msgs.iter()
        .find(|m| m.outgoing && !m.sender_id.as_str().is_empty())
        .map(|m| m.sender_id.clone())
}

fn message_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    is_group: bool,
    continued: bool,
    own: Option<&UserId>,
) -> El {
    let key = message_key(&msg.id);
    if let MessageKind::System(body) = &msg.kind
        && !msg.deleted
    {
        return row().key(key).w_full().center().py(6.0).px(PANE_PX).child(
            el().px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(t.header)
                .max_w(BUBBLE_MAX_W)
                .child(text(body.clone()).font(PILL).color(t.text_secondary).wrap()),
        );
    }

    let mut stack = col().max_w(BUBBLE_MAX_W).shrink();
    stack = if msg.outgoing {
        stack.items_end()
    } else {
        stack.self_start()
    };
    stack = stack.child(bubble(
        s,
        t,
        msg,
        is_group && !msg.outgoing && !continued,
        continued,
    ));
    if let Some(reactions) = reactions_row(t, msg, own) {
        stack = stack.child(reactions);
    }

    let mut line = row()
        .key(key)
        .w_full()
        .px(PANE_PX)
        .pt(if continued { 2.0 } else { 8.0 });
    if msg.outgoing {
        line = line.justify_end();
    }
    line.child(stack)
}

fn bubble(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    show_sender: bool,
    continued: bool,
) -> El {
    let sticker = matches!(msg.kind, MessageKind::Sticker { .. }) && !msg.deleted;
    let fill = if sticker {
        t.chat_bg.alpha(0.0)
    } else if msg.outgoing {
        t.bubble_outgoing
    } else {
        t.bubble_incoming
    };
    // The first bubble of a run gets a squared corner on the sender's side.
    let corners = match (continued, msg.outgoing) {
        (false, true) => [9.0, 2.0, 9.0, 9.0],
        (false, false) => [2.0, 9.0, 9.0, 9.0],
        _ => [9.0; 4],
    };
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let mut b = col()
        .key(format!("bubble/{}", msg.id))
        .shrink()
        .corners(corners)
        .fill(fill)
        .px(9.0)
        .pt(6.0)
        .pb(5.0)
        .gap(3.0)
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.context_menu = Some(ContextMenuState {
                target: ContextMenuTarget::Message {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                },
                at,
            });
        });
    if !sticker {
        b = b.shadow(
            1.0,
            1.5,
            Color::BLACK.alpha(if t.dark { 0.25 } else { 0.10 }),
        );
    }
    if s.highlighted_message.as_ref() == Some(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent);
    }
    if show_sender {
        b = b.child(
            text(msg.sender_name.clone())
                .key(format!("sender/{}", msg.id))
                .font(SENDER)
                .color(identity_color(t, msg.sender_id.as_str()))
                .truncate(),
        );
    }
    if let Some(quote) = msg.reply_to.as_ref().filter(|_| !msg.deleted) {
        b = b.child(quote_card(t, &msg.chat_id, &msg.id, quote));
    }

    let footer = footer(t, msg);
    if msg.deleted {
        let label = if msg.outgoing {
            "You deleted this message"
        } else {
            "This message was deleted"
        };
        return b.child(
            row()
                .key(format!("deleted/{}", msg.id))
                .gap(10.0)
                .items_end()
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .shrink()
                        .child(icon(&glyphs::CIRCLE_X, 14.0).color(t.text_secondary))
                        .child(
                            text(label)
                                .font(MESSAGE_TEXT.italic())
                                .color(t.text_secondary),
                        ),
                )
                .child(footer),
        );
    }
    match &msg.kind {
        // Short single-line text sits beside its timestamp, as on the phone.
        MessageKind::Text(body) if body.chars().count() <= 40 && !body.contains('\n') => b.child(
            row()
                .gap(10.0)
                .items_end()
                .child(formatted(t, body).shrink())
                .child(footer.mb(-1.0)),
        ),
        MessageKind::Text(body) => b.child(formatted(t, body)).child(footer.self_end()),
        _ => b
            .child(crate::ui::media::rich_media_body(msg, s, t))
            .child(footer.self_end()),
    }
}

fn formatted(t: &WhatsAppTheme, body: &str) -> El {
    render_formatted_text(body, t.text, t.link, t.text.alpha(0.09))
}

fn quote_card(
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    msg_id: &MessageId,
    quote: &QuotedMessage,
) -> El {
    let bar_color = identity_color(t, &quote.sender_name);
    let chat = chat_id.clone();
    let target = quote.message_id.clone();
    row()
        .key(format!("quote/{msg_id}"))
        .w_full()
        .min_w(160.0)
        .corners([6.0; 4])
        .clip_rounded(6.0)
        .fill(t.text.alpha(0.06))
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(move |s: &mut AppUiState, tx| jump_to_message(s, tx, &chat, &target))
        .child(el().w(4.0).fill(bar_color))
        .child(
            col()
                .shrink()
                .px(8.0)
                .py(5.0)
                .gap(1.0)
                .child(
                    text(quote.sender_name.clone())
                        .font(SENDER)
                        .color(bar_color)
                        .truncate(),
                )
                .child(
                    text(quote.preview.clone())
                        .font(TextStyle::new(12.5, 400.0))
                        .color(t.text_secondary)
                        .max_lines(2),
                ),
        )
}

/// Highlights `message_id`, scrolling to it when loaded and fetching its page otherwise.
pub fn jump_to_message(s: &mut AppUiState, tx: &mut Tx, chat: &ChatId, message_id: &MessageId) {
    s.highlighted_message = Some(message_id.clone());
    let loaded = s
        .messages
        .get(chat)
        .is_some_and(|list| list.iter().any(|m| &m.id == message_id));
    if loaded {
        tx.scroll_into_view(message_key(message_id));
    } else {
        s.dispatch(UiCommand::LoadMessagesAround {
            chat: chat.clone(),
            message_id: message_id.clone(),
            limit: DEFAULT_MESSAGE_PAGE_SIZE,
        });
    }
}

fn footer(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let mut f = row().gap(3.0).center_y().h(15.0);
    if msg.edited && !msg.deleted {
        f = f.child(
            text("edited")
                .font(META.italic())
                .color(t.bubble_meta)
                .mr(2.0),
        );
    }
    if msg.starred {
        f = f.child(icon(&glyphs::STAR_FILLED, 11.0).color(t.bubble_meta));
    }
    f = f.child(
        text(format_time(msg.timestamp))
            .font(META)
            .color(t.bubble_meta),
    );
    if msg.outgoing && !msg.deleted {
        f = f.child(receipt(t, msg));
    }
    f
}

fn receipt(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    match msg.receipt {
        ReceiptState::Pending => icon(&glyphs::CLOCK, 12.0)
            .color(t.bubble_meta)
            .key(format!("receipt/{}", msg.id))
            .label("Pending"),
        ReceiptState::Sent => icon(&TICK_SINGLE, 16.0).color(t.bubble_meta).label("Sent"),
        ReceiptState::Delivered => icon(&TICK_DOUBLE, 16.0)
            .color(t.bubble_meta)
            .label("Delivered"),
        ReceiptState::Read => icon(&TICK_DOUBLE, 16.0).color(t.read_tick).label("Read"),
        ReceiptState::Failed => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            row()
                .key(format!("retry/{}", msg.id))
                .gap(3.0)
                .center_y()
                .px(4.0)
                .radius(4.0)
                .hover(t.danger.alpha(0.12))
                .role("button")
                .label("Not sent. Retry")
                .cursor(rune::Cursor::Pointer)
                .child(icon(&RETRY_ICON, 12.0).color(t.danger))
                .child(
                    text("Retry")
                        .font(TextStyle::new(11.0, 600.0))
                        .color(t.danger),
                )
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::RetrySend {
                        chat: chat.clone(),
                        message_id: message_id.clone(),
                    });
                })
        }
    }
}

/// `(emoji, count, includes ours)` in first-reacted order.
pub fn aggregate_reactions(msg: &MessageItem, own: Option<&UserId>) -> Vec<(String, usize, bool)> {
    let mut out: Vec<(String, usize, bool)> = Vec::new();
    for r in msg.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        let mine = own.is_some_and(|o| o == &r.sender_id);
        match out.iter_mut().find(|(e, ..)| e == &r.emoji) {
            Some(entry) => {
                entry.1 += 1;
                entry.2 |= mine;
            }
            None => out.push((r.emoji.clone(), 1, mine)),
        }
    }
    out
}

fn reactions_row(t: &WhatsAppTheme, msg: &MessageItem, own: Option<&UserId>) -> Option<El> {
    let agg = aggregate_reactions(msg, own);
    if agg.is_empty() || msg.deleted {
        return None;
    }
    let mut pills = row().gap(4.0).mt(-4.0).px(8.0);
    for (emoji, count, mine) in agg {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let send = if mine { String::new() } else { emoji.clone() };
        let mut pill = row()
            .key(format!("reaction/{}/{emoji}", msg.id))
            .h(24.0)
            .px(7.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(t.header)
            .border(
                1.0,
                if mine {
                    t.accent.alpha(0.7)
                } else {
                    t.bubble_border
                },
            )
            .shadow(1.0, 2.0, Color::BLACK.alpha(0.08))
            .hover(t.row_selected)
            .role("button")
            .label(if mine {
                format!("Remove your {emoji} reaction")
            } else {
                format!("React with {emoji}")
            })
            .child(text(emoji.clone()).font(TextStyle::new(13.0, 400.0)))
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::React {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    emoji: send.clone(),
                });
            });
        if count > 1 {
            pill = pill.child(text(count.to_string()).font(META).color(t.text_secondary));
        }
        pills = pills.child(pill);
    }
    Some(pills)
}

// ---------------------------------------------------------------------------------------------
// Media
// ---------------------------------------------------------------------------------------------

/// The body of a media message: a tile or card plus its caption. Placeholders until Wave 2A
/// adds thumbnails and players; every action already goes through state/commands.
pub fn media_body(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem) -> El {
    match &msg.kind {
        MessageKind::Image { media, caption } => with_caption(
            t,
            image_tile(t, msg, media, caption.clone(), false, None),
            caption,
        ),
        MessageKind::Video {
            media,
            caption,
            duration_secs,
        } => with_caption(
            t,
            image_tile(t, msg, media, caption.clone(), true, *duration_secs),
            caption,
        ),
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => audio_card(s, t, msg, media, *duration_secs, *ptt, waveform),
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => with_caption(t, document_card(t, msg, media, file_name), caption),
        MessageKind::Sticker { media } => sticker_tile(t, msg, media),
        MessageKind::Text(body) | MessageKind::System(body) => formatted(t, body),
    }
}

fn with_caption(t: &WhatsAppTheme, tile: El, caption: &Option<String>) -> El {
    let mut c = col().gap(5.0).child(tile);
    if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
        c = c.child(formatted(t, caption).max_w(MEDIA_W));
    }
    c
}

fn download(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.dispatch(UiCommand::DownloadMedia {
            chat: chat.clone(),
            message_id: message_id.clone(),
        })
    }
}

fn open_local(path: &Path) {
    #[cfg(not(test))]
    let _ = open::that_detached(path);
    #[cfg(test)]
    let _ = path;
}

/// A round control centred on a tile: download, progress, retry or play.
fn status_disc(
    t: &WhatsAppTheme,
    msg: &MessageItem,
    media: &MediaMeta,
    ready_icon: Option<&'static rune::Icon>,
) -> Option<El> {
    let disc = || {
        el().size(44.0, 44.0)
            .radius(22.0)
            .center()
            .fill(Color::BLACK.alpha(0.45))
    };
    match &media.status {
        MediaStatus::Downloading(p) => Some(
            col()
                .center()
                .gap(4.0)
                .child(disc().child(Spinner::new().size(20.0).color(Color::WHITE).build(&t.kit)))
                .child(
                    text(format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0))
                        .font(META)
                        .color(Color::WHITE),
                ),
        ),
        MediaStatus::Failed(_) => Some(
            disc()
                .key(format!("media-retry/{}", msg.id))
                .role("button")
                .label("Retry download")
                .child(icon(&RETRY_ICON, 20.0).color(Color::WHITE))
                .on_press(download(msg)),
        ),
        MediaStatus::Ready if media.local_path.is_some() => {
            ready_icon.map(|i| disc().child(icon(i, 20.0).color(Color::WHITE)))
        }
        _ => {
            let size = media.size_bytes.map(format_file_size).unwrap_or_default();
            Some(
                row()
                    .key(format!("media-download/{}", msg.id))
                    .role("button")
                    .label("Download")
                    .h(34.0)
                    .px(12.0)
                    .gap(6.0)
                    .center_y()
                    .radius(17.0)
                    .fill(Color::BLACK.alpha(0.45))
                    .child(icon(&DOWNLOAD_ICON, 16.0).color(Color::WHITE))
                    .child(text(size).font(PILL).color(Color::WHITE))
                    .on_press(download(msg)),
            )
        }
    }
}

fn tile_size(media: &MediaMeta, max_w: f32) -> (f32, f32) {
    match (media.width, media.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let w_pts = max_w.min(w as f32).max(160.0);
            (w_pts, (w_pts * h as f32 / w as f32).clamp(100.0, 340.0))
        }
        _ => (max_w, max_w * 0.66),
    }
}

fn image_tile(
    t: &WhatsAppTheme,
    msg: &MessageItem,
    media: &MediaMeta,
    caption: Option<String>,
    video: bool,
    duration: Option<u32>,
) -> El {
    let (w, h) = tile_size(media, MEDIA_W);
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(w, h)
        .radius(6.0)
        .clip_rounded(6.0)
        .center()
        .fill(t.text.alpha(0.07));
    tile = match status_disc(t, msg, media, video.then_some(&PLAY_ICON)) {
        Some(disc) => tile.child(disc),
        None => tile.child(icon(&IMAGE_ICON, 36.0).color(t.text_secondary.alpha(0.6))),
    };
    if video && let Some(secs) = duration {
        tile = tile.child(
            row()
                .pin(Some(8.0), None, None, Some(6.0))
                .gap(4.0)
                .center_y()
                .child(icon(&PLAY_ICON, 10.0).color(Color::WHITE))
                .child(text(format_duration(secs)).font(META).color(Color::WHITE)),
        );
    }
    if let (MediaStatus::Ready, Some(path)) = (&media.status, media.local_path.clone()) {
        let chat_id = msg.chat_id.clone();
        let message_id = msg.id.clone();
        tile = tile
            .role("button")
            .label(if video { "Play video" } else { "View photo" })
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut AppUiState| {
                if video {
                    open_local(&path);
                } else {
                    s.lightbox = Some(LightboxState {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        path: path.clone(),
                        caption: caption.clone(),
                    });
                }
            });
    }
    tile
}

fn sticker_tile(t: &WhatsAppTheme, msg: &MessageItem, media: &MediaMeta) -> El {
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(140.0, 140.0)
        .radius(12.0)
        .center()
        .fill(t.text.alpha(0.05));
    tile = match status_disc(t, msg, media, None) {
        Some(disc) => tile.child(disc),
        None => tile.child(text("Sticker").font(PILL).color(t.text_secondary)),
    };
    tile
}

/// Resamples `waveform` (0..=100) to `bars` heights, or a gentle pseudo-wave when empty.
pub fn waveform_bars(waveform: &[u8], bars: usize, seed: &str) -> Vec<f32> {
    if waveform.is_empty() {
        let h = hash(seed);
        return (0..bars)
            .map(|i| 0.25 + 0.5 * (((h >> (i % 60)) & 7) as f32 / 7.0))
            .collect();
    }
    (0..bars)
        .map(|i| {
            let a = i * waveform.len() / bars;
            let b = ((i + 1) * waveform.len() / bars)
                .max(a + 1)
                .min(waveform.len());
            let peak = waveform[a..b].iter().copied().max().unwrap_or(0);
            (f32::from(peak.min(100)) / 100.0).max(0.08)
        })
        .collect()
}

fn audio_card(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    media: &MediaMeta,
    duration: Option<u32>,
    ptt: bool,
    waveform: &[u8],
) -> El {
    let playing = s
        .playing_audio
        .as_ref()
        .is_some_and(|(c, m)| c == &msg.chat_id && m == &msg.id);
    let ready = matches!(media.status, MediaStatus::Ready) && media.local_path.is_some();
    let button = el()
        .key(format!("audio-play/{}", msg.id))
        .size(36.0, 36.0)
        .radius(18.0)
        .center()
        .role("button");
    let button = match &media.status {
        MediaStatus::Downloading(_) => button.child(Spinner::new().size(18.0).build(&t.kit)),
        _ if ready => {
            let chat = msg.chat_id.clone();
            let id = msg.id.clone();
            button
                .label(if playing { "Pause" } else { "Play" })
                .child(
                    icon(if playing { &PAUSE_ICON } else { &PLAY_ICON }, 22.0)
                        .color(t.text_secondary),
                )
                .on_press(move |s: &mut AppUiState| {
                    let this = (chat.clone(), id.clone());
                    s.playing_audio = if s.playing_audio.as_ref() == Some(&this) {
                        None
                    } else {
                        Some(this)
                    };
                })
        }
        _ => button
            .label("Download")
            .border(1.5, t.text_secondary.alpha(0.6))
            .child(icon(&DOWNLOAD_ICON, 18.0).color(t.text_secondary))
            .on_press(download(msg)),
    };
    let tint = if playing {
        t.accent
    } else {
        t.text_secondary.alpha(0.75)
    };
    let mut wave = row().h(26.0).gap(2.0).center_y();
    for amp in waveform_bars(waveform, 36, msg.id.as_str()) {
        wave = wave.child(el().w(2.5).h(3.0 + 21.0 * amp).radius(1.25).fill(tint));
    }
    let length = duration
        .map(format_duration)
        .unwrap_or_else(|| "--:--".into());
    let mut card = row()
        .key(format!("audio/{}", msg.id))
        .w(MEDIA_W)
        .gap(8.0)
        .center_y()
        .py(2.0);
    if ptt {
        card = card.child(
            el().size(40.0, 40.0)
                .radius(20.0)
                .center()
                .fill(t.accent.alpha(0.18))
                .child(icon(&glyphs::MIC, 18.0).color(t.accent)),
        );
    }
    card.child(button).child(
        col()
            .grow(1.0)
            .shrink()
            .gap(2.0)
            .child(wave)
            .child(text(length).font(META).color(t.bubble_meta)),
    )
}

fn document_card(t: &WhatsAppTheme, msg: &MessageItem, media: &MediaMeta, file_name: &str) -> El {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "FILE".into());
    let mut meta = vec![ext.clone()];
    if let Some(size) = media.size_bytes {
        meta.push(format_file_size(size));
    }
    let trailing = match &media.status {
        MediaStatus::Downloading(p) => text(format!("{:.0}%", p.clamp(0.0, 1.0) * 100.0))
            .font(META)
            .color(t.text_secondary),
        MediaStatus::Ready if media.local_path.is_some() => el(),
        MediaStatus::Failed(_) => el()
            .key(format!("media-retry/{}", msg.id))
            .size(32.0, 32.0)
            .radius(16.0)
            .center()
            .role("button")
            .label("Retry download")
            .child(icon(&RETRY_ICON, 16.0).color(t.danger))
            .on_press(download(msg)),
        _ => el()
            .key(format!("media-download/{}", msg.id))
            .size(32.0, 32.0)
            .radius(16.0)
            .center()
            .border(1.5, t.text_secondary.alpha(0.6))
            .role("button")
            .label("Download")
            .child(icon(&DOWNLOAD_ICON, 16.0).color(t.text_secondary))
            .on_press(download(msg)),
    };
    let mut card = row()
        .key(format!("document/{}", msg.id))
        .w(MEDIA_W)
        .gap(10.0)
        .center_y()
        .padding(8.0)
        .radius(6.0)
        .fill(t.text.alpha(0.06))
        .child(
            col()
                .size(36.0, 42.0)
                .radius(4.0)
                .center()
                .gap(1.0)
                .fill(t.accent.alpha(0.16))
                .child(icon(&DOCUMENT_ICON, 18.0).color(t.accent))
                .child(
                    text(ext.chars().take(4).collect::<String>())
                        .font(TextStyle::new(8.0, 700.0))
                        .color(t.accent),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(
                    text(file_name.to_owned())
                        .font(TextStyle::new(13.5, 500.0))
                        .color(t.text)
                        .truncate_middle(),
                )
                .child(text(meta.join(" · ")).font(META).color(t.bubble_meta)),
        )
        .child(trailing);
    if let (MediaStatus::Ready, Some(path)) = (&media.status, media.local_path.clone()) {
        card = card
            .role("button")
            .label(format!("Open {file_name}"))
            .cursor(rune::Cursor::Pointer)
            .on_press(move |_: &mut AppUiState| open_local(&path));
    }
    card
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;
    use crate::domain::{ChatSummary, Reaction};

    const CHAT: &str = "1555@s.whatsapp.net";

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(false);
        let mut layer = Vec::new();
        let pane = chat_pane_view(s, &t, cx, &mut layer);
        col().w_full().h_full().child(pane).children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (960.0, 1400.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn texts(rt: &Runtime<AppUiState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn msg(id: &str, outgoing: bool, ts: i64, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(CHAT),
            sender_id: UserId::new(if outgoing { "me@s.whatsapp.net" } else { CHAT }),
            sender_name: if outgoing { "You".into() } else { "Ana".into() },
            outgoing,
            timestamp: ts,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
        }
    }

    fn chat_state(messages: Vec<MessageItem>) -> AppUiState {
        let chat = ChatId::new(CHAT);
        let mut s = AppUiState {
            active_chat: Some(chat.clone()),
            ..Default::default()
        };
        s.chats.push(ChatSummary {
            id: chat.clone(),
            kind: ChatKind::Direct,
            title: "Ana Lima".into(),
            avatar_path: None,
            initials: "AL".into(),
            last_message_preview: String::new(),
            last_message_ts: 0,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        });
        s.messages.insert(chat.clone(), messages);
        s.has_more.insert(chat, true);
        s
    }

    #[test]
    fn empty_state_without_active_chat() {
        let rt = runtime(AppUiState::default());
        assert!(has_key(&rt, "chat-empty"));
        assert!(texts(&rt).iter().any(|t| t == "WhatsApp for Desktop"));
    }

    #[test]
    fn renders_messages_dividers_and_states() {
        let now = now_ts();
        let mut deleted = msg("m3", false, now - 30, MessageKind::Text("secret".into()));
        deleted.deleted = true;
        let mut failed = msg("m4", true, now - 20, MessageKind::Text("oops".into()));
        failed.receipt = ReceiptState::Failed;
        let mut reacted = msg(
            "m2",
            true,
            now - 60,
            MessageKind::Text("*bold* move".into()),
        );
        reacted.edited = true;
        reacted.reactions = vec![
            Reaction {
                emoji: "👍".into(),
                sender_id: UserId::new(CHAT),
                sender_name: None,
            },
            Reaction {
                emoji: "👍".into(),
                sender_id: UserId::new("me@s.whatsapp.net"),
                sender_name: None,
            },
        ];
        reacted.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("m1"),
            sender_name: "Ana".into(),
            preview: "hello".into(),
        });
        let s = chat_state(vec![
            msg(
                "m0",
                false,
                now - 3 * 86_400,
                MessageKind::System("Ana joined".into()),
            ),
            msg("m1", false, now - 90, MessageKind::Text("hello".into())),
            reacted,
            deleted,
            failed,
        ]);
        let mut rt = runtime(s);
        let all = texts(&rt);
        assert!(all.iter().any(|t| t == "Ana Lima"));
        assert!(all.iter().any(|t| t == "Today"));
        assert!(
            all.iter().any(|t| t == "bold move"),
            "markers stripped: {all:?}"
        );
        assert!(all.iter().any(|t| t == "This message was deleted"));
        assert!(all.iter().any(|t| t == "edited"));
        assert!(all.iter().any(|t| t == "Ana joined"));
        assert!(has_key(&rt, "quote/m2"));
        assert!(has_key(&rt, "chat/load-older"));

        // Our own 👍 is part of the aggregate: pressing it removes it.
        rt.click("reaction/m2/👍");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::React {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("m2"),
                emoji: String::new()
            })
        );

        rt.click("retry/m4");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::RetrySend {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("m4")
            })
        );

        rt.click("quote/m2");
        rt.frame(0.0);
        assert_eq!(rt.state.highlighted_message, Some(MessageId::new("m1")));

        rt.click("chat/load-older");
        rt.frame(0.0);
        assert!(matches!(
            rt.state.dispatched_commands.last(),
            Some(UiCommand::LoadMessages {
                before: Some(_),
                ..
            })
        ));
        assert!(rt.state.loading_older.contains(&ChatId::new(CHAT)));
        assert!(has_key(&rt, "chat/older"));
        assert!(!has_key(&rt, "chat/load-older"));
    }

    #[test]
    fn right_click_opens_message_context_menu() {
        let now = now_ts();
        let mut rt = runtime(chat_state(vec![msg(
            "m1",
            false,
            now,
            MessageKind::Text("hi".into()),
        )]));
        let r = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("bubble/m1"))
            .expect("bubble")
            .rect;
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        let menu = rt.state.context_menu.as_ref().expect("context menu");
        assert_eq!(
            menu.target,
            ContextMenuTarget::Message {
                chat_id: ChatId::new(CHAT),
                message_id: MessageId::new("m1")
            }
        );
    }

    #[test]
    fn header_shows_typing_and_toggles_info() {
        let mut s = chat_state(vec![]);
        s.chats[0].typing_users = vec!["Ana".into()];
        let mut rt = runtime(s);
        assert!(texts(&rt).iter().any(|t| t == "typing…"));
        rt.click("chat/info-toggle");
        rt.frame(0.0);
        assert!(rt.state.info_drawer_open);

        let mut s = chat_state(vec![]);
        s.presences
            .insert(ChatId::new(CHAT), PresenceState::Available);
        assert_eq!(
            header_subtitle(&s, &ChatId::new(CHAT), s.chats.first(), false),
            ("online".into(), false)
        );
    }

    #[test]
    fn group_info_toggle_fetches_metadata() {
        let mut s = AppUiState {
            active_chat: Some(ChatId::new("1203@g.us")),
            ..Default::default()
        };
        toggle_info_drawer(&mut s, true);
        assert_eq!(
            s.dispatched_commands,
            vec![UiCommand::FetchGroupInfo {
                chat: ChatId::new("1203@g.us")
            }]
        );
        toggle_info_drawer(&mut s, true);
        assert_eq!(s.dispatched_commands.len(), 1);
    }

    #[test]
    fn media_download_dispatches() {
        let now = now_ts();
        let doc = MessageKind::Document {
            media: MediaMeta {
                size_bytes: Some(2_400_000),
                ..Default::default()
            },
            file_name: "report.pdf".into(),
            caption: None,
        };
        let mut rt = runtime(chat_state(vec![msg("d1", false, now, doc)]));
        assert!(texts(&rt).iter().any(|t| t.contains("2.4 MB") && t.contains("PDF")));
        rt.click("media-download/d1");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::DownloadMedia {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("d1")
            })
        );
    }

    #[test]
    fn waveform_resamples() {
        assert_eq!(waveform_bars(&[0, 100, 50, 50], 2, "x"), vec![1.0, 0.5]);
        assert_eq!(waveform_bars(&[], 5, "x").len(), 5);
        assert_eq!(waveform_bars(&[100], 3, "x").len(), 3);
    }
}
