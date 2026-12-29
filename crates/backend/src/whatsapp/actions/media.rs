use super::*;

mod nested;
mod recovery;
mod state;
pub use self::recovery::{finish_media_ready, recover_media_once};
use self::recovery::*;
pub use self::state::*;
use nested::*;

pub fn media_file_sha256(raw: &wa::Message) -> Option<&[u8]> {
    downloadable(raw)
        .and_then(Downloadable::file_sha256)
        .filter(|hash| hash.len() == 32)
}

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
        nested_downloadable(base)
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

pub(crate) struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl ProgressWriter {
    fn new(
        core: &Arc<Core>,
        chat: &ChatId,
        id: &MessageId,
        media: &MediaMeta,
        path: &std::path::Path,
    ) -> Result<Self, String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let inner = options
            .open(path.with_extension("part"))
            .map_err(|e| e.to_string())?;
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
    if media.status == MediaStatus::DeletedPermanently {
        return;
    }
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
        image.file_enc_sha256 = None;
        return true;
    }
    if let Some(video) = message.video_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        video.file_enc_sha256 = None;
        return true;
    }
    if let Some(video) = message.ptv_message.as_option_mut() {
        video.direct_path = Some(direct_path.to_owned());
        video.url = None;
        video.static_url = None;
        video.file_enc_sha256 = None;
        return true;
    }
    if let Some(audio) = message.audio_message.as_option_mut() {
        audio.direct_path = Some(direct_path.to_owned());
        audio.url = None;
        audio.file_enc_sha256 = None;
        return true;
    }
    if let Some(document) = message.document_message.as_option_mut() {
        document.direct_path = Some(direct_path.to_owned());
        document.url = None;
        document.file_enc_sha256 = None;
        return true;
    }
    if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.direct_path = Some(direct_path.to_owned());
        sticker.url = None;
        sticker.file_enc_sha256 = None;
        return true;
    }
    if let Some(product) = message.product_message.as_option_mut()
        && let Some(image) = product
            .product
            .as_option_mut()
            .and_then(|snapshot| snapshot.product_image.as_option_mut())
    {
        image.direct_path = Some(direct_path.to_owned());
        image.url = None;
        image.static_url = None;
        image.file_enc_sha256 = None;
        return true;
    }
    if let Some(buttons) = message.buttons_message.as_option_mut()
        && let Some(header) = buttons.header.as_mut()
    {
        match header {
            wa::message::buttons_message::Header::ImageMessage(image) => {
                image.direct_path = Some(direct_path.to_owned());
                image.url = None;
                image.static_url = None;
                image.file_enc_sha256 = None;
                return true;
            }
            wa::message::buttons_message::Header::VideoMessage(video) => {
                video.direct_path = Some(direct_path.to_owned());
                video.url = None;
                video.static_url = None;
                video.file_enc_sha256 = None;
                return true;
            }
            wa::message::buttons_message::Header::DocumentMessage(document) => {
                document.direct_path = Some(direct_path.to_owned());
                document.url = None;
                document.file_enc_sha256 = None;
                return true;
            }
            _ => {}
        }
    }
    if let Some(interactive) = message.interactive_message.as_option_mut()
        && patch_interactive_direct_path(interactive, direct_path)
    {
        return true;
    }
    if let Some(template) = message.template_message.as_option_mut()
        && patch_template_direct_path(template, direct_path)
    {
        return true;
    }
    false
}

