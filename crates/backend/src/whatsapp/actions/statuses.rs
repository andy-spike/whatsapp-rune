use super::*;

pub fn status_toast(core: &Core, message: impl Into<String>, is_error: bool) {
    let message = message.into();
    let message = if is_error && errors::looks_technical(&message) {
        tracing::warn!(raw = %crate::diagnostics::redact(&message), "sanitized technical error before emitting toast");
        errors::sanitize_user_error(&message)
    } else {
        message
    };
    core.emit(BackendEvent::Toast { message, is_error });
}

pub fn status_group_rank(group: &StatusAuthorGroup) -> u8 {
    if group.is_own {
        0
    } else if group.muted {
        3
    } else if group.unviewed_count > 0 {
        1
    } else {
        2
    }
}

pub fn load_statuses(core: &Core) {
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    let items = if core.has_server_clock() {
        core.checked(core.store.list_active_statuses(since))
    } else {
        core.checked(core.store.list_statuses_unpruned(since))
    };
    let Some(items) = items else {
        return;
    };
    let muted: HashSet<UserId> = core
        .checked(core.store.list_muted_status_users())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let own = core.own();
    let own_id = own.id();
    let own_user = (!own_id.is_empty()).then(|| UserId::new(core.canonical_str(&own_id)));
    let mut grouped: Vec<StatusAuthorGroup> = Vec::new();
    for mut item in items {
        let raw_author = item.author.0.clone();
        let author = if item.outgoing || own.is(&raw_author) {
            own_user
                .as_ref()
                .map(|user| user.0.clone())
                .unwrap_or_else(|| core.canonical_str(&raw_author))
        } else {
            core.canonical_str(&raw_author)
        };
        item.author = UserId::new(author.clone());
        if let Some(group) = grouped.iter_mut().find(|group| group.author.0 == author) {
            group.items.push(item);
        } else {
            grouped.push(StatusAuthorGroup {
                author: UserId::new(author),
                author_name: String::new(),
                avatar_path: None,
                is_own: false,
                muted: false,
                items: vec![item],
                latest_timestamp: 0,
                unviewed_count: 0,
            });
        }
    }
    for group in &mut grouped {
        group
            .items
            .sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)));
        group.latest_timestamp = group
            .items
            .iter()
            .map(|item| item.timestamp)
            .max()
            .unwrap_or(0);
        group.is_own = own_user.as_ref() == Some(&group.author)
            || own.is(group.author.as_str())
            || group.items.iter().any(|item| item.outgoing);
        group.muted = !group.is_own && muted.contains(&group.author);
        group.unviewed_count = if group.is_own {
            0
        } else {
            group.items.iter().filter(|item| !item.viewed).count()
        };
        let contact = core.contact(group.author.as_str());
        group.avatar_path = contact.as_ref().and_then(|c| c.avatar_path.clone());
        let contact_name = contact
            .as_ref()
            .map(ContactInfo::display_name)
            .filter(|name| !name.trim().is_empty());
        group.author_name = match contact_name {
            Some(name) => name,
            None if group.is_own => "You".to_owned(),
            None => group
                .items
                .last()
                .map(|item| item.author_name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| core.name_of(group.author.as_str())),
        };
    }
    grouped.sort_by(|a, b| {
        status_group_rank(a)
            .cmp(&status_group_rank(b))
            .then_with(|| b.latest_timestamp.cmp(&a.latest_timestamp))
            .then_with(|| a.author.cmp(&b.author))
    });
    core.emit(BackendEvent::StatusesLoaded(grouped));
    let archived = load_archived_statuses(core, since);
    core.emit(BackendEvent::ArchivedStatusesLoaded(archived));
}

fn load_archived_statuses(core: &Core, since: i64) -> Vec<ArchivedStatus> {
    if !core.settings().status_archive_enabled {
        if core.has_server_clock()
            && core
                .checked(core.store.delete_archived_own_statuses(since))
                .is_some_and(|removed| removed > 0)
        {
            super::retry_pending_file_deletes(core);
        }
        return Vec::new();
    }
    let items = core
        .checked(core.store.list_archived_own_statuses(since))
        .unwrap_or_default();
    items
        .into_iter()
        .map(|status| {
            let viewers = core
                .checked(core.store.list_status_viewers(&status.id))
                .unwrap_or_default();
            let viewers = status_viewers::enrich_status_viewers(core, viewers);
            ArchivedStatus { status, viewers }
        })
        .collect()
}

pub fn clear_archived_statuses(core: &Core) {
    let since = core.effective_now().saturating_sub(STATUS_TTL_SECS);
    match core.checked(core.store.delete_archived_own_statuses(since)) {
        Some(removed) if removed > 0 => {
            super::retry_pending_file_deletes(core);
            load_statuses(core);
            status_toast(core, "Archived statuses deleted", false);
        }
        Some(_) => status_toast(core, "No archived statuses", false),
        None => status_toast(core, "Couldn't delete archived statuses. Try again.", true),
    }
}

