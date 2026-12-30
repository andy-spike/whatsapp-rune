use super::*;

pub fn status_media_ended(core: &Core, id: &MessageId, error: String) {
    let _ = core.checked(
        core.store
            .update_status_media(id, MediaStatus::Failed(error), None),
    );
    load_statuses(core);
}

pub(crate) fn finish_status_media_ready(core: &Core, id: &MessageId, path: &Path) {
    if core.checked(core.store.update_status_media(id, MediaStatus::Ready, Some(path)))
        != Some(true)
        && core.checked(core.store.media_path_referenced_any(path)) == Some(false)
        && std::fs::canonicalize(path).ok().is_none_or(|canon| {
            canon == path
                || core.checked(core.store.media_path_referenced_any(&canon)) == Some(false)
        })
    {
        let _ = std::fs::remove_file(path);
    }
    load_statuses(core);
}

fn status_media_failure(core: &Core, id: &MessageId, failure: DownloadFailure) {
    match failure {
        DownloadFailure::Transient(_) => {
            status_media_ended(core, id, "Couldn't download".to_owned());
        }
        DownloadFailure::Unavailable => {
            let _ = core.checked(core.store.update_status_media(
                id,
                MediaStatus::Unavailable,
                None,
            ));
            load_statuses(core);
        }
    }
}

fn status_media_reupload_params(source: &dyn Downloadable) -> Option<DownloadParams> {
    let direct_path = source.direct_path()?;
    if source.file_enc_sha256().is_some() {
        return None;
    }
    let key: [u8; 32] = source.media_key()?.try_into().ok()?;
    reupload_download_params(source, direct_path.to_owned(), &key).ok()
}

async fn recover_status_media(
    client: &Client,
    id: &MessageId,
    item: &StatusItem,
    raw: &mut wa::Message,
    path: &Path,
) -> Result<(), DownloadFailure> {
    let (media_key, file_sha256, file_length, app_info) = {
        let source = downloadable(raw).ok_or(DownloadFailure::Unavailable)?;
        let media_key: [u8; 32] = source
            .media_key()
            .and_then(|key| key.try_into().ok())
            .ok_or(DownloadFailure::Unavailable)?;
        let file_sha256: [u8; 32] = source
            .file_sha256()
            .and_then(|hash| hash.try_into().ok())
            .ok_or(DownloadFailure::Unavailable)?;
        (
            media_key,
            file_sha256,
            source.file_length().unwrap_or(0),
            source.app_info(),
        )
    };
    let sender = item
        .wire_author
        .as_deref()
        .and_then(jid::parse)
        .or_else(|| jid::parse(item.author.as_str()));
    let status_jid = Jid::status_broadcast();
    let msg_id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|error| {
        let detail = error.to_string();
        tracing::warn!(error = %detail, "invalid status media id for reupload");
        classify_download_error(&detail)
    })?;
    let reference =
        MessageRef::new(&status_jid, msg_id, sender.as_ref(), item.outgoing).map_err(|error| {
            let detail = error.to_string();
            tracing::warn!(error = %detail, "could not build status media reupload reference");
            classify_download_error(&detail)
        })?;
    let request = MediaReuploadRequest {
        target: reference,
        media_key: &media_key,
    };
    let (direct_path, message_secret) = match client.media_reupload().request(&request).await {
        Ok(MediaRetryResult::Success {
            direct_path,
            message_secret,
        }) => (direct_path, message_secret),
        Ok(MediaRetryResult::NotFound) => {
            tracing::warn!(status_id = %id, "status media reupload not found");
            return Err(DownloadFailure::Unavailable);
        }
        Ok(MediaRetryResult::DecryptionError) => {
            tracing::warn!(status_id = %id, "status media reupload decryption failure");
            return Err(DownloadFailure::Unavailable);
        }
        Ok(MediaRetryResult::GeneralError) => {
            tracing::warn!(status_id = %id, "status media reupload general error");
            return Err(DownloadFailure::Transient("Couldn't download".to_owned()));
        }
        Err(error) => {
            let detail = error.to_string();
            tracing::warn!(error = %detail, status_id = %id, "status media reupload request failed");
            return Err(classify_download_error(&detail));
        }
    };
    tracing::info!(
        status_id = %id,
        has_message_secret = message_secret.is_some(),
        message_secret_len = message_secret.as_ref().map(Vec::len),
        "status media reupload succeeded"
    );
    if direct_path.is_empty() {
        tracing::warn!(status_id = %id, "status media reupload returned no direct path");
        return Err(DownloadFailure::Transient("Couldn't download".to_owned()));
    }
    let params = DownloadParams::reupload(
        direct_path.clone(),
        &media_key,
        &file_sha256,
        file_length,
        app_info,
    )
    .map_err(|error| {
        let detail = error.to_string();
        tracing::warn!(error = %detail, "could not prepare status media reupload download");
        classify_download_error(&detail)
    })?;
    let mut last_error = match fetch_status_file(client, &params, path).await {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    tracing::warn!(error = %last_error, status_id = %id, "status media reupload download failed");
    if let Some(secret) = message_secret.filter(|secret| secret.len() == 32)
        && let Ok(secret_key) = <[u8; 32]>::try_from(secret.as_slice())
    {
        match DownloadParams::reupload(
            direct_path,
            &secret_key,
            &file_sha256,
            file_length,
            app_info,
        ) {
            Ok(fallback) => match fetch_status_file(client, &fallback, path).await {
                Ok(()) => {
                    let _ = patch_media_key(raw, &secret_key);
                    return Ok(());
                }
                Err(error) => {
                    last_error = error;
                    tracing::warn!(
                        error = %last_error,
                        status_id = %id,
                        "status media secret fallback download failed"
                    );
                }
            },
            Err(error) => {
                let detail = error.to_string();
                tracing::warn!(
                    error = %detail,
                    status_id = %id,
                    "could not prepare status media secret fallback download"
                );
            }
        }
    }
    Err(classify_download_error(&last_error))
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
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options
        .open(&partial)
        .await
        .map_err(|e| e.to_string())?
        .into_std()
        .await;
    let mut part_guard = PartFileGuard::new(partial.clone());
    let writer = StatusFileWriter { inner: file };
    let cap = STATUS_DOWNLOAD_MAX_BYTES;
    let download = tokio::time::timeout(
        Duration::from_secs(180),
        client.download_to_writer(source, writer, DownloadLimits::new(cap + 64 * 1024, cap)),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.inner,
        Ok(Err(error)) => {
            return Err(error.to_string());
        }
        Err(_) => {
            return Err("Download timed out".to_owned());
        }
    };
    if let Err(error) = file.sync_all() {
        return Err(error.to_string());
    }
    drop(file);
    tokio::fs::rename(&partial, path)
        .await
        .map_err(|error| error.to_string())?;
    part_guard.disarm();
    Ok(())
}

