//! The media cache directory and small file helpers.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{MediaError, Result};
use crate::bridge::OutgoingMediaKind;

/// Bars in a WhatsApp voice-note waveform.
pub const WAVEFORM_BINS: usize = 64;

/// RMS below which a waveform isn't stretched to full height, so silence stays flat.
const WAVEFORM_FLOOR: f64 = 0.01;

/// Writes `bytes` to a new, uniquely named file in `cache_dir` (created if needed), readable
/// only by the current user. `extension` may have a leading dot; anything unusual becomes `bin`.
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

/// How to send a file: by extension, or by its first bytes when it has none.
///
/// Only `.webp` becomes a sticker. GIFs go as documents, because a WhatsApp image message
/// would lose the animation.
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
    // Regular files only: opening a FIFO would block.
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

/// `bins` bars of RMS amplitude in `0..=100`, scaled so the loudest bar is 100 unless the whole
/// signal is near silent. Empty input gives all zeros.
pub fn compute_waveform(samples: &[f32], bins: usize) -> Vec<u8> {
    if samples.is_empty() {
        return vec![0; bins];
    }
    let len = samples.len() as u128;
    let rms: Vec<f64> = (0..bins as u128)
        .map(|bin| {
            // With fewer samples than bins, neighbouring bins share a sample.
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

/// Marks a cached file as just used, so [`prune_cache`] keeps it longer.
pub fn touch(path: &Path) -> Result<()> {
    File::options()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::now())?;
    Ok(())
}

/// Deletes the least recently modified files under `cache_dir` until at most `max_bytes` remain,
/// returning how many went. Recurses, never follows symlinks, and leaves directories.
///
/// Every file below `cache_dir` is fair game: never point it at a directory holding anything
/// that can't be downloaded again.
pub fn prune_cache(cache_dir: &Path, max_bytes: u64) -> Result<usize> {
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
            // Neither call follows symlinks. A file can vanish while we look.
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
    let mut removed = 0;
    for (_, path, len) in files {
        if total <= max_bytes {
            break;
        }
        match fs::remove_file(path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // Busy or read-only: try the next oldest.
            Err(_) => continue,
        }
        total -= len;
    }
    Ok(removed)
}

/// Opens a file in the system's default app. Attachments come from other people, so files the
/// desktop might execute are refused.
pub fn open_externally(path: &Path) -> Result<()> {
    // Absolute, so a name starting with `-` isn't read as an option by the opener.
    let path = fs::canonicalize(path)?;
    if is_runnable(&path) {
        return Err(MediaError::UnsafeToOpen);
    }
    open::that_detached(path)?;
    Ok(())
}

fn is_runnable(path: &Path) -> bool {
    const RUNNABLE: &[&str] = &[
        "appimage", "app", "bat", "cmd", "com", "command", "cpl", "desktop", "exe", "hta", "jar",
        "js", "jse", "lnk", "msi", "pif", "ps1", "reg", "run", "scr", "sh", "vbe", "vbs", "wsf",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| RUNNABLE.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::media::test_dir::TestDir;

    #[test]
    fn waveform_scales_loudness_to_the_requested_bins() {
        let mut samples = vec![0.25_f32; 6400];
        samples[3200..].fill(-0.5);
        let bars = compute_waveform(&samples, WAVEFORM_BINS);
        assert_eq!(bars.len(), 64);
        assert!(bars[..32].iter().all(|&b| b == 50));
        assert!(bars[32..].iter().all(|&b| b == 100));
    }

    #[test]
    fn waveform_handles_edge_cases() {
        assert_eq!(compute_waveform(&[], 64), vec![0; 64]);
        assert!(compute_waveform(&[0.5], 0).is_empty());
        assert_eq!(compute_waveform(&[0.5, 0.0], 4), [100, 100, 0, 0]);
        assert_eq!(compute_waveform(&[f32::NAN, f32::INFINITY], 2), [0, 0]);
        // Faint noise isn't blown up to full height.
        assert_eq!(compute_waveform(&[0.001; 8], 2), [10, 10]);
        assert_eq!(compute_waveform(&[4.0; 8], 2), [100, 100]);
    }

    #[test]
    fn outgoing_kind_follows_extension_then_magic() {
        use OutgoingMediaKind::{Audio, Document, Image, Sticker, Video};
        for (name, kind) in [
            ("a.JPG", Image),
            ("a.png", Image),
            ("a.webp", Sticker),
            ("a.mp4", Video),
            ("a.opus", Audio),
            ("a.m4a", Audio),
            ("a.gif", Document),
            ("a.pdf", Document),
            ("missing", Document),
        ] {
            assert_eq!(infer_outgoing_kind(Path::new(name)), kind, "{name}");
        }
        let dir = TestDir::new();
        for (index, (bytes, kind)) in [
            (&b"\x89PNG\r\n\x1a\n0000"[..], Image),
            (b"\xff\xd8\xff\xe0", Image),
            (b"RIFF0000WEBP", Sticker),
            (b"RIFF0000WAVE", Audio),
            (b"OggS", Audio),
            (b"0000ftypM4A ", Audio),
            (b"0000ftypisom", Video),
            (b"0000ftypheic", Document),
            (b"hi", Document),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(format!("file{index}"));
            fs::write(&path, bytes).unwrap();
            assert_eq!(infer_outgoing_kind(&path), kind, "case {index}");
        }
    }

    #[test]
    fn temp_attachments_are_unique_private_and_contained() {
        let dir = TestDir::new();
        let cache = dir.path().join("nested");
        let a = save_temp_attachment(&cache, b"one", ".PNG").unwrap();
        let b = save_temp_attachment(&cache, b"two", "png").unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).unwrap(), b"one");
        assert_eq!(a.extension().unwrap(), "png");
        let hostile = save_temp_attachment(&cache, b"x", "../../etc").unwrap();
        assert_eq!(hostile.parent(), Some(cache.as_path()));
        assert_eq!(hostile.extension().unwrap(), "bin");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(a).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn prune_removes_oldest_first_until_it_fits() {
        let dir = TestDir::new();
        fs::create_dir(dir.path().join("sub")).unwrap();
        let write = |name: &str, age: u64| {
            let path = dir.path().join(name);
            fs::write(&path, [0; 10]).unwrap();
            let when = SystemTime::now() - Duration::from_secs(age);
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(when)
                .unwrap();
            path
        };
        let oldest = write("sub/oldest", 300);
        let used = write("used", 200);
        let newer = write("newer", 100);
        assert_eq!(prune_cache(dir.path(), 30).unwrap(), 0);
        touch(&used).unwrap();
        assert_eq!(prune_cache(dir.path(), 15).unwrap(), 2);
        assert!(!oldest.exists() && !newer.exists() && used.exists());
        assert_eq!(prune_cache(&dir.path().join("absent"), 0).unwrap(), 0);
    }

    #[test]
    fn open_externally_refuses_missing_and_runnable_files() {
        let dir = TestDir::new();
        let missing = open_externally(&dir.path().join("nope.pdf"));
        assert!(matches!(missing, Err(MediaError::Io(_))));
        let script = save_temp_attachment(dir.path(), b"#!/bin/sh\n", "sh").unwrap();
        assert!(matches!(
            open_externally(&script),
            Err(MediaError::UnsafeToOpen)
        ));
    }
}
