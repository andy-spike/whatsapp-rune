use super::*;

pub fn load_stickers(core: &Core) {
    core.emit(BackendEvent::StickersLoaded(core.sticker_entries()));
}

pub fn import_sticker(core: &Core, path: &std::path::Path) {
    match StickerCatalog::import_webp(&core.cache_dir, path, now()) {
        Ok(entry) => {
            core.update_sticker_catalog(|catalog| catalog.add_imported(entry));
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not import sticker");
            let message = if error.kind() == std::io::ErrorKind::InvalidData {
                "Only WebP stickers can be imported".to_owned()
            } else {
                errors::friendly_action_error(
                    "Couldn't import the sticker. Try again.",
                    &error.to_string(),
                )
            };
            core.error(None, message);
        }
    }
}

pub fn set_sticker_favorite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    favorite: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core
        .get_message(&chat, &id)
        .filter(|m| !m.deleted && matches!(m.kind, MessageKind::Sticker { .. }));
    let path = message
        .as_ref()
        .and_then(|m| m.kind.media())
        .and_then(|m| m.local_path.clone())
        .filter(|p| p.is_file());
    let mut filehash = String::new();
    let mut previous_entry = None;
    let mut changed = false;
    if let (Some(message), Some(path)) = (&message, path) {
        match crate::media::sticker_filehash_of_path(&path) {
            Some(hash) => {
                filehash = hash;
                previous_entry = core
                    .sticker_entries()
                    .into_iter()
                    .find(|entry| entry.filehash == filehash);
                let width = message.kind.media().and_then(|m| m.width);
                let height = message.kind.media().and_then(|m| m.height);
                let timestamp = now();
                changed = core.update_sticker_catalog(|catalog| {
                    catalog.set_favorite(
                        &filehash,
                        favorite,
                        timestamp,
                        Some(path.clone()),
                        width,
                        height,
                    )
                });
            }
            None => core.error(Some(chat.clone()), "Could not read the sticker file"),
        }
    } else if message.is_some() {
        core.error(
            Some(chat.clone()),
            "Download the sticker before saving it to favorites",
        );
    }
    async move {
        if filehash.is_empty() {
            return;
        }
        let Some(message) = message else {
            return;
        };
        let rollback = |core: &Core| {
            if !changed {
                return;
            }
            let was_favorite = previous_entry
                .as_ref()
                .is_some_and(|entry| entry.favorite);
            let prev_ts = previous_entry.as_ref().map_or(0, |entry| entry.last_used);
            let prev_path = previous_entry.as_ref().map(|entry| entry.path.clone());
            let prev_width = previous_entry.as_ref().and_then(|entry| entry.width);
            let prev_height = previous_entry.as_ref().and_then(|entry| entry.height);
            core.update_sticker_catalog(|catalog| {
                if let Some(prev) = &previous_entry
                    && let Some(current) = catalog
                        .entries
                        .iter_mut()
                        .find(|entry| entry.filehash == filehash)
                {
                    *current = prev.clone();
                    return true;
                }
                catalog.set_favorite(
                    &filehash,
                    was_favorite,
                    prev_ts,
                    prev_path,
                    prev_width,
                    prev_height,
                )
            });
        };
        let Some(client) = client else {
            rollback(&core);
            offline(&core, &chat, "sync the sticker favorite");
            return;
        };
        let mut sticker = wa::sync_action_value::StickerAction::default();
        sticker.is_favorite = Some(favorite);
        if let Some(media) = message.kind.media() {
            if !media.mime_type.is_empty() {
                sticker.mimetype = Some(media.mime_type.clone());
            }
            sticker.width = media.width;
            sticker.height = media.height;
            sticker.file_length = media.size_bytes;
        }
        if let Some(raw) = raw_message(&core, &chat, &id)
            && let Some(m) = raw.get_base_message().sticker_message.as_option()
        {
            sticker.direct_path = m.direct_path.clone();
            sticker.media_key = m.media_key.clone();
            sticker.file_enc_sha256 = m.file_enc_sha256.clone();
            if sticker.mimetype.is_none() {
                sticker.mimetype = m.mimetype.clone();
            }
            if sticker.width.is_none() {
                sticker.width = m.width;
            }
            if sticker.height.is_none() {
                sticker.height = m.height;
            }
            if sticker.file_length.is_none() {
                sticker.file_length = m.file_length;
            }
        }
        let mut value = wa::SyncActionValue::default();
        value.sticker_action = MessageField::some(sticker);
        value.timestamp = Some(now().saturating_mul(1000));
        let result = client
            .send_app_state_action(
                &whatsapp_rust::schemas::FAVORITE_STICKER,
                &[filehash.as_str()],
                &value,
            )
            .await;
        if let Err(error) = result {
            rollback(&core);
            tracing::warn!(error = %error, "could not sync sticker favorite");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't sync the sticker favorite. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
