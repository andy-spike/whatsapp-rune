use crate::domain::{
    AppSettings, ChannelSummary, ChatId, ChatKind, ChatSummary, Mention, MessageId, MessageItem,
    NotificationPayload,
};

use super::core::{Core, now};
use super::notification_policy::{
    NotificationDecision, NotificationEvent, NotificationInput, decide,
};

pub fn chat_input<'a>(
    core: &Core,
    settings: &'a AppSettings,
    chat_id: &ChatId,
    event: NotificationEvent,
    now: i64,
) -> NotificationInput<'a> {
    let summary = core.get_chat(chat_id);
    NotificationInput {
        event,
        locked: summary.as_ref().is_some_and(|chat| chat.locked),
        archived: summary.as_ref().is_some_and(|chat| chat.archived),
        muted: summary.as_ref().is_some_and(|chat| chat.is_muted(now)),
        is_group: summary
            .as_ref()
            .is_some_and(|chat| chat.kind == ChatKind::Group),
        notify_for: summary.as_ref().map_or_default(|chat| chat.notify_for),
        channel_enabled: settings.channel_notifications_enabled(chat_id.as_str()),
        settings,
        now,
    }
}

fn generic_payload(chat_id: &ChatId, message_id: &str) -> NotificationPayload {
    NotificationPayload {
        chat_id: chat_id.clone(),
        message_id: MessageId::new(message_id),
        title: "WhatsApp".to_owned(),
        body: "1 new message".to_owned(),
        avatar_path: None,
        private: true,
    }
}

pub fn message_event(core: &Core, message: &MessageItem) -> NotificationEvent {
    let reply_to_me = message
        .reply_to
        .as_ref()
        .is_some_and(|quote| quote.sender_name == "You");
    if reply_to_me {
        return NotificationEvent::ReplyToMe;
    }
    if mention_includes_me(core, &message.mentions) {
        return NotificationEvent::Mention;
    }
    NotificationEvent::Message
}

pub fn mention_includes_me(core: &Core, mentions: &[Mention]) -> bool {
    let own = core.own();
    mentions.iter().any(|mention| {
        mention
            .user
            .as_ref()
            .is_some_and(|user| own.is(user.as_str()) || own.is(&core.canonical_str(user.as_str())))
            || mention.user.is_none()
                && (mention.token.eq_ignore_ascii_case("all")
                    || mention.token.eq_ignore_ascii_case("everyone"))
    })
}

fn token_ends(text: &str) -> bool {
    text.chars()
        .next()
        .is_none_or(|ch| !ch.is_alphanumeric() && ch != '_')
}

