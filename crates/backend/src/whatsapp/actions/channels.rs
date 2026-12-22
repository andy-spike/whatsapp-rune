use super::*;

pub fn parse_channel_invite_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const HOST_PREFIXES: [&str; 9] = [
        "https://whatsapp.com/channel/",
        "http://whatsapp.com/channel/",
        "https://www.whatsapp.com/channel/",
        "http://www.whatsapp.com/channel/",
        "https://web.whatsapp.com/channel/",
        "http://web.whatsapp.com/channel/",
        "whatsapp.com/channel/",
        "www.whatsapp.com/channel/",
        "web.whatsapp.com/channel/",
    ];
    if let Some(path) = HOST_PREFIXES
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &trimmed[prefix.len()..]))
    {
        let code = path
            .split(['?', '#'])
            .next()
            .unwrap_or(path)
            .trim_end_matches('/');
        if code.is_empty() {
            return channel_code_from_query(trimmed);
        }
        if code.contains('/') {
            return None;
        }
        return valid_channel_invite_code(code);
    }
    const HOST_ONLY: [&str; 10] = [
        "https://whatsapp.com/channel",
        "http://whatsapp.com/channel",
        "https://www.whatsapp.com/channel",
        "http://www.whatsapp.com/channel",
        "https://web.whatsapp.com/channel",
        "http://web.whatsapp.com/channel",
        "whatsapp.com/channel",
        "www.whatsapp.com/channel",
        "web.whatsapp.com/channel",
        "whatsapp://channel",
    ];
    if HOST_ONLY
        .iter()
        .any(|host| lower == *host || lower.starts_with(&format!("{host}?")))
    {
        return channel_code_from_query(trimmed);
    }
    if trimmed.contains("://") || trimmed.contains('?') || trimmed.contains('#') {
        return None;
    }
    if trimmed.contains('/') {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.contains('/') {
            return None;
        }
        return valid_channel_invite_code(stripped);
    }
    valid_channel_invite_code(trimmed)
}

pub fn channel_code_from_query(input: &str) -> Option<String> {
    let query = input.split('?').nth(1)?;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("code=") {
            let value = value.split('#').next().unwrap_or(value);
            if let Some(code) = valid_channel_invite_code(value.trim_end_matches('/')) {
                return Some(code);
            }
        }
    }
    None
}

pub fn valid_channel_invite_code(code: &str) -> Option<String> {
    let code = code.trim();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric())).then(|| code.to_owned())
}

pub fn channel_jid(channel: &ChatId) -> Result<Jid, String> {
    let jid = jid_of(channel.as_str())?;
    if !jid.is_newsletter() {
        return Err("Invalid channel address".to_owned());
    }
    Ok(jid.to_non_ad())
}

pub fn channel_role(role: Option<&NewsletterRole>) -> ChannelRole {
    match role {
        Some(NewsletterRole::Owner) => ChannelRole::Owner,
        Some(NewsletterRole::Admin) => ChannelRole::Admin,
        Some(NewsletterRole::Guest) => ChannelRole::Guest,
        _ => ChannelRole::Subscriber,
    }
}

pub fn map_channel_summary(metadata: &NewsletterMetadata) -> ChannelSummary {
    ChannelSummary {
        id: ChatId::new(metadata.jid.to_non_ad_string()),
        name: metadata.name.clone(),
        description: metadata.description.clone(),
        invite_code: metadata.invite_code.clone(),
        subscriber_count: metadata.subscriber_count,
        verified: matches!(&metadata.verification, NewsletterVerification::Verified),
        muted: metadata.muted.unwrap_or(false),
        role: channel_role(metadata.role.as_ref()),
        avatar_path: None,
        preview_text: None,
        last_post_at: None,
    }
}

pub fn media_type_name(media_type: Option<&NewsletterMediaType>, fallback: &str) -> String {
    match media_type {
        Some(NewsletterMediaType::OnePSticker) => "1p_sticker".to_owned(),
        Some(NewsletterMediaType::Audio) => "audio".to_owned(),
        Some(NewsletterMediaType::AvatarSticker) => "avatar_sticker".to_owned(),
        Some(NewsletterMediaType::CatalogLink) => "cataloglink".to_owned(),
        Some(NewsletterMediaType::Collection) => "collection".to_owned(),
        Some(NewsletterMediaType::Document) => "document".to_owned(),
        Some(NewsletterMediaType::GenAiSticker) => "genai_sticker".to_owned(),
        Some(NewsletterMediaType::Gif) => "gif".to_owned(),
        Some(NewsletterMediaType::Image) => "image".to_owned(),
        Some(NewsletterMediaType::MotionPhoto) => "motion_photo".to_owned(),
        Some(NewsletterMediaType::MotionVideo) => "motion_video".to_owned(),
        Some(NewsletterMediaType::ProductLink) => "productlink".to_owned(),
        Some(NewsletterMediaType::Ptt) => "ptt".to_owned(),
        Some(NewsletterMediaType::Ptv) => "ptv".to_owned(),
        Some(NewsletterMediaType::Sticker) => "sticker".to_owned(),
        Some(NewsletterMediaType::StickerPack) => "sticker_pack".to_owned(),
        Some(NewsletterMediaType::Url) => "url".to_owned(),
        Some(NewsletterMediaType::UserCreatedSticker) => "user_created_sticker".to_owned(),
        Some(NewsletterMediaType::Vcard) => "vcard".to_owned(),
        Some(NewsletterMediaType::Video) => "video".to_owned(),
        Some(NewsletterMediaType::Other(value)) => value.clone(),
        _ => fallback.to_owned(),
    }
}

