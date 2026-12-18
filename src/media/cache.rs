use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{MediaError, Result};
use crate::bridge::OutgoingMediaKind;

pub const WAVEFORM_BINS: usize = 64;

const WAVEFORM_FLOOR: f64 = 0.01;

pub fn save_temp_attachment(cache_dir: &Path, bytes: &[u8], extension: &str) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let path = unique_path(cache_dir, extension);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path)?;
    if let Err(error) = file.write_all(bytes) {
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(path)
}

pub(crate) fn unique_path(dir: &Path, extension: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let usable =
        (1..=10).contains(&extension.len()) && extension.bytes().all(|b| b.is_ascii_alphanumeric());
    let extension = if usable { extension.as_str() } else { "bin" };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!(
        "tmp-{nanos}-{}-{}.{extension}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

pub fn infer_outgoing_kind(path: &Path) -> OutgoingMediaKind {
    use OutgoingMediaKind::{Audio, Document, Image, Sticker, Video};
    match path.extension().and_then(|e| e.to_str()) {
        Some(extension) => match extension.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "png" => Image,
            "webp" => Sticker,
            "mp4" | "m4v" | "mov" | "3gp" | "webm" | "mkv" => Video,
            "mp3" | "m4a" | "aac" | "ogg" | "opus" | "wav" | "flac" | "amr" => Audio,
            _ => Document,
        },
        None => sniff(path).unwrap_or(Document),
    }
}

fn sniff(path: &Path) -> Option<OutgoingMediaKind> {
    use OutgoingMediaKind::{Audio, Image, Sticker, Video};
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut head = Vec::with_capacity(12);
    File::open(path)
        .ok()?
        .take(12)
        .read_to_end(&mut head)
        .ok()?;
    let at = |offset: usize, magic: &[u8]| head.get(offset..offset + magic.len()) == Some(magic);
    if at(0, b"\x89PNG\r\n\x1a\n") || at(0, b"\xff\xd8\xff") {
        Some(Image)
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some(Sticker)
    } else if (at(0, b"RIFF") && at(8, b"WAVE"))
        || at(0, b"OggS")
        || at(0, b"ID3")
        || at(0, b"fLaC")
        || (at(4, b"ftyp") && at(8, b"M4A"))
    {
        Some(Audio)
    } else if at(4, b"ftyp")
        && [b"isom", b"mp41", b"mp42", b"qt  "]
            .iter()
            .any(|b| at(8, *b))
    {
        Some(Video)
    } else {
        None
    }
}

pub fn compute_waveform(samples: &[f32], bins: usize) -> Vec<u8> {
    if samples.is_empty() {
        return vec![0; bins];
    }
    let len = samples.len() as u128;
    let rms: Vec<f64> = (0..bins as u128)
        .map(|bin| {
            let start = (bin * len / bins as u128) as usize;
            let end = ((bin + 1) * len / bins as u128) as usize;
            let slice = &samples[start..end.max(start + 1)];
            let sum: f64 = slice
                .iter()
                .filter(|s| s.is_finite())
                .map(|&s| f64::from(s) * f64::from(s))
                .sum();
            (sum / slice.len() as f64).sqrt()
        })
        .collect();
    let loudest = rms.iter().copied().fold(WAVEFORM_FLOOR, f64::max);
    rms.iter()
        .map(|r| (r / loudest * 100.0).round().min(100.0) as u8)
        .collect()
}

pub fn touch(path: &Path) -> Result<()> {
    File::options()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::now())?;
    Ok(())
}

pub fn prune_cache(cache_dir: &Path, max_bytes: u64) -> Result<usize> {
    Ok(prune_cache_paths(cache_dir, max_bytes, &|_| false)?.len())
}

const PRUNE_GRACE: std::time::Duration = std::time::Duration::from_secs(600);

fn never_prune(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".thumb.jpg")
        || name.ends_with(".part")
        || name == super::stickers::STICKERS_FILE
        || path.components().any(|c| {
            c.as_os_str() == "avatars" || c.as_os_str() == super::stickers::STICKERS_DIR
        })
}

pub fn prune_cache_paths(
    cache_dir: &Path,
    max_bytes: u64,
    protected: &dyn Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>> {
    let recent = SystemTime::now()
        .checked_sub(PRUNE_GRACE)
        .unwrap_or(UNIX_EPOCH);
    let mut files = Vec::new();
    let mut dirs = vec![cache_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                dirs.push(entry.path());
            } else if metadata.is_file() {
                let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
                files.push((modified, entry.path(), metadata.len()));
            }
        }
    }
    let mut total: u64 = files.iter().map(|f| f.2).sum();
    files.sort();
    let mut removed = Vec::new();
    for (modified, path, len) in files {
        if total <= max_bytes {
            break;
        }
        if modified > recent || never_prune(&path) || protected(&path) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => removed.push(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => continue,
        }
        total -= len;
    }
    Ok(removed)
}

pub fn open_externally(path: &Path) -> Result<()> {
    let path = fs::canonicalize(path)?;
    if is_runnable(&path) {
        if let Some(folder) = path.parent() {
            open::that_detached(folder)?;
        }
        return Err(MediaError::UnsafeToOpen);
    }
    open::that_detached(path)?;
    Ok(())
}

const SAFE_TO_OPEN: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff", "mp4",
    "m4v", "mov", "webm", "mkv", "avi", "3gp", "mp3", "m4a", "aac", "ogg", "oga", "opus", "wav",
    "flac", "amr", "pdf", "txt", "md", "csv", "tsv", "rtf", "odt", "ods", "odp", "doc", "docx",
    "xls", "xlsx", "ppt", "pptx", "pages", "numbers", "key", "epub", "vcf", "ics", "json", "xml",
    "zip", "tar", "gz", "7z", "rar",
];

fn is_runnable(path: &Path) -> bool {
    let allowed = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SAFE_TO_OPEN.contains(&e.to_ascii_lowercase().as_str()));
    !allowed || has_exec_bits(path) || starts_like_program(path)
}

fn has_exec_bits(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

fn starts_like_program(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    let Ok(mut file) = fs::File::open(path) else {
        return true;
    };
    let read = file.read(&mut head).unwrap_or(0);
    let head = &head[..read];
    head.starts_with(b"\x7fELF") || head.starts_with(b"#!") || head.starts_with(b"MZ")
}