pub async fn download_status_media(core: Arc<Core>, client: Option<Arc<Client>>, id: MessageId) {
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let Some(items) = core.list_statuses_checked(since) else {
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
        && media.local_path.as_ref().is_some_and(|path| path.is_file())
    {
        load_statuses(&core);
        return;
    }
    let path = media
        .local_path
        .clone()
        .filter(|path| path.is_file())
        .unwrap_or_else(|| core.status_media_path(&id, status_extension(&media.mime_type)));
    if core.checked(
        core.store
            .update_status_media(&id, MediaStatus::Downloading(0.0), None),
    ) != Some(true)
    {
        return;
    }
    load_statuses(&core);
    let Some(client) = client else {
        status_media_failure(&core, &id, classify_download_error(NOT_CONNECTED));
        return;
    };
    let Some(raw_bytes) = core.checked(core.store.get_status_raw_proto(&id)).flatten() else {
        status_media_failure(&core, &id, DownloadFailure::Unavailable);
        return;
    };
    let mut raw = match whatsapp_rust::waproto::codec::message_decode(&raw_bytes) {
        Ok(message) => message,
        Err(_) => {
            status_media_failure(&core, &id, DownloadFailure::Unavailable);
            return;
        }
    };
    if downloadable(&raw).is_none() {
        status_media_failure(&core, &id, DownloadFailure::Unavailable);
        return;
    }
    let media_dir = core.media_dir.clone();
    let dir_result = tokio::task::spawn_blocking(move || {
        crate::domain::platform_fs::create_private_dir(&media_dir)
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|res| res.map_err(|error| error.to_string()));
    if let Err(error) = dir_result {
        status_media_failure(&core, &id, classify_download_error(&error));
        return;
    }
    let primary = {
        let Some(source) = downloadable(&raw) else {
            status_media_failure(&core, &id, DownloadFailure::Unavailable);
            return;
        };
        if let Some(params) = status_media_reupload_params(source) {
            fetch_status_file(&client, &params, &path).await
        } else {
            fetch_status_file(&client, source, &path).await
        }
    };
    match primary {
        Ok(()) => finish_status_media_ready(&core, &id, &path),
        Err(error) => {
            let result = if is_recoverable_error(&error) {
                recover_status_media(&client, &id, &item, &mut raw, &path).await
            } else {
                Err(classify_download_error(&error))
            };
            match result {
                Ok(()) => finish_status_media_ready(&core, &id, &path),
                Err(failure) => status_media_failure(&core, &id, failure),
            }
        }
    }
}

pub async fn mark_status_viewed(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: MessageId,
    author: UserId,
) {
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .list_statuses_checked(since)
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
    let previous = core
        .checked(core.store.list_muted_status_users())
        .is_some_and(|users| users.contains(&user));
    let updated = core
        .checked(core.store.set_status_muted(&user, muted))
        .is_some();
    if updated {
        load_statuses(&core);
    }
    let rollback = |core: &Core| {
        if updated
            && core
                .checked(core.store.set_status_muted(&user, previous))
                .is_some()
        {
            load_statuses(core);
        }
    };
    let Some(client) = client else {
        rollback(&core);
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't update status mute. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let Ok(address) = jid_of(user.as_str()) else {
        rollback(&core);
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
        Err(error) => {
            rollback(&core);
            tracing::warn!(error = %error, "could not update status mute");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't update status mute. Try again.",
                    &error.to_string(),
                ),
                true,
            );
        }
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
            errors::friendly_action_error("Couldn't react to status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .list_statuses_checked(since)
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
            tracing::warn!(error = %error, "could not build status reaction reference");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't react to status. Try again.",
                    &error.to_string(),
                ),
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
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not react to status");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't react to status. Try again.",
                    &error.to_string(),
                ),
                true,
            );
        }
        Err(_) => {
            tracing::warn!("reacting to status timed out");
            status_toast(
                &core,
                errors::friendly_action_error("Couldn't react to status. Try again.", "timed out"),
                true,
            );
        }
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
            errors::friendly_action_error("Couldn't reply to status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let item = core
        .list_statuses_checked(since)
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
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let item = core.checked(core.store.get_status(&id)).flatten();
    let Some(item) = item else {
        status_toast(&core, "This status is no longer available", true);
        return;
    };
    if !item.outgoing {
        status_toast(&core, "You can only delete your own status", true);
        return;
    }
    if item.timestamp < since {
        if core.checked(core.store.delete_status(&id)) == Some(true) {
            super::retry_pending_file_deletes(&core);
            load_statuses(&core);
            status_toast(&core, "Status deleted", false);
        } else {
            status_toast(&core, "Couldn't delete status. Try again.", true);
        }
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't delete status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let effective = match revoke_status_audience(&core, &client, item.audience.as_ref()) {
        Ok(effective) => effective,
        Err(message) => {
            status_toast(&core, message, true);
            return;
        }
    };
    let (privacy, recipients) = status_send_audience(&core, &effective);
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
                super::retry_pending_file_deletes(&core);
                load_statuses(&core);
                status_toast(&core, "Status deleted", false);
            }
        }
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not delete status");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't delete status. Try again.",
                    &error.to_string(),
                ),
                true,
            );
        }
        Err(_) => {
            tracing::warn!("deleting status timed out");
            status_toast(
                &core,
                errors::friendly_action_error("Couldn't delete status. Try again.", "timed out"),
                true,
            );
        }
    }
}

pub fn enrich_status_viewers(core: &Core, viewers: Vec<StatusViewerEntry>) -> Vec<StatusViewerEntry> {
    viewers
        .into_iter()
        .map(|mut viewer| {
            let contact = core.contact(viewer.user_id.as_str());
            if let Some(contact) = &contact {
                let name = contact.display_name();
                if !name.trim().is_empty() {
                    viewer.name = name;
                }
                viewer.avatar_path = contact.avatar_path.clone();
            }
            if viewer.name.trim().is_empty() {
                viewer.name = core.name_of(viewer.user_id.as_str());
            }
            viewer
        })
        .collect()
}

pub fn emit_status_viewers(core: &Core, status_id: &MessageId) {
    let viewers = core
        .checked(core.store.list_status_viewers(status_id))
        .unwrap_or_default();
    let viewers = enrich_status_viewers(core, viewers);
    core.emit(BackendEvent::StatusViewersLoaded {
        status_id: status_id.clone(),
        viewers,
    });
}

pub fn load_status_viewers(core: &Core, status_id: MessageId) {
    emit_status_viewers(core, &status_id);
}
