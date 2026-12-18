use super::*;

mod state;
use self::state::*;

pub fn downloadable(message: &wa::Message) -> Option<&dyn Downloadable> {
    let base = message.get_base_message();
    if let Some(m) = base.image_message.as_option() {
        Some(m)
    } else if let Some(m) = base
        .video_message
        .as_option()
        .or_else(|| base.ptv_message.as_option())
    {
        Some(m)
    } else if let Some(m) = base.audio_message.as_option() {
        Some(m)
    } else if let Some(m) = base.document_message.as_option() {
        Some(m)
    } else if let Some(m) = base.sticker_message.as_option() {
        Some(m)
    } else {
        None
    }
}

pub fn sticker_sound(message: &wa::Message) -> Option<&dyn Downloadable> {
    let sticker = message.get_base_message().sticker_message.as_option()?;
    match sticker.audio.as_ref()? {
        wa::message::sticker_message::Audio::AudioMessage(audio) => Some(audio.as_ref()),
        _ => None,
    }
}

pub fn extension_for(kind: &MessageKind) -> String {
    if let MessageKind::Document { file_name, .. } = kind
        && let Some((_, extension)) = file_name.rsplit_once('.')
    {
        return extension.to_owned();
    }
    let mime = kind.media().map_or("", |m| m.mime_type.as_str());
    let subtype = mime
        .split(';')
        .next()
        .and_then(|m| m.split('/').nth(1))
        .unwrap_or("");
    match subtype {
        "jpeg" => "jpg",
        "mpeg" => "mp3",
        "quicktime" => "mov",
        "plain" => "txt",
        "octet-stream" => "bin",
        other => other,
    }
    .to_owned()
}

pub fn media_status(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    status: MediaStatus,
    path: Option<&std::path::Path>,
) {
    if core.checked(core.store.update_media(chat, id, &status, path, None)) != Some(true) {
        return;
    }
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
}

pub const AUTO_DOWNLOAD_MAX_BYTES: u64 = 32 * 1024 * 1024;

pub const DOWNLOAD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub struct ProgressWriter {
    inner: std::fs::File,
    core: Arc<Core>,
    chat: ChatId,
    id: MessageId,
    media: MediaMeta,
    total: u64,
    written: u64,
    last_emitted_at: Instant,
    last_emitted_pct: f32,
}

impl ProgressWriter {
    fn new(
        core: &Arc<Core>,
        chat: &ChatId,
        id: &MessageId,
        media: &MediaMeta,
        path: &std::path::Path,
    ) -> Result<Self, String> {
        let inner =
            std::fs::File::create(path.with_extension("part")).map_err(|e| e.to_string())?;
        let mut downloading = media.clone();
        downloading.status = MediaStatus::Downloading(0.0);
        Ok(Self {
            inner,
            core: core.clone(),
            chat: chat.clone(),
            id: id.clone(),
            total: media.size_bytes.unwrap_or(0),
            media: downloading,
            written: 0,
            last_emitted_at: Instant::now(),
            last_emitted_pct: 0.0,
        })
    }

    fn into_inner(self) -> std::fs::File {
        self.inner
    }
}

impl Write for ProgressWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        if self.total > 0 {
            let pct = (self.written as f32 / self.total as f32).clamp(0.0, 0.99);
            if pct - self.last_emitted_pct >= 0.02
                && self.last_emitted_at.elapsed() >= Duration::from_millis(60)
            {
                self.last_emitted_pct = pct;
                self.last_emitted_at = Instant::now();
                self.media.status = MediaStatus::Downloading(pct);
                self.core.emit(BackendEvent::MediaUpdated {
                    chat: self.chat.clone(),
                    message_id: self.id.clone(),
                    media: self.media.clone(),
                });
            }
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for ProgressWriter {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let position = self.inner.seek(pos)?;
        self.written = position;
        Ok(position)
    }
}

impl DownloadWriter for ProgressWriter {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.inner.set_len(len)?;
        self.written = self.written.min(len);
        Ok(())
    }
}

pub fn mark_downloading(core: &Core, chat: &ChatId, id: &MessageId, auto: bool) {
    let chat = core.resolve_merged(chat);
    let Some(message) = core.get_message(&chat, id) else {
        return;
    };
    let Some(media) = message.kind.media() else {
        return;
    };
    let (_, effects) = step_download(
        DownloadPhase::Idle,
        DownloadEvent::Announce {
            files_present: message.kind.files_present(),
            already_downloading: media.status == MediaStatus::Downloading(0.0),
            oversize: auto
                && media
                    .size_bytes
                    .is_some_and(|size| size > AUTO_DOWNLOAD_MAX_BYTES),
        },
    );
    for effect in effects {
        if let DownloadEffect::MarkDownloading = effect {
            media_status(core, &chat, id, MediaStatus::Downloading(0.0), None);
        }
    }
}