pub fn own_status_author(core: &Core) -> (String, String) {
    let own = core.own();
    let id = core.canonical_str(&own.id());
    let wire = own
        .pn
        .clone()
        .or_else(|| own.lid.clone())
        .unwrap_or_else(|| id.clone());
    (id, wire)
}

pub async fn post_text_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    text: String,
    background_argb: u32,
    font: i32,
    audience: StatusAudienceChoice,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        status_toast(&core, "Write something for your status", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't post status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let (author, wire_author) = own_status_author(&core);
    if author.is_empty() {
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't post status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    }
    let effective = match resolve_status_choice(&core, &client, &audience) {
        Ok(effective) => effective,
        Err(message) => {
            status_toast(&core, message, true);
            return;
        }
    };
    let (privacy, recipients) = status_send_audience(&core, &effective);
    if recipients.is_empty() {
        status_toast(&core, "Choose at least one contact for this status", true);
        return;
    }
    let font_type = wa::message::extended_text_message::FontType::from_i32(font)
        .unwrap_or(wa::message::extended_text_message::FontType::SYSTEM);
    let options = StatusSendOptions::default().with_privacy(privacy);
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        client
            .status()
            .send_text(&text, background_argb, font_type, &recipients, options),
    )
    .await;
    let result = match result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not post status");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't post status. Try again.",
                    &error.to_string(),
                ),
                true,
            );
            return;
        }
        Err(_) => {
            tracing::warn!("posting status timed out");
            status_toast(
                &core,
                errors::friendly_action_error("Couldn't post status. Try again.", "timed out"),
                true,
            );
            return;
        }
    };
    let id = if result.message_id.as_str().is_empty() {
        super::core::new_message_id()
    } else {
        MessageId::new(result.message_id.as_str())
    };
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*result.message);
    let item = StatusItem {
        id,
        author: UserId::new(author),
        author_name: "You".to_owned(),
        wire_author: Some(wire_author),
        outgoing: true,
        timestamp: core.effective_now(),
        content: StatusContent::Text {
            text,
            background_argb,
            font,
        },
        viewed: true,
        raw_proto: Some(raw.clone()),
        audience: Some(effective),
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw)))
        .is_some()
    {
        load_statuses(&core);
        status_toast(&core, "Status posted", false);
    }
}

pub fn status_extension(mime: &str) -> &'static str {
    let subtype = mime
        .split(';')
        .next()
        .and_then(|value| value.split('/').nth(1))
        .unwrap_or("");
    match subtype.trim() {
        "jpeg" | "jpg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "mp4" => "mp4",
        "quicktime" => "mov",
        "3gpp" => "3gp",
        "webm" => "webm",
        _ => "bin",
    }
}

pub(crate) struct StagedStatusCleanup {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl StagedStatusCleanup {
    fn new() -> Self {
        Self {
            paths: Vec::new(),
            armed: true,
        }
    }

    fn track(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagedStatusCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for path in &self.paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn write_status_file_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "target has no parent")
    })?;
    let parent_owned = parent.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::domain::platform_fs::create_private_dir(&parent_owned)
    })
    .await
    .map_err(std::io::Error::other)??;
    let seq = AVATAR_PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("file"));
    let temp = parent.join(format!(".{name}.{}.{seq}.part", std::process::id()));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temp).await?;
    let mut part_guard = PartFileGuard::new(temp.clone());
    file.write_all(bytes).await?;
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(&temp, path).await?;
    part_guard.disarm();
    Ok(())
}

pub(crate) async fn stage_status_media_bytes(
    core: &Core,
    local_id: &MessageId,
    extension: &str,
    bytes: &[u8],
    thumbnail: Option<&[u8]>,
) -> (Option<PathBuf>, Option<PathBuf>, StagedStatusCleanup) {
    let mut cleanup = StagedStatusCleanup::new();
    let media_path = core.status_media_path(local_id, extension);
    cleanup.track(media_path.clone());
    let cached = if write_status_file_private_atomic(&media_path, bytes)
        .await
        .is_ok()
    {
        Some(media_path)
    } else {
        None
    };
    let mut thumbnail_path = None;
    if let (Some(cached), Some(thumb_bytes)) = (cached.as_ref(), thumbnail)
        && !thumb_bytes.is_empty()
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        cleanup.track(thumb_path.clone());
        if write_status_file_private_atomic(&thumb_path, thumb_bytes)
            .await
            .is_ok()
        {
            thumbnail_path = Some(thumb_path);
        }
    }
    (cached, thumbnail_path, cleanup)
}

