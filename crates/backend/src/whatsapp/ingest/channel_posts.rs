use super::*;
use crate::whatsapp::notifications;

use crate::domain::{ChannelPost, ChannelPostKind};

pub fn channel_kind_from_message(message: &wa::Message) -> ChannelPostKind {
    let base = message.get_base_message();
    match convert::kind_of(base) {
        Some(MessageKind::Text(text)) => ChannelPostKind::Text(text),
        Some(MessageKind::Image { caption, .. }) => ChannelPostKind::Media {
            media_type: "image".to_owned(),
            caption,
        },
        Some(MessageKind::Video { caption, .. }) => ChannelPostKind::Media {
            media_type: "video".to_owned(),
            caption,
        },
        Some(MessageKind::Document { caption, .. }) => ChannelPostKind::Media {
            media_type: "document".to_owned(),
            caption,
        },
        Some(MessageKind::Audio { .. }) => ChannelPostKind::Media {
            media_type: "audio".to_owned(),
            caption: None,
        },
        Some(MessageKind::Sticker { .. }) => ChannelPostKind::Media {
            media_type: "sticker".to_owned(),
            caption: None,
        },
        Some(MessageKind::Poll {
            question, options, ..
        }) => ChannelPostKind::Poll {
            question,
            options: options
                .into_iter()
                .map(|option| crate::domain::ChannelPollOption {
                    name: option.name,
                    vote_count: 0,
                })
                .collect(),
            my_votes: Vec::new(),
        },
        Some(other) => ChannelPostKind::Text(other.preview()),
        None => ChannelPostKind::Text(String::new()),
    }
}

pub fn channel_post_preview(kind: &ChannelPostKind) -> String {
    match kind {
        ChannelPostKind::Text(text) => text.clone(),
        ChannelPostKind::Media { caption, .. } => caption.clone().unwrap_or_default(),
        ChannelPostKind::Poll { question, .. } => question.clone(),
        ChannelPostKind::Revoked => String::new(),
    }
}

pub fn ingest_channel_post(core: &Core, inbound: &InboundMessage, live: bool) {
    let info = &inbound.info;
    let source = &info.source;
    let channel = ChatId::new(source.chat.to_non_ad_string());
    let Some(summary) = core.channels().into_iter().find(|c| c.id == channel) else {
        return;
    };
    let server_id = info.newsletter_server_id.unwrap_or(0);
    let (ts, recovered, recent_recovered) = super::messages::resolve_inbound_timestamp(inbound);
    let effective_live = live && (!recovered || recent_recovered) && !info.is_offline;
    let mut cached = core.channel_posts(&channel);
    if matches!(
        info.edit,
        EditAttribute::AdminRevoke | EditAttribute::SenderRevoke
    ) {
        if let Some(post) = cached.iter_mut().find(|post| {
            post.message_id == info.id.as_str()
                || (server_id != 0 && post.server_id == server_id)
        }) {
            post.kind = ChannelPostKind::Revoked;
            let updated = post.clone();
            core.set_channel_posts(&channel, cached);
            core.emit(BackendEvent::ChannelLiveUpdated {
                channel,
                posts: vec![updated],
            });
        }
        return;
    }
    let classified = convert::classify(&inbound.message);
    if let Content::Revoke { target } = classified {
        if let Some(post) = cached.iter_mut().find(|post| {
            post.message_id == target || (server_id != 0 && post.server_id == server_id)
        }) {
            post.kind = ChannelPostKind::Revoked;
            let updated = post.clone();
            core.set_channel_posts(&channel, cached);
            core.emit(BackendEvent::ChannelLiveUpdated {
                channel,
                posts: vec![updated],
            });
        }
        return;
    }
    if let Content::Edit { target, body, .. } = classified {
        let edited_kind = inbound
            .message
            .get_base_message()
            .protocol_message
            .as_option()
            .and_then(|proto| proto.edited_message.as_option())
            .map(channel_kind_from_message)
            .unwrap_or(ChannelPostKind::Text(body));
        let existing_index = cached
            .iter()
            .position(|post| post.message_id == target)
            .or_else(|| {
                cached
                    .iter()
                    .position(|post| post.message_id == info.id.as_str())
            })
            .or_else(|| {
                (server_id != 0)
                    .then(|| cached.iter().position(|post| post.server_id == server_id))
                    .flatten()
            });
        let post = if let Some(index) = existing_index {
            let post = &mut cached[index];
            post.kind = edited_kind;
            post.edited = true;
            post.clone()
        } else {
            cached.push(ChannelPost {
                server_id,
                message_id: if target.is_empty() {
                    info.id.as_str().to_owned()
                } else {
                    target
                },
                timestamp: ts,
                views_count: 0,
                kind: edited_kind,
                reactions: Vec::new(),
                my_reaction: None,
                edited: true,
                from_me: source.is_from_me,
            });
            cached.last().cloned().expect("pushed post")
        };
        cached.sort_by_key(|post| (post.timestamp, post.server_id));
        core.set_channel_posts(&channel, cached);
        core.emit(BackendEvent::ChannelLiveUpdated {
            channel,
            posts: vec![post],
        });
        return;
    }
    let is_edit = matches!(
        info.edit,
        EditAttribute::AdminEdit | EditAttribute::MessageEdit
    );
    let kind = channel_kind_from_message(&inbound.message);
    let existing_index = cached
        .iter()
        .position(|post| post.message_id == info.id.as_str())
        .or_else(|| {
            (server_id != 0)
                .then(|| cached.iter().position(|post| post.server_id == server_id))
                .flatten()
        });
    let is_new = existing_index.is_none();
    let post = if let Some(index) = existing_index {
        let post = &mut cached[index];
        post.message_id = info.id.as_str().to_owned();
        post.kind = kind;
        if is_edit {
            post.edited = true;
        }
        if ts > 0 {
            post.timestamp = ts;
        }
        post.clone()
    } else {
        cached.push(ChannelPost {
            server_id,
            message_id: info.id.as_str().to_owned(),
            timestamp: ts,
            views_count: 0,
            kind,
            reactions: Vec::new(),
            my_reaction: None,
            edited: is_edit,
            from_me: source.is_from_me,
        });
        cached.last().cloned().expect("pushed post")
    };
    cached.sort_by_key(|post| (post.timestamp, post.server_id));
    core.set_channel_posts(&channel, cached);
    core.emit(BackendEvent::ChannelLiveUpdated {
        channel: channel.clone(),
        posts: vec![post.clone()],
    });
    if !effective_live || !is_new || is_edit || source.is_from_me {
        return;
    }
    let preview = channel_post_preview(&post.kind);
    if let Some(payload) = notifications::channel_payload(core, &summary, &preview) {
        core.emit(BackendEvent::Notify(payload));
    }
}
