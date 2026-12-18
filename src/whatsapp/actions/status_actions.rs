use super::*;

pub fn status_media_ended(core: &Core, id: &MessageId, error: String) {
    let _ = core.checked(core.store.update_status_media(
        id,
        MediaStatus::Failed(error),
        None,
    ));
    load_statuses(core);
}

pub struct StatusFileWriter {
    inner: std::fs::File,
}

impl Write for StatusFileWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for StatusFileWriter {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl DownloadWriter for StatusFileWriter {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.inner.set_len(len)
    }
}

pub const STATUS_DOWNLOAD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub async fn fetch_status_file(
    client: &Client,
    source: &dyn Downloadable,
    path: &Path,
) -> Result<(), String> {
    let partial = path.with_extension("part");
    let file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
    let writer = StatusFileWriter { inner: file };
    let cap = STATUS_DOWNLOAD_MAX_BYTES;
    let download = tokio::time::timeout(
        Duration::from_secs(180),
        client.download_to_writer(
            source,
            writer,
            DownloadLimits::new(cap + 64 * 1024, cap),
        ),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.inner,
        Ok(Err(error)) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error.to_string());
        }
        Err(_) => {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err("Download timed out".to_owned());
        }
    };
    if let Err(error) = file.sync_all() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error.to_string());
    }
    drop(file);
    tokio::fs::rename(&partial, path)
        .await
        .map_err(|error| error.to_string())
}

pub async fn download_status_media(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let Some(items) = core.checked(core.store.list_active_statuses(since)) else {
        return;
    };
    let Some(item) = items.into_iter().find(|item| item.id == id) else {
        load_statuses(&core);
        return;
    };
    let Some(media) = item.content.media().cloned() else {
        return;
    };
    if media.status == MediaStatus::Ready
        && media
            .local_path
            .as_ref()
            .is_some_and(|path| path.is_file())
    {
        load_statuses(&core);
        return;
    }
    let path = media
        .local_path
        .clone()
        .filter(|path| path.is_file())
        .unwrap_or_else(|| core.status_media_path(&id, status_extension(&media.mime_type)));
    if core.checked(core.store.update_status_media(
        &id,
        MediaStatus::Downloading(0.0),
        None,
    )) != Some(true)
    {
        return;
    }
    load_statuses(&core);
    let Some(client) = client else {
        status_media_ended(&core, &id, NOT_CONNECTED.to_owned());
        return;
    };
    let Some(raw_bytes) = core.checked(core.store.get_status_raw_proto(&id)).flatten() else {
        status_media_ended(
            &core,
            &id,
            "The status media is no longer available".to_owned(),
        );
        return;
    };
    let raw = match whatsapp_rust::waproto::codec::message_decode(&raw_bytes) {
        Ok(message) => message,
        Err(_) => {
            status_media_ended(
                &core,
                &id,
                "The status media is no longer available".to_owned(),
            );
            return;
        }
    };
    let Some(source) = downloadable(&raw) else {
        status_media_ended(
            &core,
            &id,
            "The status media is no longer available".to_owned(),
        );
        return;
    };
    if let Err(error) = tokio::fs::create_dir_all(&core.media_dir).await {
        status_media_ended(&core, &id, error.to_string());
        return;
    }
    match fetch_status_file(&client, source, &path).await {
        Ok(()) => {
            let _ = core.checked(core.store.update_status_media(
                &id,
                MediaStatus::Ready,
                Some(&path),
            ));
            load_statuses(&core);
        }
        Err(error) => status_media_ended(&core, &id, error),
    }
}

pub async fn mark_status_viewed(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        load_statuses(&core);
        return;
    };
    let changed = core.checked(core.store.mark_status_viewed(&id)) == Some(true);
    if changed {
        load_statuses(&core);
    }
    if item.outgoing || item.viewed {
        return;
    }
    let Some(client) = client else {
        return;
    };
    let sender = item
        .wire_author
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(author.as_str()));
    let status_jid = Jid::status_broadcast();
    if let Err(error) = client
        .mark_as_read(&status_jid, sender.as_ref(), &[id.as_str()])
        .await
    {
        tracing::debug!(%error, "could not send status read receipt");
    }
}

