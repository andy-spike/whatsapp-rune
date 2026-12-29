use super::*;

use sha2::{Digest, Sha256};
use whatsapp_rust::MediaReuploadError;

use crate::storage::MediaShaSibling;

fn remove_if_unreferenced(core: &Core, path: &Path) {
    if core.checked(core.store.media_path_referenced_any(path)) != Some(false) {
        return;
    }
    if let Ok(canon) = std::fs::canonicalize(path)
        && canon != path
        && core.checked(core.store.media_path_referenced_any(&canon)) != Some(false)
    {
        return;
    }
    let _ = std::fs::remove_file(path);
}

pub fn finish_media_ready(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    path: &Path,
    sound_path: Option<&Path>,
) -> bool {
    match core.checked(
        core.store
            .update_media(chat, id, &MediaStatus::Ready, Some(path), None),
    ) {
        Some(true) => {
            if let Some(media) = core
                .get_message(chat, id)
                .and_then(|m| m.kind.media().cloned())
            {
                core.emit(BackendEvent::MediaUpdated {
                    chat: chat.clone(),
                    message_id: id.clone(),
                    media,
                });
            }
            true
        }
        Some(false) => {
            remove_if_unreferenced(core, path);
            if let Some(sound) = sound_path {
                remove_if_unreferenced(core, sound);
            }
            false
        }
        None => false,
    }
}

pub(super) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub(super) fn reupload_params_if_needed(
    source: &dyn Downloadable,
) -> Result<Option<DownloadParams>, String> {
    let Some(direct_path) = source.direct_path() else {
        return Ok(None);
    };
    if source.file_enc_sha256().is_some() {
        return Ok(None);
    }
    let Some(media_key) = source.media_key() else {
        return Ok(None);
    };
    if source.file_sha256().is_none() {
        return Ok(None);
    }
    let key: [u8; 32] = media_key
        .try_into()
        .map_err(|_| "The media key is invalid".to_owned())?;
    reupload_download_params(source, direct_path.to_owned(), &key).map(Some)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn fetch_from_raw(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    id: &MessageId,
    raw: &wa::Message,
    media: &MediaMeta,
    path: &Path,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let source = downloadable(raw).ok_or_else(|| "The file is no longer available".to_owned())?;
    if let Some(params) = reupload_params_if_needed(source)? {
        let writer = ProgressWriter::new(core, chat, id, media, path)?;
        fetch_to(client, &params, writer, path, cap, timeout).await
    } else {
        let writer = ProgressWriter::new(core, chat, id, media, path)?;
        fetch_to(client, source, writer, path, cap, timeout).await
    }
}

pub(super) async fn verified_copy(source: &Path, dest: &Path, expected: &[u8; 32]) -> bool {
    let Ok(bytes) = tokio::fs::read(source).await else {
        return false;
    };
    if sha256_bytes(&bytes) != *expected {
        return false;
    }
    if source == dest {
        return true;
    }
    if let Some(parent) = dest.parent() {
        let parent = parent.to_path_buf();
        let dir_res = tokio::task::spawn_blocking(move || {
            crate::domain::platform_fs::create_private_dir(&parent)
        })
        .await;
        match dir_res {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "could not create media directory");
                return false;
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not create media directory");
                return false;
            }
        }
    }
    if tokio::fs::hard_link(source, dest).await.is_ok() {
        return true;
    }
    let dest_owned = dest.to_path_buf();
    match tokio::task::spawn_blocking(move || {
        crate::domain::platform_fs::write_private_atomic(&dest_owned, &bytes)
    })
    .await
    {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not copy reused media");
            false
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not copy reused media");
            false
        }
    }
}

