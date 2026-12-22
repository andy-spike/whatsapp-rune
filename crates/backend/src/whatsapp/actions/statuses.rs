use super::*;

pub fn status_toast(core: &Core, message: impl Into<String>, is_error: bool) {
    let message = message.into();
    let message = if is_error && errors::looks_technical(&message) {
        tracing::warn!(raw = %message, "sanitized technical error before emitting toast");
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
    let since = now().saturating_sub(STATUS_TTL_SECS);
    let Some(items) = core.checked(core.store.list_active_statuses(since)) else {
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
}

pub fn status_recipients(
    own_jid: Option<&str>,
    contacts: &[String],
    audience: Option<&wa::sync_action_value::StatusPrivacyAction>,
    canonical: &dyn Fn(&str) -> String,
) -> (StatusPrivacySetting, Vec<String>) {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let normalize = |raw: &str| -> Option<String> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        let bare = parsed.to_non_ad_string();
        Some(canonical(&bare))
    };
    let listed = |action: &wa::sync_action_value::StatusPrivacyAction| -> HashSet<String> {
        let mut set = HashSet::new();
        for raw in &action.user_jid {
            if let Some(value) = normalize(raw) {
                set.insert(value);
            }
        }
        for list in &action.custom_lists {
            if list.is_selected.unwrap_or(false) {
                for raw in &list.user_jid {
                    if let Some(value) = normalize(raw) {
                        set.insert(value);
                    }
                }
            }
        }
        set
    };
    let mut privacy = StatusPrivacySetting::Contacts;
    let mut filter: Option<(bool, HashSet<String>)> = None;
    if let Some(action) = audience {
        let mode = action.mode.and_then(|value| value.as_known());
        match mode {
            Some(Mode::CONTACTS) => privacy = StatusPrivacySetting::Contacts,
            Some(Mode::ALLOW_LIST) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            Some(Mode::DENY_LIST) => {
                privacy = StatusPrivacySetting::DenyList;
                filter = Some((false, listed(action)));
            }
            Some(Mode::CLOSE_FRIENDS) | Some(Mode::CUSTOM_LIST) | Some(_) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            None => {
                if action.mode.is_some() {
                    privacy = StatusPrivacySetting::AllowList;
                    filter = Some((true, listed(action)));
                }
            }
        }
    }
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    if let Some(own) = own_jid.and_then(normalize) {
        seen.insert(own.clone());
        recipients.push(own);
    }
    for raw in contacts {
        let Some(value) = normalize(raw) else {
            continue;
        };
        let allowed = match &filter {
            Some((allow, set)) => {
                if *allow {
                    set.contains(&value)
                } else {
                    !set.contains(&value)
                }
            }
            None => true,
        };
        if allowed && seen.insert(value.clone()) {
            recipients.push(value);
        }
    }
    (privacy, recipients)
}

pub fn status_audience_recipients(
    own_jid: Option<&str>,
    contacts: &[String],
    audience: &StatusAudience,
    canonical: &dyn Fn(&str) -> String,
) -> (StatusPrivacySetting, Vec<String>) {
    let normalize = |raw: &str| -> Option<String> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        Some(canonical(&parsed.to_non_ad_string()))
    };
    let selected: HashSet<String> = audience
        .users
        .iter()
        .filter_map(|user| normalize(user.as_str()))
        .collect();
    let privacy = match audience.mode {
        StatusAudienceMode::Contacts => StatusPrivacySetting::Contacts,
        StatusAudienceMode::ContactsExcept => StatusPrivacySetting::DenyList,
        StatusAudienceMode::OnlyWith => StatusPrivacySetting::AllowList,
    };
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    if let Some(own) = own_jid.and_then(normalize) {
        seen.insert(own.clone());
        recipients.push(own);
    }
    for raw in contacts {
        let Some(value) = normalize(raw) else {
            continue;
        };
        let allowed = match audience.mode {
            StatusAudienceMode::Contacts => true,
            StatusAudienceMode::ContactsExcept => !selected.contains(&value),
            StatusAudienceMode::OnlyWith => selected.contains(&value),
        };
        if allowed && seen.insert(value.clone()) {
            recipients.push(value);
        }
    }
    if audience.mode == StatusAudienceMode::OnlyWith {
        for value in &selected {
            if seen.insert(value.clone()) {
                recipients.push(value.clone());
            }
        }
    }
    (privacy, recipients)
}

