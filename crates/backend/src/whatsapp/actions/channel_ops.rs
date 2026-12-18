use super::*;

pub async fn load_channels(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "load channels") else {
        let cached = core.channels();
        core.emit(BackendEvent::ChannelsLoaded(cached));
        return;
    };
    match client.newsletter().list_subscribed().await {
        Ok(metadata) => {
            let channels: Vec<ChannelSummary> = metadata.iter().map(map_channel_summary).collect();
            core.set_channels(channels.clone());
            core.emit(BackendEvent::ChannelsLoaded(channels));
        }
        Err(error) => {
            core.error(None, format!("Could not load channels: {error}"));
            let cached = core.channels();
            core.emit(BackendEvent::ChannelsLoaded(cached));
        }
    }
}

pub async fn load_channel_posts(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    before_server_id: Option<u64>,
) {
    let append_older = before_server_id.is_some();
    let Some(client) = online_client(&core, client, "load channel posts") else {
        core.emit(BackendEvent::ChannelPostsLoaded {
            channel,
            posts: Vec::new(),
            append_older,
        });
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel.clone()), error);
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts: Vec::new(),
                append_older,
            });
            return;
        }
    };
    match fetch_channel_posts(&client, &jid, CHANNEL_PAGE_SIZE as u32, before_server_id).await {
        Ok(posts) => {
            if append_older {
                core.merge_channel_posts(&channel, posts.clone());
            } else {
                core.set_channel_posts(&channel, posts.clone());
            }
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts,
                append_older,
            });
        }
        Err(error) => {
            core.error(
                Some(channel.clone()),
                format!("Could not load channel posts: {error}"),
            );
            core.emit(BackendEvent::ChannelPostsLoaded {
                channel,
                posts: Vec::new(),
                append_older,
            });
        }
    }
}

pub async fn subscribe_channel_live(
    _core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
) {
    let Some(client) = client.filter(|client| client.is_socket_connected()) else {
        tracing::debug!(%channel, "skipping channel live subscription while offline");
        return;
    };
    let Ok(jid) = channel_jid(&channel) else {
        return;
    };
    match client.newsletter().subscribe_live_updates(&jid).await {
        Ok(duration) => {
            tracing::debug!(%channel, duration, "subscribed to channel live updates");
        }
        Err(error) => {
            tracing::debug!(%channel, %error, "could not subscribe to channel live updates");
        }
    }
}

pub async fn join_channel_by_invite(core: Arc<Core>, client: Option<Arc<Client>>, invite: String) {
    let Some(code) = parse_channel_invite_code(&invite) else {
        core.error(None, "Enter a valid WhatsApp channel invite link or code");
        return;
    };
    let Some(client) = online_client(&core, client, "follow the channel") else {
        return;
    };
    let metadata = match client.newsletter().get_metadata_by_invite(&code).await {
        Ok(metadata) => metadata,
        Err(error) => {
            core.error(None, format!("Could not follow the channel: {error}"));
            return;
        }
    };
    match client.newsletter().join(&metadata.jid).await {
        Ok(joined) => {
            let name = joined.name.trim();
            core.emit(BackendEvent::Toast {
                message: if name.is_empty() {
                    "Following channel".to_owned()
                } else {
                    format!("Following {name}")
                },
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(None, format!("Could not follow the channel: {error}")),
    }
}

pub async fn leave_channel(core: Arc<Core>, client: Option<Arc<Client>>, channel: ChatId) {
    let Some(client) = online_client(&core, client, "unfollow the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().leave(&jid).await {
        Ok(()) => {
            core.remove_channel_posts(&channel);
            core.emit(BackendEvent::Toast {
                message: "Unfollowed channel".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not unfollow the channel: {error}"),
        ),
    }
}

pub async fn set_channel_muted(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    muted: bool,
) {
    let Some(client) = online_client(&core, client, "update channel mute") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().set_admin_mute(&jid, muted).await {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: if muted {
                    "Channel muted".to_owned()
                } else {
                    "Channel unmuted".to_owned()
                },
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => core.error(
            Some(channel),
            format!("Could not update channel mute: {error}"),
        ),
    }
}

pub async fn react_to_channel_post(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
    emoji: String,
) {
    let Some(client) = online_client(&core, client, "react to the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    if let Err(error) = client
        .newsletter()
        .send_reaction_raw(&jid, server_id, &emoji)
        .await
    {
        core.error(
            Some(channel),
            format!("Could not react to the post: {error}"),
        );
        return;
    }
    refresh_channel_live(&core, &client, &channel, &jid).await;
}

pub async fn vote_channel_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
    option_names: Vec<String>,
) {
    let Some(client) = online_client(&core, client, "vote in the poll") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let mut seen = HashSet::new();
    let mut hashes = Vec::new();
    for name in option_names {
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        hashes.push(compute_option_hash(&name));
    }
    if let Err(error) = client
        .newsletter()
        .send_poll_vote_raw(&jid, server_id, &hashes)
        .await
    {
        core.error(
            Some(channel),
            format!("Could not vote in the poll: {error}"),
        );
        return;
    }
    refresh_channel_live(&core, &client, &channel, &jid).await;
}
