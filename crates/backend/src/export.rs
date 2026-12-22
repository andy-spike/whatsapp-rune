use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct PlannedAttachment {
    zip_name: String,
    source: PathBuf,
    omitted_line: String,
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

fn create_error(error: io::Error) -> ExportError {
    ExportError::Failed(match error.kind() {
        io::ErrorKind::PermissionDenied => {
            "Couldn't create the export file. Choose another folder.".to_owned()
        }
        io::ErrorKind::NotFound => {
            "The folder for the export doesn't exist. Choose another folder.".to_owned()
        }
        _ => "Couldn't create the export file.".to_owned(),
    })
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

fn is_media_message(message: &MessageItem) -> bool {
    if message.deleted {
        return false;
    }
    matches!(
        message.kind,
        MessageKind::Image { .. }
            | MessageKind::Video { .. }
            | MessageKind::Audio { .. }
            | MessageKind::Document { .. }
            | MessageKind::Sticker { .. }
    ) || (matches!(
        message.kind,
        MessageKind::Interactive { .. } | MessageKind::Product(_)
    ) && message.kind.media().is_some())
}

fn caption_text(caption: &Option<String>) -> Option<&str> {
    caption
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn omitted_body(message: &MessageItem) -> String {
    match &message.kind {
        MessageKind::Document {
            file_name, caption, ..
        } => match caption_text(caption) {
            Some(caption) => format!("<media omitted>: {file_name} — {caption}"),
            None => format!("<media omitted>: {file_name}"),
        },
        MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
            match caption_text(caption) {
                Some(caption) => format!("<media omitted>: {caption}"),
                None => "<media omitted>".to_owned(),
            }
        }
        MessageKind::Audio { .. } | MessageKind::Sticker { .. } => "<media omitted>".to_owned(),
        _ => {
            let preview = message.kind.preview();
            let preview = preview.trim();
            if preview.is_empty() {
                "<media omitted>".to_owned()
            } else {
                format!("<media omitted>: {preview}")
            }
        }
    }
}

fn included_body(message: &MessageItem, name: &str) -> String {
    match &message.kind {
        MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
            match caption_text(caption) {
                Some(caption) => format!("{name}: {caption}"),
                None => name.to_owned(),
            }
        }
        MessageKind::Document { caption, .. } => match caption_text(caption) {
            Some(caption) => format!("{name}: {caption}"),
            None => name.to_owned(),
        },
        _ => name.to_owned(),
    }
}

fn message_body(message: &MessageItem, included_attachment: Option<&str>) -> String {
    if message.deleted {
        return "This message was deleted".to_owned();
    }
    let mut body = if is_media_message(message) {
        match included_attachment {
            Some(name) => included_body(message, name),
            None => omitted_body(message),
        }
    } else {
        match &message.kind {
            MessageKind::Text(body) | MessageKind::System(body) => body.clone(),
            other => other.preview(),
        }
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

fn write_failed() -> ExportError {
    ExportError::Failed("Couldn't write the export file.".to_owned())
}

fn rewrite_missing_lines(
    chat_temp: &Path,
    target: &Path,
    missing_lines: &[(String, String)],
) -> Result<(), ExportError> {
    let rewrite_temp = temp_path_beside(target);
    let mut guard = TempGuard {
        path: rewrite_temp.clone(),
        armed: true,
    };
    let mut output = create_private_file(&rewrite_temp).map_err(create_error)?;
    let input = File::open(chat_temp).map_err(|_| write_failed())?;
    let mut reader = BufReader::new(input);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).map_err(|_| write_failed())?;
        if read == 0 {
            break;
        }
        let replacement = missing_lines
            .iter()
            .find(|(name, _)| line.contains(&format!(": {name}")))
            .map(|(_, omitted)| omitted.as_str());
        match replacement {
            Some(omitted) => {
                output
                    .write_all(omitted.as_bytes())
                    .and_then(|()| output.write_all(b"\n"))
                    .map_err(|_| write_failed())?;
            }
            None => output
                .write_all(line.as_bytes())
                .map_err(|_| write_failed())?,
        }
    }
    output.flush().map_err(|_| write_failed())?;
    drop(output);
    drop(reader);
    fs::rename(&rewrite_temp, chat_temp).map_err(|_| write_failed())?;
    guard.armed = false;
    Ok(())
}

fn missing_media_line(missing: u64) -> String {
    if missing == 1 {
        "1 media file was missing and not included.".to_owned()
    } else {
        format!("{missing} media files were missing and not included.")
    }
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
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    let total_messages = store
        .count_export_messages(chat, now)
        .map_err(|_| ExportError::Failed("Couldn't read this chat.".to_owned()))?;
    let excluded = store
        .count_export_excluded(chat)
        .map_err(|_| ExportError::Failed("Couldn't read this chat.".to_owned()))?;
    let temp = temp_path_beside(target);
    let mut zip_guard = TempGuard {
        path: temp.clone(),
        armed: true,
    };
    let chat_temp = temp_path_beside(target);
    let _chat_guard = TempGuard {
        path: chat_temp.clone(),
        armed: true,
    };
    let mut chat_file = create_private_file(&chat_temp).map_err(create_error)?;
    let tz = TimeZone::system();
    let mut messages_written = 0u64;
    let mut planned: Vec<PlannedAttachment> = Vec::new();
    let mut progress_done = 0u64;
    {
        let mut stream_error: Option<ExportError> = None;
        let result = store.stream_export_messages(chat, now, &mut |message| {
            if cancel() {
                stream_error = Some(ExportError::Cancelled);
                return Ok(false);
            }
            let sequence = messages_written + 1;
            let included = if include_media && !message.deleted {
                attachment_name(&message, sequence).and_then(|zip_name| {
                    let media = message.kind.media()?;
                    let source = media.local_path.as_ref()?;
                    source.is_file().then(|| PlannedAttachment {
                        zip_name,
                        source: source.clone(),
                        omitted_line: message_line(&message, None, &tz),
                    })
                })
            } else {
                None
            };
            let included_name = included.as_ref().map(|item| item.zip_name.clone());
            if let Some(item) = included {
                planned.push(item);
            }
            let line = message_line(&message, included_name.as_deref(), &tz);
            if writeln!(chat_file, "{line}").is_err() {
                stream_error = Some(write_failed());
                return Ok(false);
            }
            messages_written += 1;
            progress_done += 1;
            on_progress(progress_done, total_messages);
            Ok(true)
        });
        if let Some(error) = stream_error {
            return Err(error);
        }
        if result.is_err() {
            return Err(ExportError::Failed("Couldn't read this chat.".to_owned()));
        }
    }
    if chat_file.flush().is_err() {
        return Err(write_failed());
    }
    drop(chat_file);
    let total_work = total_messages + planned.len() as u64;
    if !planned.is_empty() {
        on_progress(progress_done, total_work);
    }
    let zip_file = create_private_file(&temp).map_err(create_error)?;
    let mut zip = ZipWriter::new(zip_file);
    let mut media_files = 0u64;
    let mut missing_media = 0u64;
    let mut missing_lines: Vec<(String, String)> = Vec::new();
    for attachment in &planned {
        if cancel() {
            return Err(ExportError::Cancelled);
        }
        let mut source = match File::open(&attachment.source) {
            Ok(file) if file.metadata().is_ok_and(|meta| meta.is_file()) => file,
            _ => {
                missing_media += 1;
                missing_lines.push((attachment.zip_name.clone(), attachment.omitted_line.clone()));
                progress_done += 1;
                on_progress(progress_done, total_work);
                continue;
            }
        };
        if zip
            .start_file(&attachment.zip_name, media_options())
            .is_err()
        {
            return Err(write_failed());
        }
        match copy_with_cancel(&mut source, &mut zip, cancel) {
            Ok(true) => {
                media_files += 1;
            }
            Ok(false) => return Err(ExportError::Cancelled),
            Err(error) => return Err(error),
        }
        progress_done += 1;
        on_progress(progress_done, total_work);
    }
    if !missing_lines.is_empty() {
        rewrite_missing_lines(&chat_temp, target, &missing_lines)?;
    }
    {
        let mut footer = OpenOptions::new()
            .append(true)
            .open(&chat_temp)
            .map_err(|_| write_failed())?;
        writeln!(footer).map_err(|_| write_failed())?;
        writeln!(
            footer,
            "{excluded} view-once or disappearing messages were left out."
        )
        .map_err(|_| write_failed())?;
        if missing_media > 0 {
            writeln!(footer, "{}", missing_media_line(missing_media)).map_err(|_| write_failed())?;
        }
        footer.flush().map_err(|_| write_failed())?;
    }
    if zip.start_file("chat.txt", chat_options()).is_err() {
        return Err(write_failed());
    }
    let mut chat_reader = File::open(&chat_temp).map_err(|_| write_failed())?;
    match copy_with_cancel(&mut chat_reader, &mut zip, cancel) {
        Ok(true) => {}
        Ok(false) => return Err(ExportError::Cancelled),
        Err(error) => return Err(error),
    }
    if cancel() {
        return Err(ExportError::Cancelled);
    }
    let mut file = zip.finish().map_err(|_| write_failed())?;
    if file.flush().is_err() || file.sync_all().is_err() {
        return Err(write_failed());
    }
    drop(file);
    fs::rename(&temp, target)
        .map_err(|_| ExportError::Failed("Couldn't save the export file.".to_owned()))?;
    zip_guard.armed = false;
    on_progress(total_work, total_work);
    Ok(ExportSummary {
        messages: messages_written,
        excluded,
        media_files,
    })
}


#[cfg(test)]
mod tests;