pub fn patch_media_key(message: &mut wa::Message, media_key: &[u8; 32]) -> bool {
    if let Some(image) = message.image_message.as_option_mut() {
        image.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(video) = message.video_message.as_option_mut() {
        video.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(video) = message.ptv_message.as_option_mut() {
        video.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(audio) = message.audio_message.as_option_mut() {
        audio.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(document) = message.document_message.as_option_mut() {
        document.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(product) = message.product_message.as_option_mut()
        && let Some(image) = product
            .product
            .as_option_mut()
            .and_then(|snapshot| snapshot.product_image.as_option_mut())
    {
        image.media_key = Some(media_key.to_vec());
        return true;
    }
    if let Some(buttons) = message.buttons_message.as_option_mut()
        && let Some(header) = buttons.header.as_mut()
    {
        match header {
            wa::message::buttons_message::Header::ImageMessage(image) => {
                image.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::buttons_message::Header::VideoMessage(video) => {
                video.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::buttons_message::Header::DocumentMessage(document) => {
                document.media_key = Some(media_key.to_vec());
                return true;
            }
            _ => {}
        }
    }
    if let Some(interactive) = message.interactive_message.as_option_mut()
        && patch_interactive_media_key(interactive, media_key)
    {
        return true;
    }
    if let Some(template) = message.template_message.as_option_mut()
        && patch_template_media_key(template, media_key)
    {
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

fn fail_early(
    phase: &mut DownloadPhase,
    effects: &mut Vec<DownloadEffect>,
    failure: DownloadFailure,
) {
    let (next, next_effects) = step_download(phase.clone(), DownloadEvent::Failed { failure });
    *phase = next;
    *effects = next_effects;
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
    if media.status == MediaStatus::DeletedPermanently {
        return;
    }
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
    let sticker = matches!(message.kind, MessageKind::Sticker { .. });
    let outcome = async {
        let mut raw = match raw_message(&core, &chat, &id) {
            Some(raw) => raw.into_base_message(),
            None => {
                fail_early(
                    &mut phase,
                    &mut failure_effects,
                    DownloadFailure::Unavailable,
                );
                return Err(());
            }
        };
        let expected_sha256 =
            media_file_sha256(&raw).and_then(|hash| <[u8; 32]>::try_from(hash).ok());
        let source_valid = downloadable(&raw).is_some_and(|source| {
            source.file_sha256().is_some_and(|hash| hash.len() == 32)
                && (!source.is_encrypted() || source.media_key().is_some_and(|key| key.len() == 32))
        });
        let Some(expected_sha256) = expected_sha256.filter(|_| source_valid) else {
            fail_early(
                &mut phase,
                &mut failure_effects,
                DownloadFailure::Unavailable,
            );
            return Err(());
        };
        let media_dir = core.media_dir.clone();
        let dir_result = tokio::task::spawn_blocking(move || {
            crate::domain::platform_fs::create_private_dir(&media_dir)
        })
        .await
        .map_err(|error| error.to_string())
        .and_then(|res| res.map_err(|error| error.to_string()));
        if let Err(error) = dir_result {
            tracing::warn!(error = %error, "could not create media directory");
            fail_early(
                &mut phase,
                &mut failure_effects,
                classify_primary_error(&error),
            );
            return Err(());
        }
        let siblings = if message.view_once {
            Vec::new()
        } else {
            core.checked(
                core.store
                    .find_media_by_sha256(&expected_sha256, &chat, &id, 8),
            )
            .unwrap_or_default()
        };
        if !path.is_file() {
            let reused = !message.view_once
                && reuse_local_media(&core, &message, &expected_sha256, &siblings, &path).await;
            if reused {
                let (next, _) = step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
                phase = next;
            } else {
                let primary = match client.as_ref() {
                    Some(client) => {
                        fetch_from_raw(&core, client, &chat, &id, &raw, media, &path, cap, timeout)
                            .await
                    }
                    None => Err(NOT_CONNECTED.to_owned()),
                };
                match primary {
                    Ok(()) => {
                        let (next, _) =
                            step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
                        phase = next;
                    }
                    Err(error) => {
                        let current_direct_path = downloadable(&raw)
                            .and_then(|source| source.direct_path())
                            .map(str::to_owned);
                        let sibling_ok = if message.view_once {
                            false
                        } else {
                            match client.as_ref() {
                                Some(client) => {
                                    try_sibling_downloads(
                                        &core,
                                        client,
                                        &chat,
                                        &id,
                                        &message,
                                        &expected_sha256,
                                        current_direct_path.as_deref(),
                                        &siblings,
                                        &path,
                                        media,
                                        cap,
                                        timeout,
                                    )
                                    .await
                                }
                                None => false,
                            }
                        };
                        if sibling_ok {
                            let (next, _) =
                                step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
                            phase = next;
                        } else {
                            let failure = classify_primary_error(&error);
                            let (next, effects) = step_download(
                                phase.clone(),
                                DownloadEvent::PrimaryFailed {
                                    failure: failure.clone(),
                                },
                            );
                            phase = next;
                            failure_effects = effects;
                            let recoverable =
                                failure_effects.is_empty() && is_recoverable_error(&error);
                            if recoverable && let Some(client) = client.as_ref() {
                                match recover_media_once(
                                    &core, client, &chat, &message, &mut raw, &path, media, cap,
                                    timeout,
                                )
                                .await
                                {
                                    Ok(()) => {
                                        let (next, _) = step_download(
                                            phase.clone(),
                                            DownloadEvent::RecoverySucceeded,
                                        );
                                        phase = next;
                                    }
                                    Err(failure) => {
                                        let (next, effects) = step_download(
                                            phase.clone(),
                                            DownloadEvent::RecoveryFailed { failure },
                                        );
                                        phase = next;
                                        failure_effects = effects;
                                        return Err(());
                                    }
                                }
                            } else {
                                if matches!(phase, DownloadPhase::Recovering { .. }) {
                                    let (next, effects) = step_download(
                                        phase.clone(),
                                        DownloadEvent::RecoveryFailed { failure },
                                    );
                                    phase = next;
                                    failure_effects = effects;
                                }
                                return Err(());
                            }
                        }
                    }
                }
            }
        } else {
            let (next, _) = step_download(phase.clone(), DownloadEvent::PrimarySucceeded);
            phase = next;
        }
        if let Some(sound_path) = sound_path.as_ref().filter(|p| !p.is_file()) {
            let sound_result = match (sticker_sound(&raw), client.as_ref()) {
                (Some(source), Some(client)) => {
                    let mut silent = media.clone();
                    silent.size_bytes = None;
                    match ProgressWriter::new(&core, &chat, &id, &silent, sound_path) {
                        Ok(writer) => {
                            fetch_to(client, source, writer, sound_path, cap, timeout).await
                        }
                        Err(error) => Err(error),
                    }
                }
                (Some(_), None) => Err(NOT_CONNECTED.to_owned()),
                (None, _) => Err("The sound is no longer available".to_owned()),
            };
            match sound_result {
                Ok(()) => {
                    let (next, _) = step_download(phase.clone(), DownloadEvent::SoundSucceeded);
                    phase = next;
                }
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        message_id = %message.id,
                        "sticker sound download failed"
                    );
                }
            }
        }
        Ok::<(), ()>(())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    match outcome {
        Ok(()) => {
            let (next, effects) = step_download(phase.clone(), DownloadEvent::Finished { sticker });
            phase = next;
            let _ = phase;
            let width = media.width;
            let height = media.height;
            let mut ready = false;
            for effect in effects {
                match effect {
                    DownloadEffect::MarkReady => {
                        ready =
                            finish_media_ready(&core, &chat, &id, &path, sound_path.as_deref());
                    }
                    DownloadEffect::UpdateStickerCatalog if ready => {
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
        Err(()) => {
            if failure_effects.is_empty() {
                let (next, effects) = step_download(
                    phase.clone(),
                    DownloadEvent::Failed {
                        failure: DownloadFailure::Transient("Couldn't download".to_owned()),
                    },
                );
                phase = next;
                let _ = phase;
                failure_effects = effects;
            }
            for effect in failure_effects {
                match effect {
                    DownloadEffect::MarkFailed { error } => {
                        media_status(&core, &chat, &id, MediaStatus::Failed(error), None);
                    }
                    DownloadEffect::MarkUnavailable => {
                        media_status(&core, &chat, &id, MediaStatus::Unavailable, None);
                    }
                    _ => {}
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
    let mut part_guard = PartFileGuard::new(partial.clone());
    let download = tokio::time::timeout(
        timeout,
        client.download_to_writer(source, writer, DownloadLimits::new(cap + 64 * 1024, cap)),
    )
    .await;
    let file = match download {
        Ok(Ok(writer)) => writer.into_inner(),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "media download failed");
            return Err(error.to_string());
        }
        Err(_) => {
            tracing::warn!("media download timed out");
            return Err("Download timed out".to_owned());
        }
    };
    if let Err(error) = file.sync_all() {
        tracing::warn!(error = %error, "could not sync downloaded media");
        return Err(error.to_string());
    }
    drop(file);
    if let Err(error) = tokio::fs::rename(&partial, path).await {
        tracing::warn!(error = %error, "could not finalize downloaded media");
        return Err(error.to_string());
    }
    part_guard.disarm();
    Ok(())
}

#[cfg(test)]
mod tests;