pub fn status_send_audience_for(
    core: &Core,
    client: &Client,
    audience: Option<&StatusAudience>,
) -> (StatusPrivacySetting, Vec<Jid>) {
    let contacts: Vec<String> = core
        .checked(core.store.list_contacts())
        .unwrap_or_default()
        .into_iter()
        .map(|contact| contact.id.0)
        .collect();
    let own = core.own();
    let own_jid = own.pn.clone().or_else(|| {
        let id = own.id();
        (!id.is_empty()).then_some(id)
    });
    let canonical = |raw: &str| core.canonical_str(raw);
    let (privacy, strings) = match audience {
        Some(audience) => {
            status_audience_recipients(own_jid.as_deref(), &contacts, audience, &canonical)
        }
        None => status_recipients(
            own_jid.as_deref(),
            &contacts,
            client.status().audience().as_deref(),
            &canonical,
        ),
    };
    let mut recipients = Vec::new();
    for raw in strings {
        if let Some(parsed) = jid::parse(&raw)
            && !recipients.contains(&parsed)
        {
            recipients.push(parsed);
        }
    }
    (privacy, recipients)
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
    audience: StatusAudience,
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
    let (privacy, recipients) = status_send_audience_for(&core, &client, Some(&audience));
    if recipients.is_empty() {
        status_toast(
            &core,
            "Choose at least one contact for this status",
            true,
        );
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
        timestamp: now(),
        content: StatusContent::Text {
            text,
            background_argb,
            font,
        },
        viewed: true,
        raw_proto: Some(raw.clone()),
        audience: Some(audience),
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

pub async fn post_media_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    path: PathBuf,
    caption: Option<String>,
    audience: StatusAudience,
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
    let (privacy, recipients) = status_send_audience_for(&core, &client, Some(&audience));
    if recipients.is_empty() {
        status_toast(
            &core,
            "Choose at least one contact for this status",
            true,
        );
        return;
    }
    let local_id = super::core::new_message_id();
    let is_image = kind == OutgoingMediaKind::Image;
    let (bytes, mime, width, height, thumbnail, extension) = if is_image {
        let Some(prepared) = super::outgoing::process_outgoing_image(&path, false) else {
            status_toast(&core, "Could not read that photo", true);
            return;
        };
        let (bytes, mime, extension) = if prepared.encoded.is_some() {
            (
                prepared.encoded.clone().unwrap_or_default(),
                "image/jpeg".to_owned(),
                "jpg".to_owned(),
            )
        } else {
            let bytes = match tokio::fs::read(&path).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    status_toast(&core, "Could not read that photo", true);
                    return;
                }
            };
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|ext| !ext.is_empty())
                .unwrap_or_else(|| "jpg".to_owned());
            (
                bytes,
                super::outgoing::mime_for(&path, kind).to_owned(),
                extension,
            )
        };
        (
            bytes,
            mime,
            Some(prepared.width),
            Some(prepared.height),
            Some(prepared.thumbnail),
            extension,
        )
    } else {
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(_) => {
                status_toast(&core, "Could not read that video", true);
                return;
            }
        };
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|ext| !ext.is_empty())
            .unwrap_or_else(|| "mp4".to_owned());
        let thumbnail =
            super::outgoing::generate_jpeg_thumbnail(&path, super::outgoing::THUMBNAIL_MAX_SIDE);
        (
            bytes,
            super::outgoing::mime_for(&path, kind).to_owned(),
            None,
            None,
            thumbnail,
            extension,
        )
    };
    let cached = core.status_media_path(&local_id, &extension);
    let cached = if tokio::fs::create_dir_all(&core.media_dir).await.is_ok()
        && tokio::fs::write(&cached, &bytes).await.is_ok()
    {
        Some(cached)
    } else {
        None
    };
    let mut thumbnail_path = None;
    if let (Some(cached), Some(thumb_bytes)) = (cached.as_ref(), thumbnail.as_ref())
        && !thumb_bytes.is_empty()
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        if tokio::fs::write(&thumb_path, thumb_bytes).await.is_ok() {
            thumbnail_path = Some(thumb_path);
        }
    }
    let upload_type = if is_image {
        MediaType::Image
    } else {
        MediaType::Video
    };
    let uploaded = tokio::time::timeout(
        Duration::from_secs(180),
        client.upload(bytes.clone(), upload_type, UploadOptions::new()),
    )
    .await;
    let upload = match uploaded {
        Ok(Ok(upload)) => upload,
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not upload status media");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't upload status media. Try again.",
                    &error.to_string(),
                ),
                true,
            );
            return;
        }
        Err(_) => {
            tracing::warn!("uploading status media timed out");
            status_toast(
                &core,
                errors::friendly_action_error(
                    "Couldn't upload status media. Try again.",
                    "timed out",
                ),
                true,
            );
            return;
        }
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
    let thumb_bytes = thumbnail.clone().unwrap_or_default();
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
        size_bytes: Some(bytes.len() as u64),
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
        timestamp: now(),
        content,
        viewed: true,
        raw_proto: Some(raw.clone()),
        audience: Some(audience),
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw)))
        .is_some()
    {
        load_statuses(&core);
        status_toast(&core, "Status posted", false);
    }
}
