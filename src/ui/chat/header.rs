use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{El, Tx, col, icon, row, text};
use rune_kit::{IconButton, IconButtonVariant, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatPin, ChatSummary, ConnectionState, PresenceState, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    INFO_ICON, format_jid_phone, format_last_seen, now_ts, phone_display,
};
use crate::ui::info_drawer::drawer_commit_motion;
use crate::ui::sidebar::PIN;
use crate::ui::state::{AppUiState, InfoDrawerEvent};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, path_is_file_cached, photo_avatar, previewable_avatar};

use super::bubbles::formatted_preview;
use super::search::{close_chat_search, open_chat_search};
use super::timeline::jump_to_message;
use super::{META, PILL, SUBTITLE, TITLE};

pub(super) fn header(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
    scale: f32,
) -> El {
    let title = summary.map_or_else(
        || {
            format_jid_phone(chat_id.as_str()).unwrap_or_else(|| {
                chat_id.as_str().split('@').next().unwrap_or("").to_owned()
            })
        },
        |c| phone_display(&c.title),
    );
    let initials = summary.map_or_else(|| initials_of(&title), |c| c.initials.clone());
    let is_group = s.is_active_chat_group();
    let (subtitle, live) = header_subtitle(s, chat_id, summary, is_group);
    let avatar_path = summary.and_then(|c| c.avatar_path.as_deref());
    let ephemeral_expiration = summary.map_or(0, |c| c.ephemeral_expiration);
    let call_disabled = s.calls.active.is_active()
        || !matches!(
            s.session.connection,
            ConnectionState::Connected | ConnectionState::Syncing { .. }
        );
    let search_open = s.search.chat_search.is_open();
    let drawer_open = s.chat.info_drawer.is_open();
    let version = {
        let mut h = DefaultHasher::new();
        chat_id.hash(&mut h);
        title.hash(&mut h);
        initials.hash(&mut h);
        is_group.hash(&mut h);
        subtitle.hash(&mut h);
        live.hash(&mut h);
        avatar_path.hash(&mut h);
        if let Some(path) = avatar_path {
            path_is_file_cached(path).hash(&mut h);
        }
        ephemeral_expiration.hash(&mut h);
        call_disabled.hash(&mut h);
        search_open.hash(&mut h);
        drawer_open.hash(&mut h);
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        scale.to_bits().hash(&mut h);
        s.runtime.image_cache.is_some().hash(&mut h);
        h.finish()
    };

    rune::memo("chat/header", version, || {
        let k = &t.kit;
        let mut info = col()
            .grow(1.0)
            .shrink()
            .gap(1.0)
            .child(text(title.clone()).font(TITLE).color(t.text).truncate());
        if !subtitle.is_empty() {
            let mut subtitle_el = text(subtitle.clone())
                .key("chat/subtitle")
                .font(SUBTITLE)
                .color(if live { t.accent } else { t.text_secondary })
                .truncate();
            if live {
                subtitle_el = subtitle_el
                    .role("status")
                    .label(subtitle.clone())
                    .live_region(rune::LiveRegion::Polite);
            }
            info = info.child(subtitle_el);
        }
        let toggle_info = move |s: &mut AppUiState, tx: &mut Tx| {
            drawer_commit_motion(tx, !s.chat.info_drawer.is_open());
            toggle_info_drawer(s, is_group);
        };
        let identity = row()
            .key("chat/identity")
            .grow(1.0)
            .shrink()
            .center_y()
            .gap(12.0)
            .role("button")
            .label(format!("Open info for {title}"))
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .on_press(toggle_info)
            .child(previewable_avatar(
                photo_avatar(s, t, chat_id.as_str(), &initials, avatar_path, 40.0, scale)
                    .key("chat/avatar"),
                chat_id,
                avatar_path,
                &title,
            ))
            .child(info);

        let voice_call_chat = chat_id.clone();
        let voice_call = IconButton::new(&crate::ui::active_call::VOICE_CALL_ICON)
            .variant(IconButtonVariant::GhostMuted)
            .label("Voice call")
            .help("Voice call (experimental)")
            .disabled(call_disabled)
            .on_press(move |s: &mut AppUiState| {
                if s.calls.active.is_active()
                    || !matches!(
                        s.session.connection,
                        ConnectionState::Connected | ConnectionState::Syncing { .. }
                    )
                {
                    return;
                }
                s.dispatch(UiCommand::StartVoiceCall {
                    chat: voice_call_chat.clone(),
                });
            })
            .build(k)
            .key("chat-voice-call");
        let video_call = if is_group {
            None
        } else {
            let video_call_chat = chat_id.clone();
            Some(
                IconButton::new(&crate::ui::active_call::VIDEO_CALL_ICON)
                    .variant(IconButtonVariant::GhostMuted)
                    .label("Video call")
                    .help("Video call (experimental)")
                    .disabled(call_disabled)
                    .on_press(move |s: &mut AppUiState| {
                        if s.calls.active.is_active()
                            || !matches!(
                                s.session.connection,
                                ConnectionState::Connected | ConnectionState::Syncing { .. }
                            )
                        {
                            return;
                        }
                        s.dispatch(UiCommand::StartVideoCall {
                            chat: video_call_chat.clone(),
                        });
                    })
                    .build(k)
                    .key("chat-video-call"),
            )
        };
        let search = IconButton::new(&glyphs::SEARCH)
            .variant(IconButtonVariant::GhostMuted)
            .label("Search in chat")
            .pressed(search_open)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                if s.search.chat_search.is_open() {
                    close_chat_search(s);
                } else {
                    open_chat_search(s, tx);
                }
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
            .pressed(drawer_open)
            .on_press(toggle_info)
            .build(k)
            .key("chat/info-toggle");

        let mut bar = row()
            .key("chat/header")
            .w_full()
            .h(60.0)
            .px(16.0)
            .gap(6.0)
            .center_y()
            .fill(t.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(identity);
        if ephemeral_expiration > 0 {
            let secs = ephemeral_expiration;
            let human = ephemeral_human(secs);
            let indicator = row()
                .key("chat/ephemeral")
                .h(24.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(12.0)
                .fill(t.text.alpha(0.06))
                .role("status")
                .label(format!("Disappearing messages: {human}"))
                .help(format!("Disappearing messages: {human}"))
                .child(icon(&glyphs::CLOCK, 13.0).color(t.text_secondary))
                .child(
                    text(ephemeral_label(secs))
                        .font(PILL)
                        .color(t.text_secondary),
                );
            bar = bar.child(indicator);
        }
        bar = bar.child(voice_call);
        if let Some(video_call) = video_call {
            bar = bar.child(video_call);
        }
        bar.child(search).child(info_button)
    })
}

pub fn ephemeral_label(secs: u32) -> String {
    match secs {
        86_400 => "24h".to_owned(),
        604_800 => "7d".to_owned(),
        7_776_000 => "90d".to_owned(),
        secs if secs >= 86_400 && secs % 86_400 == 0 => format!("{}d", secs / 86_400),
        secs if secs >= 3_600 && secs % 3_600 == 0 => format!("{}h", secs / 3_600),
        secs if secs >= 60 && secs % 60 == 0 => format!("{}m", secs / 60),
        secs => format!("{secs}s"),
    }
}

fn ephemeral_human(secs: u32) -> String {
    match secs {
        86_400 => "24 hours".to_owned(),
        604_800 => "7 days".to_owned(),
        7_776_000 => "90 days".to_owned(),
        secs => ephemeral_label(secs),
    }
}

pub(super) fn pinned_banner(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
) -> Option<El> {
    let summary = summary?;
    let now = now_ts();
    let mut pins: Vec<ChatPin> = summary
        .active_pins(now)
        .into_iter()
        .cloned()
        .collect();
    if pins.is_empty()
        && let Some(message_id) = &summary.pinned_message_id
        && summary.pinned_until.is_none_or(|until| until > now)
    {
        pins.push(ChatPin {
            message_id: message_id.clone(),
            pinned_at: 0,
            pinned_until: summary.pinned_until,
        });
    }
    if pins.is_empty() {
        return None;
    }
    let index = s.chat.pin_banner_index % pins.len();
    let pin = &pins[index];
    let message_id = &pin.message_id;
    let preview = s
        .message(chat_id, message_id)
        .filter(|message| !message.deleted)
        .map(|message| formatted_preview(s, message))
        .unwrap_or_else(|| "Pinned message".to_owned());
    let jump_chat = chat_id.clone();
    let jump_id = message_id.clone();
    let open = row()
        .key("chat/pinned-open")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(if pins.len() > 1 {
            format!("Pinned message {} of {}", index + 1, pins.len())
        } else {
            "Pinned message".to_owned()
        })
        .focusable(true)
        .press_on_return()
        .hover(t.tok.hover)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            jump_to_message(s, tx, &jump_chat, &jump_id);
        })
        .child(icon(&PIN, 14.0).color(t.accent))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(0.0)
                .child(
                    text(if pins.len() > 1 {
                        format!("Pinned {} of {}", index + 1, pins.len())
                    } else {
                        "Pinned message".to_owned()
                    })
                    .font(typo::META_STRONG)
                    .color(t.accent),
                )
                .child(text(preview).font(META).color(t.text_secondary).truncate()),
        );
    let mut controls = row().gap(2.0).center_y();
    if pins.len() > 1 {
        let count = pins.len();
        let prev = IconButton::new(&glyphs::CHEVRON_LEFT)
            .variant(IconButtonVariant::GhostMuted)
            .label("Previous pinned message")
            .help("Previous pinned message")
            .on_press(move |s: &mut AppUiState| {
                s.chat.pin_banner_index = (s.chat.pin_banner_index + count - 1) % count;
            })
            .build(&t.kit)
            .key("chat/pinned-prev");
        let next = IconButton::new(&glyphs::CHEVRON_RIGHT)
            .variant(IconButtonVariant::GhostMuted)
            .label("Next pinned message")
            .help("Next pinned message")
            .on_press(move |s: &mut AppUiState| {
                s.chat.pin_banner_index = (s.chat.pin_banner_index + 1) % count;
            })
            .build(&t.kit)
            .key("chat/pinned-next");
        controls = controls.child(prev).child(next);
    }
    let unpin_chat = chat_id.clone();
    let unpin_id = message_id.clone();
    let unpin = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Unpin message")
        .help("Unpin")
        .on_press(move |s: &mut AppUiState| {
            s.unpin_message(&unpin_chat, &unpin_id);
        })
        .build(&t.kit)
        .key("chat/pinned-unpin");
    Some(
        row()
            .key("chat/pinned")
            .w_full()
            .h(42.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .fill(t.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(open)
            .child(controls)
            .child(unpin),
    )
}
pub fn toggle_info_drawer(s: &mut AppUiState, is_group: bool) {
    if s.chat.info_drawer.is_open() {
        crate::ui::info_drawer::close_info_drawer(s);
        return;
    }
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
    if let Some(chat) = s.chat.active_chat.id_cloned() {
        s.request_gallery_preview(&chat);
        if is_group {
            s.dispatch(UiCommand::FetchGroupInfo { chat });
        } else {
            let user = UserId::new(chat.as_str());
            s.dispatch(UiCommand::FetchContactInfo { user: user.clone() });
            s.dispatch(UiCommand::FetchBusinessProfile { user });
        }
    }
}

pub fn header_subtitle(
    s: &AppUiState,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
    is_group: bool,
) -> (String, bool) {
    let presence = s.contacts.presences.get(chat_id).copied();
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
        return (group_subtitle(s, chat_id), false);
    }
    match presence {
        Some(PresenceState::Available) => ("online".into(), false),
        Some(PresenceState::LastSeen(ts)) => (format_last_seen(ts, now_ts()), false),
        _ => (String::new(), false),
    }
}

fn group_subtitle(s: &AppUiState, chat_id: &ChatId) -> String {
    let Some(info) = s.groups.group_info.get(chat_id) else {
        return String::new();
    };
    let count = info.participants.len();
    if count == 0 {
        return "No participants".into();
    }
    let mut out = format!("{count} participants · ");
    for (index, participant) in info.participants.iter().take(5).enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let name = participant
            .name
            .as_deref()
            .map(phone_display)
            .or_else(|| format_jid_phone(participant.id.as_str()))
            .unwrap_or_else(|| {
                participant
                    .id
                    .as_str()
                    .split('@')
                    .next()
                    .unwrap_or("")
                    .to_owned()
            });
        out.push_str(&name);
    }
    if count > 5 {
        out.push_str(&format!(", +{} more", count - 5));
    }
    out
}
