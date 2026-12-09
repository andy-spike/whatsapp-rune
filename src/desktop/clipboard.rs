//! Clipboard and file-drop helpers.
//!
//! The clipboard calls wait on Rune's clipboard worker (up to 5 s if the owner stalls). Inside
//! UI handlers prefer `rune::Tx`'s async clipboard methods where they fit.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rune::{ClipboardImage, ClipboardOffer};

use super::paths::create_private_dir;
use crate::bridge::OutgoingMediaKind;

pub fn copy_text(text: &str) -> bool {
    rune::clipboard::clipboard_write_formats(ClipboardOffer::new().text(text)).is_ok()
}

/// Saves a PNG on the clipboard to `cache_dir/paste/`. `None` when there is no image.
pub fn read_pasted_image_to_file(cache_dir: &Path) -> Option<PathBuf> {
    let bytes = rune::clipboard::clipboard_read_format("image/png")?;
    // Checks the PNG header and Rune's clipboard size cap.
    let image = ClipboardImage::from_png(bytes)?;
    save_paste(cache_dir, image.png()).ok()
}

fn save_paste(cache_dir: &Path, png: &[u8]) -> io::Result<PathBuf> {
    let dir = cache_dir.join("paste");
    create_private_dir(&dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = dir.join(format!("paste-{stamp}-{}.png", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(png)?;
    Ok(path)
}

/// Only formats WhatsApp renders inline get a media kind; everything else is sent as a file.
fn kind_for(path: &Path) -> OutgoingMediaKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" => OutgoingMediaKind::Image,
        "webp" => OutgoingMediaKind::Sticker,
        "mp4" | "m4v" | "mov" => OutgoingMediaKind::Video,
        "mp3" | "ogg" | "oga" | "opus" | "m4a" | "aac" => OutgoingMediaKind::Audio,
        _ => OutgoingMediaKind::Document,
    }
}

/// Keeps drop order; directories are skipped.
pub fn classify_dropped_files(paths: &[PathBuf]) -> Vec<(PathBuf, OutgoingMediaKind)> {
    paths
        .iter()
        .filter(|path| !path.is_dir())
        .map(|path| (path.clone(), kind_for(path)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use OutgoingMediaKind::{Audio, Document, Image, Sticker, Video};

    #[test]
    fn classifies_dropped_files_in_order() {
        let cases = [
            ("a.JPG", Image),
            ("b.jpeg", Image),
            ("c.png", Image),
            ("d.mp4", Video),
            ("e.mov", Video),
            ("f.mp3", Audio),
            ("g.opus", Audio),
            ("h.m4a", Audio),
            ("i.pdf", Document),
            ("j.gif", Document),
            ("k.mkv", Document),
            ("Makefile", Document),
            ("l.webp", Sticker),
        ];
        let paths: Vec<PathBuf> = cases.iter().map(|(p, _)| PathBuf::from(p)).collect();
        let kinds: Vec<_> = classify_dropped_files(&paths);
        assert_eq!(kinds.len(), cases.len());
        for ((path, kind), (name, expected)) in kinds.iter().zip(cases) {
            assert_eq!((path.as_path(), *kind), (Path::new(name), expected));
        }
        assert!(classify_dropped_files(&[std::env::temp_dir()]).is_empty());
    }

    #[test]
    fn pasted_images_are_saved_under_paste() {
        let root = std::env::temp_dir().join(format!("wr-paste-{}", std::process::id()));
        let path = save_paste(&root, b"png bytes").unwrap();
        assert!(path.starts_with(root.join("paste")));
        assert_eq!(fs::read(&path).unwrap(), b"png bytes");
        fs::remove_dir_all(root).unwrap();
    }
}