pub fn poll_post_kind(
    message: &wa::Message,
    votes: &[whatsapp_rust::NewsletterPollVote],
    addon: Option<&NewsletterMyAddOns>,
) -> Option<ChannelPostKind> {
    let MessageKind::Poll {
        question, options, ..
    } = super::convert::kind_of(message)?
    else {
        return None;
    };
    let names: Vec<String> = options.into_iter().map(|option| option.name).collect();
    let my_hashes: Vec<[u8; 32]> = addon
        .and_then(|addon| addon.poll_vote.as_ref())
        .map(|vote| vote.option_hashes.clone())
        .unwrap_or_default();
    let my_votes: Vec<String> = names
        .iter()
        .filter(|name| {
            let hash = compute_option_hash(name.as_str());
            my_hashes.contains(&hash)
        })
        .cloned()
        .collect();
    let options = names
        .iter()
        .map(|name| {
            let hash = compute_option_hash(name.as_str());
            let vote_count = votes
                .iter()
                .find(|vote| vote.option_hash == hash)
                .map_or(0, |vote| vote.count);
            ChannelPollOption {
                name: name.clone(),
                vote_count,
            }
        })
        .collect();
    Some(ChannelPostKind::Poll {
        question,
        options,
        my_votes,
    })
}

pub fn channel_post_kind(
    message: &NewsletterMessage,
    revoked: bool,
    addon: Option<&NewsletterMyAddOns>,
) -> ChannelPostKind {
    if revoked {
        return ChannelPostKind::Revoked;
    }
    if message.message_type == NewsletterMessageType::Poll
        && let Some(message_body) = message.message.as_ref()
        && let Some(kind) = poll_post_kind(message_body, &message.votes, addon)
    {
        return kind;
    }
    let Some(body) = message.message.as_ref() else {
        if message.media_type.is_some() {
            return ChannelPostKind::Media {
                media_type: media_type_name(message.media_type.as_ref(), "media"),
                caption: None,
            };
        }
        return ChannelPostKind::Text(String::new());
    };
    match super::convert::kind_of(body) {
        Some(MessageKind::Poll { .. }) => {
            poll_post_kind(body, &message.votes, addon).unwrap_or(ChannelPostKind::Revoked)
        }
        Some(MessageKind::Image { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "image"),
            caption,
        },
        Some(MessageKind::Video { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "video"),
            caption,
        },
        Some(MessageKind::Document { caption, .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "document"),
            caption,
        },
        Some(MessageKind::Audio { .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "audio"),
            caption: None,
        },
        Some(MessageKind::Sticker { .. }) => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "sticker"),
            caption: None,
        },
        Some(MessageKind::Text(text)) => ChannelPostKind::Text(text),
        Some(other) if message.media_type.is_some() => ChannelPostKind::Media {
            media_type: media_type_name(message.media_type.as_ref(), "media"),
            caption: other.searchable_text(),
        },
        Some(other) => ChannelPostKind::Text(other.preview()),
        None => ChannelPostKind::Text(String::new()),
    }
}

pub fn map_channel_post(
    message: &NewsletterMessage,
    addon: Option<&NewsletterMyAddOns>,
) -> ChannelPost {
    let revoked = matches!(
        &message.edit,
        EditAttribute::AdminRevoke | EditAttribute::SenderRevoke
    );
    let reactions = message
        .reactions
        .iter()
        .map(|reaction| ChannelReactionCount {
            emoji: reaction.code.clone(),
            count: reaction.count,
        })
        .collect();
    let my_reaction = addon
        .and_then(|addon| addon.reaction.as_ref())
        .map(|reaction| reaction.code.clone())
        .filter(|code| !code.is_empty());
    let timestamp =
        i64::try_from(message.original_timestamp.unwrap_or(message.timestamp)).unwrap_or(i64::MAX);
    ChannelPost {
        server_id: message.server_id,
        message_id: message
            .message_id
            .as_ref()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default(),
        timestamp,
        views_count: message.views_count.unwrap_or(0),
        kind: channel_post_kind(message, revoked, addon),
        reactions,
        my_reaction,
        edited: matches!(&message.edit, EditAttribute::AdminEdit),
        from_me: message.is_sender,
    }
}