pub(super) async fn reuse_local_media(
    core: &Core,
    message: &MessageItem,
    expected: &[u8; 32],
    siblings: &[MediaShaSibling],
    dest: &Path,
) -> bool {
    if matches!(message.kind, MessageKind::Sticker { .. }) {
        let filehash = crate::media::base64_encode(expected);
        let entry = core
            .sticker_entries()
            .into_iter()
            .find(|entry| entry.filehash == filehash && entry.path.is_file());
        if let Some(entry) = entry
            && verified_copy(&entry.path, dest, expected).await
        {
            tracing::info!(message_id = %message.id, "reused local sticker for media download");
            return true;
        }
    }
    for sibling in siblings {
        let Some(existing) = sibling.local_path.as_ref().filter(|path| path.is_file()) else {
            continue;
        };
        if verified_copy(existing, dest, expected).await {
            tracing::info!(
                message_id = %message.id,
                "reused local sibling media for download"
            );
            return true;
        }
        tracing::warn!(
            path = %existing.display(),
            "local sibling media failed hash validation"
        );
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn try_sibling_downloads(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    id: &MessageId,
    message: &MessageItem,
    expected_sha256: &[u8; 32],
    current_direct_path: Option<&str>,
    siblings: &[MediaShaSibling],
    path: &Path,
    media: &MediaMeta,
    cap: u64,
    timeout: Duration,
) -> bool {
    let mut seen_paths = HashSet::new();
    if let Some(current) = current_direct_path {
        seen_paths.insert(current.to_owned());
    }
    let mut candidates: Vec<(bool, wa::Message)> = Vec::new();
    for sibling in siblings {
        let Some(bytes) = sibling.raw_proto.as_deref() else {
            continue;
        };
        let Ok(decoded) = whatsapp_rust::waproto::codec::message_decode(bytes) else {
            continue;
        };
        let decoded = decoded.into_base_message();
        if media_file_sha256(&decoded) != Some(expected_sha256.as_slice()) {
            continue;
        }
        let Some(direct_path) = downloadable(&decoded)
            .and_then(|source| source.direct_path())
            .map(str::to_owned)
        else {
            continue;
        };
        if direct_path.is_empty() || !seen_paths.insert(direct_path) {
            continue;
        }
        candidates.push((sibling.timestamp > message.timestamp, decoded));
    }
    candidates.sort_by_key(|(newer, _)| !*newer);
    for (_, sibling_message) in candidates.into_iter().take(3) {
        match fetch_from_raw(
            core,
            client,
            chat,
            id,
            &sibling_message,
            media,
            path,
            cap,
            timeout,
        )
        .await
        {
            Ok(()) => {
                tracing::info!(
                    message_id = %message.id,
                    "downloaded sibling media from CDN"
                );
                return true;
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    message_id = %message.id,
                    "sibling media download failed"
                );
            }
        }
    }
    false
}

fn persist_raw(core: &Core, chat: &ChatId, id: &MessageId, raw: &wa::Message) {
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(raw);
    let _ = core.checked(core.store.set_raw_message(chat, id, &encoded));
}

#[allow(clippy::too_many_arguments)]
async fn download_params(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    id: &MessageId,
    media: &MediaMeta,
    path: &Path,
    params: &DownloadParams,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let writer = ProgressWriter::new(core, chat, id, media, path)?;
    fetch_to(client, params, writer, path, cap, timeout).await
}

#[allow(clippy::too_many_arguments)]
pub async fn recover_media_once(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    message: &MessageItem,
    raw: &mut wa::Message,
    path: &Path,
    media: &MediaMeta,
    cap: u64,
    timeout: Duration,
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
    let target = match Target::of(core, message) {
        Ok(target) => target,
        Err(error) => {
            tracing::warn!(error = %error, "could not build media reupload target");
            return Err(classify_download_error(&error));
        }
    };
    let reference = match target.as_ref() {
        Ok(reference) => reference,
        Err(error) => {
            tracing::warn!(error = %error, "could not build media reupload reference");
            return Err(classify_download_error(&error));
        }
    };
    let request = MediaReuploadRequest {
        target: reference,
        media_key: &media_key,
    };
    let mut attempt = 0usize;
    let result = loop {
        attempt += 1;
        let outcome = client.media_reupload().request(&request).await;
        let retry = attempt < 2
            && matches!(
                &outcome,
                Err(MediaReuploadError::Timeout { .. }) | Ok(MediaRetryResult::GeneralError)
            );
        if retry {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        break outcome;
    };
    let (direct_path, message_secret) = match result {
        Ok(MediaRetryResult::Success {
            direct_path,
            message_secret,
        }) => (direct_path, message_secret),
        Ok(MediaRetryResult::NotFound) => {
            tracing::warn!(
                message_id = %message.id,
                "media reupload reported not found"
            );
            return Err(DownloadFailure::Unavailable);
        }
        Ok(MediaRetryResult::DecryptionError) => {
            tracing::warn!(
                message_id = %message.id,
                "media reupload reported a decryption failure"
            );
            return Err(DownloadFailure::Unavailable);
        }
        Ok(MediaRetryResult::GeneralError) => {
            tracing::warn!(
                message_id = %message.id,
                "media reupload returned a general error"
            );
            return Err(DownloadFailure::Transient("Couldn't download".to_owned()));
        }
        Err(error) => {
            let detail = error.to_string();
            tracing::warn!(
                error = %detail,
                message_id = %message.id,
                "media reupload request failed"
            );
            return Err(classify_download_error(&detail));
        }
    };
    tracing::info!(
        message_id = %message.id,
        has_message_secret = message_secret.is_some(),
        message_secret_len = message_secret.as_ref().map(Vec::len),
        "media reupload succeeded"
    );
    if direct_path.is_empty() {
        tracing::warn!(
            message_id = %message.id,
            "media reupload returned no direct path"
        );
        return Err(DownloadFailure::Transient("Couldn't download".to_owned()));
    }
    let params = match DownloadParams::reupload(
        direct_path.clone(),
        &media_key,
        &file_sha256,
        file_length,
        app_info,
    ) {
        Ok(params) => params,
        Err(error) => {
            let detail = error.to_string();
            tracing::warn!(
                error = %detail,
                message_id = %message.id,
                "could not prepare media reupload download"
            );
            return Err(classify_download_error(&detail));
        }
    };
    if !patch_media_direct_path(raw, &direct_path) {
        tracing::warn!(
            message_id = %message.id,
            "message has no downloadable media after reupload"
        );
        return Err(DownloadFailure::Unavailable);
    }
    persist_raw(core, chat, &message.id, raw);
    let mut last_error = match download_params(
        core,
        client,
        chat,
        &message.id,
        media,
        path,
        &params,
        cap,
        timeout,
    )
    .await
    {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    tracing::warn!(
        error = %last_error,
        message_id = %message.id,
        "media reupload download failed"
    );
    if let Some(secret) = message_secret.filter(|secret| secret.len() == 32)
        && let Ok(secret_key) = <[u8; 32]>::try_from(secret.as_slice())
    {
        match DownloadParams::reupload(
            direct_path.clone(),
            &secret_key,
            &file_sha256,
            file_length,
            app_info,
        ) {
            Ok(fallback) => {
                match download_params(
                    core,
                    client,
                    chat,
                    &message.id,
                    media,
                    path,
                    &fallback,
                    cap,
                    timeout,
                )
                .await
                {
                    Ok(()) => {
                        if patch_media_key(raw, &secret_key) {
                            persist_raw(core, chat, &message.id, raw);
                        }
                        return Ok(());
                    }
                    Err(error) => {
                        last_error = error;
                        tracing::warn!(
                            error = %last_error,
                            message_id = %message.id,
                            "media secret fallback download failed"
                        );
                    }
                }
            }
            Err(error) => {
                let detail = error.to_string();
                tracing::warn!(
                    error = %detail,
                    message_id = %message.id,
                    "could not prepare media secret fallback download"
                );
            }
        }
    }
    Err(classify_download_error(&last_error))
}
