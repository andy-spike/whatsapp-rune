use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::domain::{ChatId, MessageItem, MessageKind};
use crate::storage::ChatStore;

const EXPORT_COPY_BUFFER: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSummary {
    pub messages: u64,
    pub excluded: u64,
    pub media_files: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    Failed(String),
}

impl ExportError {
    pub fn message(&self) -> &str {
        match self {
            Self::Cancelled => "Export cancelled",
            Self::Failed(message) => message,
        }
    }
}

struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn temp_path_beside(target: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("export.zip");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    parent.join(format!(
        ".{name}.part-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn timestamp_label(ts: i64, tz: &TimeZone) -> String {
    Timestamp::from_second(ts)
        .map(|timestamp| tz.to_datetime(timestamp).strftime("%Y-%m-%d, %H:%M:%S").to_string())
        .unwrap_or_else(|_| "1970-01-01, 00:00:00".to_owned())
}

fn sender_name(message: &MessageItem) -> String {
    if message.outgoing {
        return "You".to_owned();
    }
    let name = message.sender_name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    message
        .sender_id
        .as_str()
        .split('@')
        .next()
        .unwrap_or("Unknown")
        .to_owned()
}

fn mime_extension(media: &crate::domain::MediaMeta) -> String {
    let subtype = media
        .mime_type
        .split(';')
        .next()
        .and_then(|mime| mime.split('/').nth(1))
        .unwrap_or("");
    let extension = match subtype {
        "jpeg" => "jpg",
        "mpeg" => "mp3",
        "quicktime" => "mov",
        "plain" => "txt",
        "octet-stream" => "bin",
        other => other,
    };
    let cleaned: String = extension
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if cleaned.is_empty() {
        "bin".to_owned()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

fn sanitize_component(input: &str) -> String {
    let base = input
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    let trimmed = base.trim().trim_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sanitized_with_sequence(name: &str, sequence: u64) -> String {
    let clean = sanitize_component(name);
    let (stem, extension) = match clean.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => (stem, Some(extension)),
        _ => (clean.as_str(), None),
    };
    let stem: String = stem.chars().take(70).collect();
    let stem = if stem.is_empty() { "file".to_owned() } else { stem };
    let extension: String = extension
        .unwrap_or("")
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(10)
        .collect();
    match extension.is_empty() {
        true => format!("{stem}-{sequence}"),
        false => format!("{stem}-{sequence}.{extension}"),
    }
}

fn attachment_name(message: &MessageItem, sequence: u64) -> Option<String> {
    if message.deleted {
        return None;
    }
    match &message.kind {
        MessageKind::Image { media, .. } => Some(format!(
            "photo-{}-{sequence}.{}",
            message.timestamp,
            mime_extension(media)
        )),
        MessageKind::Video { media, .. } => Some(format!(
            "video-{}-{sequence}.{}",
            message.timestamp,
            mime_extension(media)
        )),
        MessageKind::Audio { media, ptt, .. } => Some(format!(
            "{}-{}-{sequence}.{}",
            if *ptt { "voice" } else { "audio" },
            message.timestamp,
            mime_extension(media)
        )),
        MessageKind::Document { file_name, .. } => {
            Some(sanitized_with_sequence(file_name, sequence))
        }
        MessageKind::Sticker { media, .. } => Some(format!(
            "sticker-{}-{sequence}.{}",
            message.timestamp,
            mime_extension(media)
        )),
        MessageKind::Interactive { .. } | MessageKind::Product(_) => message
            .kind
            .media()
            .map(|media| format!("file-{sequence}.{}", mime_extension(media))),
        _ => None,
    }
}

fn message_body(message: &MessageItem, attachment: Option<&str>) -> String {
    if message.deleted {
        return "This message was deleted (deleted)".to_owned();
    }
    let mut body = match &message.kind {
        MessageKind::Text(body) => body.clone(),
        MessageKind::System(body) => body.clone(),
        MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
            let name = attachment.unwrap_or("media");
            match caption.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
                Some(caption) => format!("{name}: {caption}"),
                None => name.to_owned(),
            }
        }
        MessageKind::Document {
            caption, file_name, ..
        } => {
            let name = attachment.unwrap_or(file_name.as_str());
            match caption.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
                Some(caption) => format!("{name}: {caption}"),
                None => name.to_owned(),
            }
        }
        MessageKind::Audio { ptt, .. } => {
            let name = attachment.unwrap_or(if *ptt { "Voice message" } else { "Audio" });
            name.to_owned()
        }
        MessageKind::Sticker { .. } => {
            attachment.unwrap_or("Sticker").to_owned()
        }
        other => other.preview(),
    };
    if message.edited && !body.is_empty() {
        body.push_str(" (edited)");
    }
    body
}

fn message_line(message: &MessageItem, attachment: Option<&str>, tz: &TimeZone) -> String {
    let stamp = timestamp_label(message.timestamp, tz);
    let body = message_body(message, attachment);
    match message.kind {
        MessageKind::System(_) => format!("[{stamp}] {body}"),
        _ => format!("[{stamp}] {}: {body}", sender_name(message)),
    }
}

fn copy_with_cancel(
    source: &mut File,
    destination: &mut impl Write,
    cancel: &dyn Fn() -> bool,
) -> Result<bool, ExportError> {
    let mut buffer = vec![0u8; EXPORT_COPY_BUFFER];
    loop {
        if cancel() {
            return Ok(false);
        }
        let read = source.read(&mut buffer).map_err(|_| {
            ExportError::Failed("Couldn't read a media file for the export.".to_owned())
        })?;
        if read == 0 {
            return Ok(true);
        }
        destination.write_all(&buffer[..read]).map_err(|_| {
            ExportError::Failed("Couldn't write the export file.".to_owned())
        })?;
    }
}

fn chat_options() -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o600)
}