async fn copy_status_file_private_atomic(source: &Path, target: &Path) -> std::io::Result<()> {
    let parent = target.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "target has no parent")
    })?;
    let parent_owned = parent.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::domain::platform_fs::create_private_dir(&parent_owned)
    })
    .await
    .map_err(std::io::Error::other)??;
    let seq = AVATAR_PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("file"));
    let temp = parent.join(format!(".{name}.{}.{seq}.part", std::process::id()));
    let mut reader = tokio::fs::File::open(source).await?;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut writer = options.open(&temp).await?;
    let mut part_guard = PartFileGuard::new(temp.clone());
    tokio::io::copy(&mut reader, &mut writer).await?;
    writer.sync_all().await?;
    drop(writer);
    tokio::fs::rename(&temp, target).await?;
    part_guard.disarm();
    Ok(())
}

async fn stage_status_media_file(
    core: &Core,
    local_id: &MessageId,
    extension: &str,
    source: &Path,
    thumbnail: Option<&[u8]>,
) -> (Option<PathBuf>, Option<PathBuf>, StagedStatusCleanup) {
    let mut cleanup = StagedStatusCleanup::new();
    let media_path = core.status_media_path(local_id, extension);
    cleanup.track(media_path.clone());
    let cached = if copy_status_file_private_atomic(source, &media_path)
        .await
        .is_ok()
    {
        Some(media_path)
    } else {
        None
    };
    let mut thumbnail_path = None;
    if let (Some(cached), Some(thumb_bytes)) = (cached.as_ref(), thumbnail)
        && !thumb_bytes.is_empty()
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        cleanup.track(thumb_path.clone());
        if write_status_file_private_atomic(&thumb_path, thumb_bytes)
            .await
            .is_ok()
        {
            thumbnail_path = Some(thumb_path);
        }
    }
    (cached, thumbnail_path, cleanup)
}

#[cfg(test)]
pub(crate) async fn stage_status_media(
    core: &Core,
    local_id: &MessageId,
    extension: &str,
    bytes: Vec<u8>,
    thumbnail: Option<&[u8]>,
) -> (Option<PathBuf>, Option<PathBuf>, StagedStatusCleanup) {
    stage_status_media_bytes(core, local_id, extension, &bytes, thumbnail).await
}

