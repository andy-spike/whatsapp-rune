use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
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
    start_offset: u64,
    end_offset: u64,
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
            let preview = message.preview();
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

fn copy_exact_bytes(
    input: &mut impl Read,
    output: &mut impl Write,
    mut remaining: u64,
    buffer: &mut [u8],
) -> Result<(), ExportError> {
    while remaining > 0 {
        let to_read = remaining.min(buffer.len() as u64) as usize;
        let read = input
            .read(&mut buffer[..to_read])
            .map_err(|_| write_failed())?;
        if read == 0 {
            return Err(write_failed());
        }
        output
            .write_all(&buffer[..read])
            .map_err(|_| write_failed())?;
        remaining -= read as u64;
    }
    Ok(())
}

fn rewrite_missing_spans(
    chat_temp: &Path,
    target: &Path,
    planned: &[PlannedAttachment],
    missing_indices: &[usize],
) -> Result<(), ExportError> {
    let rewrite_temp = temp_path_beside(target);
    let mut guard = TempGuard {
        path: rewrite_temp.clone(),
        armed: true,
    };
    let mut output = create_private_file(&rewrite_temp).map_err(create_error)?;
    let mut input = File::open(chat_temp).map_err(|_| write_failed())?;
    let mut buffer = vec![0u8; EXPORT_COPY_BUFFER];
    let mut cursor = 0u64;
    for &index in missing_indices {
        let span = &planned[index];
        if span.start_offset < cursor || span.end_offset < span.start_offset {
            return Err(write_failed());
        }
        copy_exact_bytes(&mut input, &mut output, span.start_offset - cursor, &mut buffer)?;
        let skip_len = i64::try_from(span.end_offset - span.start_offset)
            .map_err(|_| write_failed())?;
        input
            .seek(SeekFrom::Current(skip_len))
            .map_err(|_| write_failed())?;
        output
            .write_all(span.omitted_line.as_bytes())
            .and_then(|()| output.write_all(b"\n"))
            .map_err(|_| write_failed())?;
        cursor = span.end_offset;
    }
    io::copy(&mut input, &mut output).map_err(|_| write_failed())?;
    output.flush().map_err(|_| write_failed())?;
    drop(output);
    drop(input);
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
    let mut chat_offset = 0u64;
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
                        start_offset: 0,
                        end_offset: 0,
                    })
                })
            } else {
                None
            };
            let line = message_line(
                &message,
                included.as_ref().map(|item| item.zip_name.as_str()),
                &tz,
            );
            let line_bytes = line.as_bytes();
            let start_offset = chat_offset;
            let Some(record_len) = (line_bytes.len() as u64).checked_add(1) else {
                stream_error = Some(write_failed());
                return Ok(false);
            };
            let Some(end_offset) = start_offset.checked_add(record_len) else {
                stream_error = Some(write_failed());
                return Ok(false);
            };
            if chat_file.write_all(line_bytes).is_err() || chat_file.write_all(b"\n").is_err() {
                stream_error = Some(write_failed());
                return Ok(false);
            }
            chat_offset = end_offset;
            if let Some(mut item) = included {
                item.start_offset = start_offset;
                item.end_offset = end_offset;
                planned.push(item);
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
    let mut missing_indices: Vec<usize> = Vec::new();
    for (index, attachment) in planned.iter().enumerate() {
        if cancel() {
            return Err(ExportError::Cancelled);
        }
        let mut source = match File::open(&attachment.source) {
            Ok(file) if file.metadata().is_ok_and(|meta| meta.is_file()) => file,
            _ => {
                missing_media += 1;
                missing_indices.push(index);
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
    if !missing_indices.is_empty() {
        rewrite_missing_spans(&chat_temp, target, &planned, &missing_indices)?;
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

#[cfg(test)]
mod tests_regression {
    use super::*;
    use crate::domain::{
        CHAT_LOCK_LOCKOUT_THRESHOLD, CallOutcome, MediaMeta, MediaStatus, MessageId, ReceiptState,
        UserId, chat_lock_backoff_secs, chat_lock_lockout_remaining, chat_lock_record_failure,
        hash_chat_lock_passcode, is_legacy_chat_lock_hash, make_chat_lock_passcode,
        make_chat_lock_passcode_checked, new_chat_lock_salt, verify_chat_lock_passcode,
    };
    use crate::storage::SqliteChatStore;
    use std::cell::Cell;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("wr-export-reg-{}-{name}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn msg(chat: &ChatId, id: &str, ts: i64, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id), chat_id: chat.clone(), sender_id: UserId::new(chat.0.clone()),
            sender_name: "Ana".into(), outgoing: false, timestamp: ts, seq: 0, kind, reply_to: None,
            reactions: Vec::new(), receipt: ReceiptState::Read, edited: false, deleted: false,
            starred: false, forwarded: false, mentions: Vec::new(), view_once: false,
            view_once_opened: false, kept: false, ephemeral_expiration: 0, ephemeral_start: 0,
            link_preview: None, label_ids: Vec::new(),
        }
    }

    fn media(mime: &str, path: &Path) -> MediaMeta {
        MediaMeta { mime_type: mime.into(), size_bytes: Some(5), local_path: Some(path.to_path_buf()), status: MediaStatus::Ready, ..MediaMeta::default() }
    }

    fn export_and_read(dir: &Path, msgs: &[MessageItem], remove: &[PathBuf]) -> (ExportSummary, String) {
        let target = dir.join("chat.zip");
        let store = SqliteChatStore::open_in_memory().unwrap();
        store.upsert_messages(msgs).unwrap();
        let (expected, vanished) = (msgs.len() as u64, Cell::new(false));
        let summary = export_chat_to_zip(&store, &msgs[0].chat_id, true, &target, &|| false, &mut |done, total| {
            if !vanished.get() && total == expected && done == expected {
                for path in remove { fs::remove_file(path).unwrap(); }
                vanished.set(true);
            }
        }).unwrap();
        assert!(vanished.get());
        let mut archive = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        let mut chat_txt = String::new();
        archive.by_name("chat.txt").unwrap().read_to_string(&mut chat_txt).unwrap();
        (summary, chat_txt)
    }

    #[test]
    fn missing_media_with_multiline_caption_does_not_duplicate_lines() {
        let dir = temp_dir("multiline");
        let photo = dir.join("multi.jpg");
        fs::write(&photo, b"photo").unwrap();
        let (chat, base) = (ChatId::new("15550002222@s.whatsapp.net"), 1_700_000_000i64);
        let caption = Some("Alpha line\nBeta line\nGamma line".into());
        let img = MessageKind::Image { media: media("image/jpeg", &photo), caption };
        let msgs = [msg(&chat, "m1", base, img), msg(&chat, "m2", base + 10, MessageKind::Text("After".into()))];
        let (summary, txt) = export_and_read(&dir, &msgs, &[photo]);
        assert_eq!(summary.media_files, 0);
        assert_eq!(txt.matches("<media omitted>:").count(), 1);
        for needle in ["Alpha line", "Beta line", "Gamma line", "] Ana: After"] {
            assert_eq!(txt.matches(needle).count(), 1, "{needle}");
        }
        assert!(!txt.contains(&format!("photo-{base}-1.jpg")));
        assert!(txt.contains("1 media file was missing and not included."));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_media_rewrite_leaves_text_with_matching_filename_or_prefix_untouched() {
        let dir = temp_dir("prefix");
        let (photo, doc) = (dir.join("p.jpg"), dir.join("d.pdf"));
        fs::write(&photo, b"photo").unwrap();
        fs::write(&doc, b"doc").unwrap();
        let (chat, base) = (ChatId::new("15550003333@s.whatsapp.net"), 1_700_000_000i64);
        let ref_photo = format!("Look at this: photo-{base}-1.jpg please");
        let (ref_prefix, ref_exact) = ("See ref: doc-1 for notes", "Exact mention: doc-10.pdf");
        let img = MessageKind::Image { media: media("image/jpeg", &photo), caption: Some("Pic".into()) };
        let mut msgs = vec![msg(&chat, "m1", base, img)];
        for idx in 2..=7 {
            msgs.push(msg(&chat, &format!("m{idx}"), base + idx, MessageKind::Text(format!("filler {idx}"))));
        }
        let pdf = MessageKind::Document { media: media("application/pdf", &doc), file_name: "doc.pdf".into(), caption: Some("Ten".into()) };
        msgs.extend([
            msg(&chat, "m8", base + 8, MessageKind::Text(ref_photo.clone())),
            msg(&chat, "m9", base + 9, MessageKind::Text(ref_prefix.into())),
            msg(&chat, "m10", base + 10, pdf),
            msg(&chat, "m11", base + 11, MessageKind::Text(ref_exact.into())),
        ]);
        let (summary, txt) = export_and_read(&dir, &msgs, &[photo, doc]);
        assert_eq!(summary.media_files, 0);
        for line in [ref_photo.as_str(), ref_prefix, ref_exact] {
            assert!(txt.contains(&format!("] Ana: {line}\n")), "{line}");
        }
        assert!(txt.contains("] Ana: <media omitted>: Pic\n"));
        assert!(txt.contains("] Ana: <media omitted>: doc.pdf — Ten\n"));
        assert!(txt.contains("2 media files were missing and not included."));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_counts_include_ephemeral_system_and_call_as_excluded() {
        let store = SqliteChatStore::open_in_memory().unwrap();
        let (chat, now) = (ChatId::new("15550004444@s.whatsapp.net"), 1_700_000_500i64);
        let normal = msg(&chat, "n", now, MessageKind::Text("hi".into()));
        let mut vo = msg(&chat, "vo", now + 1, MessageKind::Text("once".into()));
        vo.view_once = true;
        let mut eph_text = msg(&chat, "et", now + 2, MessageKind::Text("soon".into()));
        eph_text.ephemeral_expiration = 86_400;
        let mut eph_sys = msg(&chat, "es", now + 3, MessageKind::System("notice".into()));
        eph_sys.ephemeral_expiration = 86_400;
        let call = MessageKind::Call { call_id: None, is_video: false, is_group: false, outcome: CallOutcome::Missed, duration_secs: None };
        let mut eph_call = msg(&chat, "ec", now + 4, call);
        eph_call.ephemeral_expiration = 86_400;
        let sys_plain = msg(&chat, "sp", now + 5, MessageKind::System("plain".into()));
        let rows = [normal, vo, eph_text, eph_sys, eph_call, sys_plain];
        store.upsert_messages(&rows).unwrap();
        let (included, excluded) = (store.count_export_messages(&chat, now + 10).unwrap(), store.count_export_excluded(&chat).unwrap());
        assert_eq!((included, excluded), (2, 4));
        assert_eq!(included + excluded, rows.len() as u64);
        let mut streamed = Vec::new();
        store.stream_export_messages(&chat, now + 10, &mut |m| { streamed.push(m.id.0); Ok(true) }).unwrap();
        assert_eq!(streamed, ["n", "sp"]);
    }

    #[test]
    fn chat_lock_argon2id_round_trip_legacy_fallback_and_lockout() {
        let ((h1, s1), (h2, s2)) = (make_chat_lock_passcode("1234"), make_chat_lock_passcode("1234"));
        assert!(h1.starts_with("$argon2id$v=19$m=19456,t=2,p=1$") && h1 != h2);
        assert!(s1.is_empty() && s2.is_empty() && !is_legacy_chat_lock_hash(&h1));
        assert!(verify_chat_lock_passcode("1234", &h1, &s1) && !verify_chat_lock_passcode("9999", &h1, &s1));
        let downgraded = h1.replacen("$argon2id$", "$argon2i$", 1);
        assert!(is_legacy_chat_lock_hash(&downgraded) && !verify_chat_lock_passcode("1234", &downgraded, ""));
        assert!(!verify_chat_lock_passcode("1234", "$argon2id$bad", ""));
        let (ch, cs) = make_chat_lock_passcode_checked("5678").unwrap();
        assert!(cs.is_empty() && verify_chat_lock_passcode("5678", &ch, &cs));
        let ls = new_chat_lock_salt();
        let lh = hash_chat_lock_passcode("4321", &ls);
        assert!(is_legacy_chat_lock_hash(&lh) && verify_chat_lock_passcode("4321", &lh, &ls));
        assert!(!verify_chat_lock_passcode("0000", &lh, &ls) && !verify_chat_lock_passcode("4321", &lh, "other-salt"));
        assert_eq!(CHAT_LOCK_LOCKOUT_THRESHOLD, 5);
        assert_eq!((chat_lock_backoff_secs(4), chat_lock_backoff_secs(5), chat_lock_backoff_secs(10)), (0, 30, 900));
        assert_eq!((chat_lock_record_failure(0, 100), chat_lock_record_failure(4, 100), chat_lock_record_failure(5, 200)), ((1, 0), (5, 130), (6, 260)));
        assert_eq!(chat_lock_lockout_remaining(130, 100), 30);
    }
}