fn replace_token(input: &str, token: &str, label: &str) -> String {
    if token.is_empty() {
        return input.to_owned();
    }
    let needle = format!("@{token}");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(&needle) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + needle.len()..];
        if token_ends(after) {
            out.push('@');
            out.push_str(label);
            rest = after;
        } else {
            out.push_str(&needle);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn render_mentions(core: &Core, text: &str, mentions: &[Mention]) -> String {
    let mut out = text.to_owned();
    for mention in mentions {
        let label = match mention.user.as_ref() {
            Some(user) => {
                let name = core.name_of(user.as_str());
                if name.trim().is_empty() {
                    mention.token.clone()
                } else {
                    name
                }
            }
            None => "everyone".to_owned(),
        };
        let mut tokens: Vec<String> = vec![mention.token.clone()];
        if let Some(wire) = mention.wire.as_deref() {
            let bare = wire.split('@').next().unwrap_or("");
            let colon = bare.split(':').next().unwrap_or(bare);
            if !colon.is_empty() {
                tokens.push(colon.to_owned());
            }
        }
        if let Some(user) = mention.user.as_ref() {
            let bare = user.as_str().split('@').next().unwrap_or("");
            if !bare.is_empty() {
                tokens.push(bare.to_owned());
            }
        }
        tokens.sort_by_key(|token| std::cmp::Reverse(token.len()));
        tokens.dedup();
        for token in tokens {
            out = replace_token(&out, &token, &label);
        }
    }
    out
}

pub fn message_payload(
    core: &Core,
    summary: &ChatSummary,
    new: &MessageItem,
    sender_name: &str,
    now: i64,
) -> Option<NotificationPayload> {
    if super::expiry::is_expired_at(new, now) {
        return None;
    }
    let settings = core.settings();
    let event = message_event(core, new);
    let decision = decide(chat_input(core, &settings, &summary.id, event, now));
    let message_id = new.id.as_str();
    match decision {
        NotificationDecision::Suppress(_) => None,
        NotificationDecision::Generic => Some(generic_payload(&summary.id, message_id)),
        NotificationDecision::Full { preview } => {
            let body = if preview {
                let rendered = render_mentions(core, &new.preview(), &new.mentions);
                let rendered = rendered.split_whitespace().collect::<Vec<_>>().join(" ");
                if summary.kind == ChatKind::Group && !sender_name.trim().is_empty() {
                    format!("{}: {rendered}", sender_name.trim())
                } else {
                    rendered
                }
            } else {
                "New message".to_owned()
            };
            Some(NotificationPayload {
                chat_id: summary.id.clone(),
                message_id: MessageId::new(message_id),
                title: summary.title.clone(),
                body,
                avatar_path: summary.avatar_path.clone(),
                private: false,
            })
        }
    }
}

pub fn reaction_payload(
    core: &Core,
    chat: &ChatSummary,
    target: &MessageItem,
    reactor_name: &str,
    emoji: &str,
    now: i64,
) -> Option<NotificationPayload> {
    if target.deleted || super::expiry::is_expired_at(target, now) {
        return None;
    }
    let settings = core.settings();
    let event = if target.outgoing {
        NotificationEvent::ReactionOnMine
    } else {
        NotificationEvent::ReactionOnOther
    };
    let decision = decide(chat_input(core, &settings, &chat.id, event, now));
    let message_id = format!("reaction-{}-{}", target.id.as_str(), reactor_name);
    match decision {
        NotificationDecision::Suppress(_) => None,
        NotificationDecision::Generic => Some(generic_payload(&chat.id, &message_id)),
        NotificationDecision::Full { preview } => {
            let reactor = if reactor_name.trim().is_empty() {
                "Someone"
            } else {
                reactor_name.trim()
            };
            let body = if preview {
                let target_preview = if target.view_once {
                    target.preview()
                } else {
                    render_mentions(core, &target.preview(), &target.mentions)
                };
                let target_preview = target_preview
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut short: String = target_preview.chars().take(80).collect();
                if target_preview.chars().count() > 80 {
                    short.push('…');
                }
                if short.is_empty() {
                    format!("{reactor} reacted {emoji}")
                } else {
                    format!("{reactor} reacted {emoji} to {short}")
                }
            } else {
                format!("{reactor} reacted {emoji}")
            };
            Some(NotificationPayload {
                chat_id: chat.id.clone(),
                message_id: MessageId::new(message_id),
                title: chat.title.clone(),
                body,
                avatar_path: chat.avatar_path.clone(),
                private: false,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn call_payload(
    core: &Core,
    chat_id: &ChatId,
    title: String,
    body: String,
    avatar_path: Option<std::path::PathBuf>,
    event: NotificationEvent,
    message_id: String,
    now: i64,
) -> Option<NotificationPayload> {
    let settings = core.settings();
    let decision = decide(chat_input(core, &settings, chat_id, event, now));
    match decision {
        NotificationDecision::Suppress(_) => None,
        NotificationDecision::Generic => Some(generic_payload(chat_id, &message_id)),
        NotificationDecision::Full { .. } => Some(NotificationPayload {
            chat_id: chat_id.clone(),
            message_id: MessageId::new(message_id),
            title,
            body,
            avatar_path,
            private: false,
        }),
    }
}

pub fn channel_payload(
    core: &Core,
    channel: &ChannelSummary,
    preview: &str,
) -> Option<NotificationPayload> {
    let settings = core.settings();
    let moment = now();
    let decision = decide(NotificationInput {
        event: NotificationEvent::ChannelPost,
        locked: false,
        archived: false,
        muted: channel.muted,
        is_group: false,
        notify_for: Default::default(),
        channel_enabled: settings.channel_notifications_enabled(channel.id.as_str()),
        settings: &settings,
        now: moment,
    });
    let message_id = format!("channel-{}-{}", channel.id.as_str(), moment);
    match decision {
        NotificationDecision::Suppress(_) => None,
        NotificationDecision::Generic => Some(generic_payload(&channel.id, &message_id)),
        NotificationDecision::Full { preview: show } => {
            let body = if show {
                let collapsed = preview.split_whitespace().collect::<Vec<_>>().join(" ");
                if collapsed.is_empty() {
                    "New post".to_owned()
                } else {
                    collapsed
                }
            } else {
                "New post".to_owned()
            };
            Some(NotificationPayload {
                chat_id: channel.id.clone(),
                message_id: MessageId::new(message_id),
                title: channel.name.clone(),
                body,
                avatar_path: channel.avatar_path.clone(),
                private: false,
            })
        }
    }
}
