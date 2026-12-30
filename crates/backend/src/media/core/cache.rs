use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::media::{MediaError, Result};

pub use super::waveform::{WAVEFORM_BINS, compute_waveform};
pub use crate::domain::infer_outgoing_kind;

pub fn save_temp_attachment(cache_dir: &Path, bytes: &[u8], extension: &str) -> Result<PathBuf> {
    crate::domain::platform_fs::create_private_dir(cache_dir)?;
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

pub fn unique_path(dir: &Path, extension: &str) -> PathBuf {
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
const PART_PRUNE_GRACE: std::time::Duration = std::time::Duration::from_secs(3600);

fn sticker_sound_beside(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    for suffix in [
        ".sound.ogg",
        ".sound.m4a",
        ".sound.mp3",
        ".sound.aac",
        ".sound.wav",
        ".sound.webm",
        ".ogg",
    ] {
        if let Some(stem) = name.strip_suffix(suffix)
            && path.with_file_name(format!("{stem}.webp")).is_file()
        {
            return true;
        }
    }
    false
}

fn never_prune(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".link.jpg")
        || name == super::stickers::STICKERS_FILE
        || name == crate::storage::comments::COMMENTS_FILE
        || sticker_sound_beside(path)
        || path
            .components()
            .any(|c| c.as_os_str() == "avatars" || c.as_os_str() == super::stickers::STICKERS_DIR)
}

fn is_stale_temp_file(name: &str) -> bool {
    name.ends_with(".part")
        || name.contains(".part-")
        || (name.starts_with("tmp-") && name.ends_with(".wav"))
        || name.starts_with(".strip-")
        || name.starts_with(".gif-transcode-")
}

pub fn remove_stale_part_files(
    cache_dir: &Path,
    max_age: std::time::Duration,
) -> io::Result<usize> {
    let now = SystemTime::now();
    let mut removed = 0usize;
    let mut dirs = vec![cache_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if metadata.is_dir() {
                dirs.push(path);
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let is_part = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_stale_temp_file);
            if !is_part {
                continue;
            }
            let stale = if max_age.is_zero() {
                true
            } else {
                let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
                now.duration_since(modified).is_ok_and(|age| age >= max_age)
            };
            if stale {
                match fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(removed)
}

pub fn prune_cache_paths(
    cache_dir: &Path,
    max_bytes: u64,
    protected: &dyn Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>> {
    let now = SystemTime::now();
    let recent = now.checked_sub(PRUNE_GRACE).unwrap_or(UNIX_EPOCH);
    let part_recent = now.checked_sub(PART_PRUNE_GRACE).unwrap_or(UNIX_EPOCH);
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
        let is_part = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".part"));
        if (is_part && modified > part_recent)
            || modified > recent
            || never_prune(&path)
            || protected(&path)
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::test_dir::TestDir;

    #[test]
    fn prune_cache_paths_never_deletes_comments_json() {
        let dir = TestDir::new();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        let comments = dir.path().join(crate::storage::comments::COMMENTS_FILE);
        let stale = dir.path().join("old.jpg");
        fs::write(&comments, b"{\"threads\":[]}").unwrap();
        fs::write(&stale, b"stale-bytes").unwrap();
        File::options()
            .write(true)
            .open(&comments)
            .unwrap()
            .set_modified(old)
            .unwrap();
        File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(old)
            .unwrap();

        let removed = prune_cache_paths(dir.path(), 0, &|_| false).unwrap();
        assert_eq!(removed, vec![stale.clone()]);
        assert!(comments.exists());
        assert!(!stale.exists());
    }

    #[test]
    fn prune_cache_paths_protects_link_previews_and_sticker_sounds() {
        let dir = TestDir::new();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        let link = dir.path().join("abc.link.jpg");
        let sticker = dir.path().join("stk.webp");
        let sound_sidecar = dir.path().join("stk.sound.ogg");
        let plain_sound = dir.path().join("stk.ogg");
        let voice = dir.path().join("voice.ogg");
        for file in [&link, &sticker, &sound_sidecar, &plain_sound, &voice] {
            fs::write(file, b"bytes").unwrap();
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let removed = prune_cache_paths(dir.path(), 0, &|_| false).unwrap();
        assert!(link.exists());
        assert!(sound_sidecar.exists());
        assert!(plain_sound.exists());
        assert!(!voice.exists());
        assert!(removed.contains(&voice));
        assert!(removed.contains(&sticker));
    }

    #[test]
    fn prune_cache_paths_prunes_orphaned_thumbs_and_keeps_protected_thumbs() {
        let dir = TestDir::new();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        let orphan = dir.path().join("orphan.thumb.jpg");
        let kept = dir.path().join("active.thumb.jpg");
        for file in [&orphan, &kept] {
            fs::write(file, b"thumb-bytes").unwrap();
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let kept_clone = kept.clone();
        let removed = prune_cache_paths(dir.path(), 0, &|p| p == kept_clone).unwrap();
        assert_eq!(removed, vec![orphan.clone()]);
        assert!(!orphan.exists());
        assert!(kept.exists());
    }

    #[test]
    fn prune_cache_paths_reclaims_old_part_files_and_keeps_recent_ones() {
        let dir = TestDir::new();
        let now = SystemTime::now();
        let recent_part = dir.path().join("active.part");
        let stale_part = dir.path().join("abandoned.part");
        fs::write(&recent_part, b"downloading").unwrap();
        fs::write(&stale_part, b"abandoned").unwrap();
        File::options()
            .write(true)
            .open(&recent_part)
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(1800))
            .unwrap();
        File::options()
            .write(true)
            .open(&stale_part)
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(7200))
            .unwrap();

        let removed = prune_cache_paths(dir.path(), 0, &|_| false).unwrap();
        assert_eq!(removed, vec![stale_part.clone()]);
        assert!(!stale_part.exists());
        assert!(recent_part.exists());

        let nested = dir.path().join("nested");
        fs::create_dir_all(&nested).unwrap();
        let nested_part = nested.join("other.part");
        fs::write(&nested_part, b"stale").unwrap();
        File::options()
            .write(true)
            .open(&nested_part)
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(300))
            .unwrap();
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::from_secs(600)).unwrap(),
            1
        );
        assert!(!recent_part.exists());
        assert!(nested_part.exists());
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::ZERO).unwrap(),
            1
        );
        assert!(!nested_part.exists());
    }

    #[test]
    fn remove_stale_part_files_cleans_atomic_part_and_temp_wav_files() {
        let dir = TestDir::new();
        let now = SystemTime::now();
        let old = now - std::time::Duration::from_secs(1200);
        let atomic_part = dir.path().join("settings.json.part-1234-7");
        let temp_wav = dir.path().join("tmp-1700000000-1234-0.wav");
        let fresh_wav = dir.path().join("tmp-1700000001-1234-1.wav");
        let real_wav = dir.path().join("voice.wav");
        let other_tmp = dir.path().join("tmp-1700000002-1234-2.jpg");
        for file in [&atomic_part, &temp_wav, &fresh_wav, &real_wav, &other_tmp] {
            fs::write(file, b"bytes").unwrap();
        }
        for file in [&atomic_part, &temp_wav, &real_wav, &other_tmp] {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::from_secs(600)).unwrap(),
            2
        );
        assert!(!atomic_part.exists());
        assert!(!temp_wav.exists());
        assert!(fresh_wav.exists());
        assert!(real_wav.exists());
        assert!(other_tmp.exists());
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::ZERO).unwrap(),
            1
        );
        assert!(!fresh_wav.exists());
        assert!(real_wav.exists());
        assert!(other_tmp.exists());
    }

    #[test]
    fn remove_stale_part_files_cleans_strip_and_gif_transcode_temp_files() {
        let dir = TestDir::new();
        let old = SystemTime::now() - std::time::Duration::from_secs(1200);
        let strip_tmp = dir.path().join(".strip-1234-0.mp4");
        let gif_tmp = dir.path().join(".gif-transcode-1234-1.mp4");
        let fresh_gif_tmp = dir.path().join(".gif-transcode-1234-2.mp4");
        let keep = dir.path().join("video.mp4");
        for file in [&strip_tmp, &gif_tmp, &fresh_gif_tmp, &keep] {
            fs::write(file, b"bytes").unwrap();
        }
        for file in [&strip_tmp, &gif_tmp, &keep] {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::from_secs(600)).unwrap(),
            2
        );
        assert!(!strip_tmp.exists());
        assert!(!gif_tmp.exists());
        assert!(fresh_gif_tmp.exists());
        assert!(keep.exists());
        assert_eq!(
            remove_stale_part_files(dir.path(), std::time::Duration::ZERO).unwrap(),
            1
        );
        assert!(!fresh_gif_tmp.exists());
        assert!(keep.exists());
    }
}
