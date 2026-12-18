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

pub fn read_pasted_image_to_file(cache_dir: &Path) -> Option<PathBuf> {
    let bytes = rune::clipboard::clipboard_read_format("image/png")?;
    let image = ClipboardImage::from_png(bytes)?;
    save_paste(cache_dir, image.png()).ok()
}

pub fn save_pasted_png(png: &[u8]) -> io::Result<PathBuf> {
    let cache_dir = super::paths::AppPaths::resolve()?.media_cache_dir;
    save_paste(&cache_dir, png)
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

fn kind_for(path: &Path) -> OutgoingMediaKind {
    crate::media::infer_outgoing_kind(path)
}

pub fn classify_dropped_files(paths: &[PathBuf]) -> Vec<(PathBuf, OutgoingMediaKind)> {
    paths
        .iter()
        .filter(|path| !path.is_dir())
        .map(|path| (path.clone(), kind_for(path)))
        .collect()
}