pub fn map_channel_posts(
    messages: &[NewsletterMessage],
    addons: &[NewsletterMyAddOns],
) -> Vec<ChannelPost> {
    let mut posts: Vec<ChannelPost> = messages
        .iter()
        .map(|message| {
            let addon = addons
                .iter()
                .find(|addon| addon.server_id == message.server_id);
            map_channel_post(message, addon)
        })
        .collect();
    posts.sort_by_key(|post| (post.timestamp, post.server_id));
    posts
}

pub fn option_hash_hex(hash: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in hash {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn channel_live_placeholder(
    update: &whatsapp_rust::types::events::NewsletterLiveUpdateMessage,
) -> ChannelPost {
    let reactions = update
        .reactions
        .iter()
        .map(|reaction| ChannelReactionCount {
            emoji: reaction.code.clone(),
            count: reaction.count,
        })
        .collect();
    let kind = if update.votes.is_empty() {
        ChannelPostKind::Text(String::new())
    } else {
        ChannelPostKind::Poll {
            question: String::new(),
            options: update
                .votes
                .iter()
                .map(|vote| ChannelPollOption {
                    name: option_hash_hex(&vote.option_hash),
                    vote_count: vote.count,
                })
                .collect(),
            my_votes: Vec::new(),
        }
    };
    ChannelPost {
        server_id: update.server_id,
        message_id: String::new(),
        timestamp: 0,
        views_count: 0,
        kind,
        reactions,
        my_reaction: None,
        edited: false,
        from_me: false,
    }
}

pub fn apply_channel_live_update(
    cached: &mut [ChannelPost],
    messages: &[whatsapp_rust::types::events::NewsletterLiveUpdateMessage],
) -> Vec<ChannelPost> {
    let mut updated = Vec::new();
    for update in messages {
        let Some(post) = cached
            .iter_mut()
            .find(|post| post.server_id == update.server_id)
        else {
            updated.push(channel_live_placeholder(update));
            continue;
        };
        post.reactions = update
            .reactions
            .iter()
            .map(|reaction| ChannelReactionCount {
                emoji: reaction.code.clone(),
                count: reaction.count,
            })
            .collect();
        if let ChannelPostKind::Poll {
            question,
            options,
            my_votes,
        } = &post.kind
        {
            let next_options = options
                .iter()
                .map(|option| {
                    let hash = compute_option_hash(&option.name);
                    let vote_count = update
                        .votes
                        .iter()
                        .find(|vote| vote.option_hash == hash)
                        .map_or(0, |vote| vote.count);
                    ChannelPollOption {
                        name: option.name.clone(),
                        vote_count,
                    }
                })
                .collect();
            post.kind = ChannelPostKind::Poll {
                question: question.clone(),
                options: next_options,
                my_votes: my_votes.clone(),
            };
        }
        updated.push(post.clone());
    }
    updated
}

pub async fn fetch_channel_posts(
    client: &Client,
    jid: &Jid,
    count: u32,
    before: Option<u64>,
) -> Result<Vec<ChannelPost>, String> {
    let messages = client
        .newsletter()
        .get_messages(jid, count, before)
        .await
        .map_err(|error| error.to_string())?;
    let addons = match client.newsletter().get_my_addons(jid, count.max(100)).await {
        Ok(addons) => addons,
        Err(error) => {
            tracing::debug!(%error, "could not load channel add-ons");
            Vec::new()
        }
    };
    Ok(map_channel_posts(&messages, &addons))
}

pub async fn reload_channel_posts(core: &Core, client: &Client, channel: &ChatId, jid: &Jid) {
    match fetch_channel_posts(client, jid, CHANNEL_PAGE_SIZE as u32, None).await {
        Ok(posts) => {
            core.set_channel_posts(channel, posts.clone());
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel: channel.clone(),
                posts,
                append_older: false,
            });
        }
        Err(error) => tracing::warn!(%error, "could not reload channel posts"),
    }
}

pub async fn refresh_channel_live(core: &Core, client: &Client, channel: &ChatId, jid: &Jid) {
    match fetch_channel_posts(client, jid, CHANNEL_PAGE_SIZE as u32, None).await {
        Ok(posts) => {
            core.merge_channel_posts(channel, posts.clone());
            core.emit(BackendEvent::ChannelLiveUpdated {
                channel: channel.clone(),
                posts,
            });
        }
        Err(error) => tracing::debug!(%error, "could not refresh channel counters"),
    }
}
