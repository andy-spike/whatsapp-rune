use super::*;

pub async fn create_channel(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    name: String,
    description: Option<String>,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a channel name");
        return;
    }
    let Some(client) = online_client(&core, client, "create the channel") else {
        return;
    };
    let description = description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match client.newsletter().create(&name, description).await {
        Ok(metadata) => {
            core.emit(BackendEvent::Toast {
                message: format!("Created channel {}", metadata.name.trim()),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not create channel");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't create the channel. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn update_channel(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    name: Option<String>,
    description: Option<String>,
) {
    let Some(client) = online_client(&core, client, "update the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let name = name.map(|name| name.trim().to_owned());
    if let Some(name) = &name
        && name.is_empty()
    {
        core.error(Some(channel), "Enter a channel name");
        return;
    }
    let description = description.map(|description| description.trim().to_owned());
    match client
        .newsletter()
        .update(&jid, name.as_deref(), description.as_deref())
        .await
    {
        Ok(_) => {
            core.emit(BackendEvent::Toast {
                message: "Channel updated".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update channel");
            core.error(
                Some(channel),
                errors::friendly_action_error(
                    "Couldn't update the channel. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn delete_channel(core: Arc<Core>, client: Option<Arc<Client>>, channel: ChatId) {
    let Some(client) = online_client(&core, client, "delete the channel") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().delete(&jid).await {
        Ok(()) => {
            core.remove_channel_posts(&channel);
            core.emit(BackendEvent::Toast {
                message: "Channel deleted".to_owned(),
                is_error: false,
            });
            load_channels(core, Some(client)).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not delete channel");
            core.error(
                Some(channel),
                errors::friendly_action_error(
                    "Couldn't delete the channel. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn send_channel_text(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        core.error(Some(channel), "Write a post first");
        return;
    }
    let Some(client) = online_client(&core, client, "publish the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    if let Err(error) = client.send_message(&jid, wa::Message::text(text)).await {
        tracing::warn!(error = %error, "could not publish channel post");
        core.error(
            Some(channel),
            errors::friendly_action_error(
                "Couldn't publish the post. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post published".to_owned(),
        is_error: false,
    });
}

pub async fn send_channel_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    question: String,
    options: Vec<String>,
    max_selections: u32,
) {
    let question = question.trim().to_owned();
    if question.is_empty() {
        core.error(Some(channel), "Enter a question for the poll");
        return;
    }
    let options: Vec<String> = options
        .into_iter()
        .map(|option| option.trim().to_owned())
        .filter(|option| !option.is_empty())
        .collect();
    if options.len() < 2 {
        core.error(Some(channel), "Add at least two options");
        return;
    }
    if options.len() > 12 {
        core.error(Some(channel), "Add at most 12 options");
        return;
    }
    let Some(client) = online_client(&core, client, "publish the poll") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let selectable_count = if max_selections == 1 { 1 } else { 0 };
    if let Err(error) = client
        .newsletter()
        .send_poll(&jid, &question, &options, selectable_count)
        .await
    {
        tracing::warn!(error = %error, "could not publish channel poll");
        core.error(
            Some(channel),
            errors::friendly_action_error(
                "Couldn't publish the poll. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Poll published".to_owned(),
        is_error: false,
    });
}

pub async fn revoke_channel_post(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
) {
    let Some(client) = online_client(&core, client, "delete the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let mut message_id = core
        .channel_posts(&channel)
        .into_iter()
        .find(|post| post.server_id == server_id)
        .map(|post| post.message_id)
        .filter(|id| !id.is_empty());
    if message_id.is_none() {
        match client
            .newsletter()
            .get_messages(&jid, CHANNEL_PAGE_SIZE as u32, None)
            .await
        {
            Ok(messages) => {
                message_id = messages
                    .into_iter()
                    .find(|message| message.server_id == server_id)
                    .and_then(|message| message.message_id)
                    .map(|id| id.as_str().to_owned())
                    .filter(|id| !id.is_empty());
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not load channel post for deletion");
                core.error(
                    Some(channel),
                    errors::friendly_action_error(
                        "Couldn't delete the post. Try again.",
                        &error.to_string(),
                    ),
                );
                return;
            }
        }
    }
    let Some(message_id) = message_id else {
        core.error(Some(channel), "Could not find that post");
        return;
    };
    if let Err(error) = client
        .newsletter()
        .revoke_message_raw(&jid, message_id)
        .await
    {
        tracing::warn!(error = %error, "could not delete channel post");
        core.error(
            Some(channel),
            errors::friendly_action_error(
                "Couldn't delete the post. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post deleted".to_owned(),
        is_error: false,
    });
}