pub fn patch_media_direct_path(message: &mut wa::Message, direct_path: &str) -> bool {
    if let Some(image) = message.image_message.as_option_mut() {
        image.direct_path = Some(direct_path.to_owned());
        image.url = None;
        image.static_url = None;
        return true;
    }
    if let Some(video) = message.video_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        return true;
    }
    if let Some(video) = message.ptv_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        return true;
    }
    if let Some(audio) = message.audio_message.as_option_mut() {
        audio.direct_path = Some(direct_path.to_owned());
        audio.url = None;
        return true;
    }
    if let Some(document) = message.document_message.as_option_mut() {
        document.direct_path = Some(direct_path.to_owned());
        document.url = None;
        return true;
    }
    if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.direct_path = Some(direct_path.to_owned());
        sticker.url = None;
        return true;
    }
    false
}

pub fn reupload_download_params(
    source: &dyn Downloadable,
    direct_path: String,
    media_key: &[u8; 32],
) -> Result<DownloadParams, String> {
    let file_sha256 = source.file_sha256().ok_or("The file hash is missing")?;
    let file_length = source.file_length().unwrap_or(0);
    DownloadParams::reupload(
        direct_path,
        media_key,
        file_sha256,
        file_length,
        source.app_info(),
    )
    .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
pub async fn recover_media_once(
    core: &Arc<Core>,
    client: &Client,
    chat: &ChatId,
    message: &MessageItem,
    raw: &mut wa::Message,
    path: &std::path::Path,
    media: &MediaMeta,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let media_key = {
        let source = downloadable(raw).ok_or("The file is no longer available")?;
        let key = source.media_key().ok_or("The media key is missing")?;
        let key: [u8; 32] = key.try_into().map_err(|_| "The media key is invalid")?;
        key
    };
    let target = Target::of(core, message)?;
    let target = target.as_ref()?;
    let request = MediaReuploadRequest {
        target,
        media_key: &media_key,
    };
    let result = client
        .media_reupload()
        .request(&request)
        .await
        .map_err(|error| format!("Media reupload failed: {error}"))?;
    let direct_path = match result {
        MediaRetryResult::Success { direct_path, .. } => direct_path,
        MediaRetryResult::NotFound => return Err("Media is no longer available".to_owned()),
        MediaRetryResult::DecryptionError => {
            return Err("The re-uploaded media could not be decrypted".to_owned());
        }
        MediaRetryResult::GeneralError => {
            return Err("The phone could not re-upload the media".to_owned());
        }
    };
    if direct_path.is_empty() {
        return Err("The phone returned no media path".to_owned());
    }
    let params = {
        let source = downloadable(raw).ok_or("The file is no longer available")?;
        reupload_download_params(source, direct_path.clone(), &media_key)?
    };
    if !patch_media_direct_path(raw, &direct_path) {
        return Err("The message has no downloadable media".to_owned());
    }
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&*raw);
    let _ = core.checked(core.store.set_raw_message(chat, &message.id, &encoded));
    let writer = ProgressWriter::new(core, chat, &message.id, media, path)?;
    fetch_to(client, &params, writer, path, cap, timeout).await
}