pub async fn post_media_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    path: PathBuf,
    caption: Option<String>,
    audience: StatusAudienceChoice,
) {
    let caption = caption
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let kind = crate::media::infer_outgoing_kind(&path);
    if !matches!(kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video) {
        status_toast(&core, "Choose a photo or video for your status", true);
        return;
    }
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_file() && meta.len() > 0 => meta,
        _ => {
            status_toast(&core, "Could not read that file", true);
            return;
        }
    };
    if metadata.len() > 2 * 1024 * 1024 * 1024 {
        status_toast(&core, "Status media must be smaller than 2 GB", true);
        return;
    }
    let Some(client) = client else {
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't post status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    };
    let (author, wire_author) = own_status_author(&core);
    if author.is_empty() {
        status_toast(
            &core,
            errors::friendly_action_error("Couldn't post status. Try again.", NOT_CONNECTED),
            true,
        );
        return;
    }
    let effective = match resolve_status_choice(&core, &client, &audience) {
        Ok(effective) => effective,
        Err(message) => {
            status_toast(&core, message, true);
            return;
        }
    };
    let (privacy, recipients) = status_send_audience(&core, &effective);
    if recipients.is_empty() {
        status_toast(&core, "Choose at least one contact for this status", true);
        return;
    }
    let local_id = super::core::new_message_id();
    let is_image = kind == OutgoingMediaKind::Image;
    let (
        upload,
        mime,
        width,
        height,
        thumbnail,
        byte_len,
        cached,
        thumbnail_path,
        mut cleanup,
    ) = if is_image {
        let img_path = path.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            super::outgoing::process_outgoing_image(&img_path, false)
        })
        .await
        .ok()
        .flatten();
        let Some(prepared) = prepared else {
            status_toast(&core, "Could not read that photo", true);
            return;
        };
        let Some(bytes) = prepared.encoded else {
            status_toast(&core, "Could not read that photo", true);
            return;
        };
        let byte_len = bytes.len() as u64;
        let (cached, thumbnail_path, cleanup) = stage_status_media_bytes(
            &core,
            &local_id,
            "jpg",
            &bytes,
            Some(&prepared.thumbnail),
        )
        .await;
        let upload = match super::outgoing::upload_bytes_media(
            &core,
            &client,
            bytes,
            MediaType::Image,
        )
        .await
        {
            Ok(upload) => upload,
            Err(error) => {
                tracing::warn!(error = %error, "could not upload status media");
                status_toast(
                    &core,
                    errors::friendly_action_error(
                        "Couldn't upload status media. Try again.",
                        &error,
                    ),
                    true,
                );
                return;
            }
        };
        (
            upload,
            "image/jpeg".to_owned(),
            Some(prepared.width),
            Some(prepared.height),
            Some(prepared.thumbnail),
            byte_len,
            cached,
            thumbnail_path,
            cleanup,
        )
    } else {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|ext| !ext.is_empty())
            .unwrap_or_else(|| "mp4".to_owned());
        let stripped = match super::outgoing::strip_video_to_private_temp(
            &core.cache_dir,
            &path,
            &extension,
        )
        .await
        {
            Ok(stripped) => stripped,
            Err(error) => {
                tracing::warn!(error = %error, "could not strip status video metadata");
                status_toast(&core, crate::media::video_prep_user_error(&error), true);
                return;
            }
        };
        let stripped_path = stripped.path().to_path_buf();
        let byte_len = match tokio::fs::metadata(&stripped_path).await {
            Ok(meta) if meta.is_file() && meta.len() > 0 => meta.len(),
            _ => {
                status_toast(&core, "Couldn't prepare the video for sending.", true);
                return;
            }
        };
        let thumb_path = stripped_path.clone();
        let cache_dir = core.cache_dir.clone();
        let thumbnail = tokio::task::spawn_blocking(move || {
            super::extract_video_thumbnail_bytes(&cache_dir, &thumb_path)
        })
        .await
        .ok()
        .flatten();
        let (cached, thumbnail_path, cleanup) = stage_status_media_file(
            &core,
            &local_id,
            &extension,
            &stripped_path,
            thumbnail.as_deref(),
        )
        .await;
        let upload_path = cached.as_deref().unwrap_or(stripped_path.as_path());
        let upload = match super::outgoing::upload_file_media(
            &core,
            &client,
            upload_path,
            MediaType::Video,
            byte_len,
        )
        .await
        {
            Ok(upload) => upload,
            Err(error) => {
                tracing::warn!(error = %error, "could not upload status media");
                status_toast(
                    &core,
                    errors::friendly_action_error(
                        "Couldn't upload status media. Try again.",
                        &error,
                    ),
                    true,
                );
                return;
            }
        };
        (
            upload,
            super::outgoing::mime_for(&path, kind).to_owned(),
            None,
            None,
            thumbnail,
            byte_len,
            cached,
            thumbnail_path,
            cleanup,
        )
    };
    let wa_id = match whatsapp_rust::MessageId::new(local_id.as_str()) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(error = %error, "could not build status message id");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't post status. Try again.",
                    &error.to_string(),
                ),
                true,
            );
            return;
        }
    };
    let options = StatusSendOptions::default()
        .with_privacy(privacy)
        .with_message_id(wa_id);
    let thumb_bytes = thumbnail.unwrap_or_default();
    let sent = if is_image {
        tokio::time::timeout(
            Duration::from_secs(90),
            client.status().send_image(
                upload,
                thumb_bytes,
                caption.as_deref(),
                &recipients,
                options,
            ),
        )
        .await
    } else {
        tokio::time::timeout(
            Duration::from_secs(90),
            client.status().send_video(
                upload,
                thumb_bytes,
                0,
                caption.as_deref(),
                &recipients,
                options,
            ),
        )
        .await
    };
    let result = match sent {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not post status");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't post status. Try again.",
                    &error.to_string(),
                ),
                true,
            );
            return;
        }
        Err(_) => {
            tracing::warn!("posting status timed out");
            status_toast(
                &core,
                errors::friendly_action_error("Couldn't post status. Try again.", "timed out"),
                true,
            );
            return;
        }
    };
    let final_id = if result.message_id.as_str().is_empty() {
        local_id
    } else {
        MessageId::new(result.message_id.as_str())
    };
    let media = MediaMeta {
        mime_type: mime,
        size_bytes: Some(byte_len),
        width,
        height,
        local_path: cached,
        thumbnail_path,
        status: MediaStatus::Ready,
        remote_ref: None,
    };
    let content = if is_image {
        StatusContent::Image {
            media,
            caption: caption.clone(),
        }
    } else {
        StatusContent::Video {
            media,
            caption: caption.clone(),
            duration_secs: None,
        }
    };
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*result.message);
    let item = StatusItem {
        id: final_id,
        author: UserId::new(author),
        author_name: "You".to_owned(),
        wire_author: Some(wire_author),
        outgoing: true,
        timestamp: core.effective_now(),
        content,
        viewed: true,
        raw_proto: Some(raw.clone()),
        audience: Some(effective),
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw)))
        .is_some()
    {
        cleanup.disarm();
        load_statuses(&core);
        status_toast(&core, "Status posted", false);
    }
}