pub async fn set_status_muted(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    muted: bool,
) {
    let canonical = core.canonical_str(user.as_str());
    let user = UserId::new(canonical);
    if core
        .checked(core.store.set_status_muted(&user, muted))
        .is_some()
    {
        load_statuses(&core);
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not update status mute: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let Ok(address) = jid_of(user.as_str()) else {
        status_toast(&core, "Invalid contact address", true);
        return;
    };
    match client
        .chat_actions()
        .set_user_status_mute(&address, muted)
        .await
    {
        Ok(()) => status_toast(
            &core,
            if muted {
                "Status muted"
            } else {
                "Status unmuted"
            },
            false,
        ),
        Err(error) => status_toast(&core, format!("Could not update status mute: {error}"), true),
    }
}

pub async fn react_to_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
    emoji: String,
) {
    let emoji = emoji.trim().to_owned();
    if emoji.is_empty() {
        status_toast(&core, "Choose a reaction", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not react to status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    let Some(sender) = item
        .wire_author
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(author.as_str()))
    else {
        status_toast(
            &core,
            "Could not react to status: the author is unavailable",
            true,
        );
        return;
    };
    let Ok(wa_id) = whatsapp_rust::MessageId::new(id.as_str()) else {
        status_toast(&core, "Could not react to status: invalid status id", true);
        return;
    };
    let status_jid = Jid::status_broadcast();
    let reference = match MessageRef::new(&status_jid, wa_id, Some(&sender), item.outgoing) {
        Ok(reference) => reference,
        Err(error) => {
            status_toast(
                &core,
                format!("Could not react to status: {error}"),
                true,
            );
            return;
        }
    };
    match tokio::time::timeout(
        Duration::from_secs(30),
        client.send_reaction(&reference, &emoji),
    )
    .await
    {
        Ok(Ok(_)) => status_toast(&core, format!("Reacted {emoji}"), false),
        Ok(Err(error)) => status_toast(&core, format!("Could not react to status: {error}"), true),
        Err(_) => status_toast(&core, "Could not react to status: timed out", true),
    }
}

pub async fn reply_to_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        status_toast(&core, "Write a reply first", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not reply to status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    let Some(delivery) = super::outgoing::status_reply(&core, &author, &item, text) else {
        status_toast(&core, "Could not reply to status", true);
        return;
    };
    let chat = delivery.chat.clone();
    let message_id = delivery.id.clone();
    super::outgoing::deliver(core.clone(), Some(client), delivery).await;
    if core
        .get_message(&chat, &message_id)
        .is_some_and(|message| message.receipt != ReceiptState::Failed)
    {
        status_toast(&core, "Reply sent", false);
    }
}

pub async fn delete_own_status(core: Arc<Core>, client: Option<Arc<Client>>, id: MessageId) {
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .checked(core.store.list_active_statuses(since))
        .unwrap_or_default()
        .into_iter()
        .find(|item| item.id == id);
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    if !item.outgoing {
        status_toast(&core, "You can only delete your own status", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            format!("Could not delete status: {NOT_CONNECTED}"),
            true,
        );
        return;
    };
    let (privacy, recipients) = status_send_audience(&core, &client);
    if recipients.is_empty() {
        status_toast(
            &core,
            "No recipients are available to revoke this status",
            true,
        );
        return;
    }
    let Ok(wa_id) = whatsapp_rust::MessageId::new(id.as_str()) else {
        status_toast(&core, "Could not delete status: invalid status id", true);
        return;
    };
    let options = StatusSendOptions::default().with_privacy(privacy);
    match tokio::time::timeout(
        Duration::from_secs(60),
        client.status().revoke(wa_id, &recipients, options),
    )
    .await
    {
        Ok(Ok(_)) => {
            if core.checked(core.store.delete_status(&id)) == Some(true) {
                load_statuses(&core);
                status_toast(&core, "Status deleted", false);
            }
        }
        Ok(Err(error)) => status_toast(&core, format!("Could not delete status: {error}"), true),
        Err(_) => status_toast(&core, "Could not delete status: timed out", true),
    }
}