pub async fn download(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    auto: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let Some(media) = message.kind.media() else {
        return;
    };
    let cap = if auto {
        AUTO_DOWNLOAD_MAX_BYTES
    } else {
        DOWNLOAD_MAX_BYTES
    };
    let files_present = message.kind.files_present();
    let oversize = auto && media.size_bytes.is_some_and(|size| size > cap);
    let (mut phase, start_effects) = step_download(
        DownloadPhase::Idle,
        DownloadEvent::Start {
            files_present,
            oversize,
        },
    );
    for effect in start_effects {
        match effect {
            DownloadEffect::MarkDownloading => {
                media_status(&core, &chat, &id, MediaStatus::Downloading(0.0), None);
            }
            DownloadEffect::MarkReady => {
                media_status(&core, &chat, &id, MediaStatus::Ready, None);
            }
            _ => {}
        }
    }
    if phase != DownloadPhase::Downloading {
        return;
    }
    let path = media
        .local_path
        .clone()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| core.media_path(&chat, &id, &extension_for(&message.kind)));
    let sound_path = match &message.kind {
        MessageKind::Sticker {
            sound: Some(sound), ..
        } => Some(sound.path_beside(&path)),
        _ => None,
    };
    let timeout = if auto {
        Duration::from_secs(90)
    } else {
        Duration::from_secs(600)
    };
    let mut failure_effects = Vec::new();
    let result = async {
        let client = client.ok_or(NOT_CONNECTED)?;
        let mut raw = raw_message(&core, &chat, &id)
            .ok_or("The file is no longer available")?
            .into_base_message();
        tokio::fs::create_dir_all(&core.media_dir)
            .await
            .map_err(|e| e.to_string())?;
        if !path.is_file() {
            let source = downloadable(&raw).ok_or("The file is no longer available")?;
            let writer = ProgressWriter::new(&core, &chat, &id, media, &path)?;
            match fetch_to(&client, source, writer, &path, cap, timeout).await {
                Ok(()) => {
                    let (next, _) =
                        step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
                    phase = next;
                }
                Err(error) => {
                    let (next, _) = step_download(
                        phase.clone(),
                        DownloadEvent::PrimaryFailed {
                            error: error.clone(),
                        },
                    );
                    phase = next;
                    match recover_media_once(
                        &core, &client, &chat, &message, &mut raw, &path, media, cap, timeout,
                    )
                    .await
                    {
                        Ok(()) => {
                            let (next, _) =
                                step_download(phase.clone(), DownloadEvent::RecoverySucceeded);
                            phase = next;
                        }
                        Err(recovery) => {
                            tracing::debug!(%recovery, "media reupload recovery failed");
                            let (next, effects) =
                                step_download(phase.clone(), DownloadEvent::RecoveryFailed);
                            phase = next;
                            failure_effects = effects;
                            return Err(error);
                        }
                    }
                }
            }
        } else {
            let (next, _) = step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
            phase = next;
        }
        if let Some(sound_path) = sound_path.as_ref().filter(|p| !p.is_file()) {
            let source = sticker_sound(&raw).ok_or("The sound is no longer available")?;
            let mut silent = media.clone();
            silent.size_bytes = None;
            let writer = ProgressWriter::new(&core, &chat, &id, &silent, sound_path)?;
            fetch_to(&client, source, writer, sound_path, cap, timeout).await?;
            let (next, _) = step_download(phase.clone(), DownloadEvent::SoundSucceeded);
            phase = next;
        }
        Ok::<(), String>(())
    };
    let outcome = result.await;
    let chat = core.resolve_merged(&chat);
    match outcome {
        Ok(()) => {
            let (next, effects) = step_download(
                phase.clone(),
                DownloadEvent::Finished {
                    sticker: matches!(message.kind, MessageKind::Sticker { .. }),
                },
            );
            phase = next;
            let _ = phase;
            let width = media.width;
            let height = media.height;
            for effect in effects {
                match effect {
                    DownloadEffect::MarkReady => {
                        media_status(&core, &chat, &id, MediaStatus::Ready, Some(&path));
                    }
                    DownloadEffect::UpdateStickerCatalog => {
                        if let Ok(bytes) = tokio::fs::read(&path).await {
                            let hash = crate::media::sticker_filehash(&bytes);
                            core.update_sticker_catalog(|catalog| {
                                catalog.attach_path(&hash, &path, width, height)
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        Err(error) => {
            let (next, effects) = if matches!(phase, DownloadPhase::Failed { .. }) {
                (phase.clone(), failure_effects)
            } else {
                step_download(phase.clone(), DownloadEvent::Failed { error })
            };
            phase = next;
            let _ = phase;
            for effect in effects {
                if let DownloadEffect::MarkFailed { error } = effect {
                    media_status(&core, &chat, &id, MediaStatus::Failed(error), None);
                }
            }
        }
    }
}

pub async fn fetch_to(
    client: &Client,
    source: &dyn Downloadable,
    writer: ProgressWriter,
    path: &std::path::Path,
    cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    let partial = path.with_extension("part");
    let download = tokio::time::timeout(
        timeout,
        client.download_to_writer(source, writer, DownloadLimits::new(cap + 64 * 1024, cap)),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.into_inner(),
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
    if let Err(error) = tokio::fs::rename(&partial, path).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