fn media_options() -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o600)
}

pub fn export_chat_to_zip(
    store: &dyn ChatStore,
    chat: &ChatId,
    include_media: bool,
    target: &Path,
    cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<ExportSummary, ExportError> {
    if cancel() {
        return Err(ExportError::Cancelled);
    }
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    let total_messages = store
        .count_export_messages(chat, now)
        .map_err(|_| ExportError::Failed("Couldn't read this chat.".to_owned()))?;
    let excluded = store
        .count_export_excluded(chat)
        .map_err(|_| ExportError::Failed("Couldn't read this chat.".to_owned()))?;
    let total_work = total_messages * if include_media { 2 } else { 1 };

    let temp = temp_path_beside(target);
    let mut guard = TempGuard {
        path: temp.clone(),
        armed: true,
    };
    let file = create_private_file(&temp).map_err(|error| {
        ExportError::Failed(match error.kind() {
            io::ErrorKind::PermissionDenied => {
                "Couldn't create the export file. Choose another folder.".to_owned()
            }
            io::ErrorKind::NotFound => {
                "The folder for the export doesn't exist. Choose another folder.".to_owned()
            }
            _ => "Couldn't create the export file.".to_owned(),
        })
    })?;
    let tz = TimeZone::system();
    let mut zip = ZipWriter::new(file);
    let mut messages_written = 0u64;
    let mut progress_done = 0u64;
    {
        zip.start_file("chat.txt", chat_options())
            .map_err(|_| ExportError::Failed("Couldn't write the export file.".to_owned()))?;
        let mut stream_error: Option<ExportError> = None;
        let mut sequence = 0u64;
        let result = store.stream_export_messages(chat, now, &mut |message| {
            if cancel() {
                stream_error = Some(ExportError::Cancelled);
                return Ok(false);
            }
            sequence += 1;
            let attachment = attachment_name(&message, sequence);
            let line = message_line(&message, attachment.as_deref(), &tz);
            if writeln!(zip, "{line}").is_err() {
                stream_error = Some(ExportError::Failed(
                    "Couldn't write the export file.".to_owned(),
                ));
                return Ok(false);
            }
            messages_written += 1;
            progress_done += 1;
            on_progress(progress_done, total_work);
            Ok(true)
        });
        if let Some(error) = stream_error {
            return Err(error);
        }
        if result.is_err() {
            return Err(ExportError::Failed("Couldn't read this chat.".to_owned()));
        }
        writeln!(zip)
            .and_then(|()| {
                writeln!(
                    zip,
                    "{excluded} view-once or disappearing messages were left out."
                )
            })
            .map_err(|_| ExportError::Failed("Couldn't write the export file.".to_owned()))?;
    }

    let mut media_files = 0u64;
    if include_media {
        let mut sequence = 0u64;
        let mut stream_error: Option<ExportError> = None;
        let result = store.stream_export_messages(chat, now, &mut |message| {
            if cancel() {
                stream_error = Some(ExportError::Cancelled);
                return Ok(false);
            }
            sequence += 1;
            if message.deleted {
                progress_done += 1;
                on_progress(progress_done, total_work);
                return Ok(true);
            }
            let Some(name) = attachment_name(&message, sequence) else {
                progress_done += 1;
                on_progress(progress_done, total_work);
                return Ok(true);
            };
            let Some(source_path) = message
                .kind
                .media()
                .and_then(|media| media.local_path.as_ref())
            else {
                progress_done += 1;
                on_progress(progress_done, total_work);
                return Ok(true);
            };
            let Ok(mut source) = File::open(source_path) else {
                progress_done += 1;
                on_progress(progress_done, total_work);
                return Ok(true);
            };
            if zip.start_file(name, media_options()).is_err() {
                stream_error = Some(ExportError::Failed(
                    "Couldn't write the export file.".to_owned(),
                ));
                return Ok(false);
            }
            match copy_with_cancel(&mut source, &mut zip, cancel) {
                Ok(true) => {
                    media_files += 1;
                }
                Ok(false) => {
                    stream_error = Some(ExportError::Cancelled);
                    return Ok(false);
                }
                Err(error) => {
                    stream_error = Some(error);
                    return Ok(false);
                }
            }
            progress_done += 1;
            on_progress(progress_done, total_work);
            Ok(true)
        });
        if let Some(error) = stream_error {
            return Err(error);
        }
        if result.is_err() {
            return Err(ExportError::Failed("Couldn't read this chat.".to_owned()));
        }
    }
    if cancel() {
        return Err(ExportError::Cancelled);
    }
    let mut file = zip
        .finish()
        .map_err(|_| ExportError::Failed("Couldn't finish the export file.".to_owned()))?;
    file.flush()
        .map_err(|_| ExportError::Failed("Couldn't finish the export file.".to_owned()))?;
    drop(file);
    fs::rename(&temp, target)
        .map_err(|_| ExportError::Failed("Couldn't save the export file.".to_owned()))?;
    guard.armed = false;
    on_progress(total_work, total_work);
    Ok(ExportSummary {
        messages: messages_written,
        excluded,
        media_files,
    })
}

#[cfg(test)]
mod tests;
