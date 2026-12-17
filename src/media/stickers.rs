use std::fs::{self, OpenOptions};
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::domain::StickerEntry;

pub const STICKERS_FILE: &str = "stickers.json";
pub const STICKERS_DIR: &str = "stickers";
pub const MAX_RECENT_STICKERS: usize = 30;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickerCatalog {
    pub entries: Vec<StickerEntry>,
}

pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |b| u32::from(*b));
        let b2 = chunk.get(2).map_or(0, |b| u32::from(*b));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn sticker_filehash(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    base64_encode(&digest)
}

pub fn sticker_filehash_of_path(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(sticker_filehash(&bytes))
}

pub fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in &digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn unique_temp(dir: &Path, label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!(
        ".{label}-{}-{nanos}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write_private(dir: &Path, dest: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = unique_temp(dir, "sticker");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, dest));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::WebP)
        .into_dimensions()
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}

impl StickerCatalog {
    pub fn file_path(cache_dir: &Path) -> PathBuf {
        cache_dir.join(STICKERS_FILE)
    }

    pub fn load(cache_dir: &Path) -> Self {
        let path = Self::file_path(cache_dir);
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut catalog) => {
                catalog.sanitize();
                catalog
            }
            Err(error) => {
                tracing::warn!(%error, "could not read the sticker catalog");
                Self::default()
            }
        }
    }

    pub fn save(&self, cache_dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_private(cache_dir, &Self::file_path(cache_dir), &bytes)
    }

    fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.entries
            .retain(|entry| !entry.filehash.is_empty() && (entry.favorite || entry.recent));
        self.entries
            .retain(|entry| seen.insert(entry.filehash.clone()));
        self.prune_recents();
    }

    fn prune_recents(&mut self) {
        let mut recents: Vec<(usize, i64)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.favorite && entry.recent)
            .map(|(index, entry)| (index, entry.last_used))
            .collect();
        if recents.len() <= MAX_RECENT_STICKERS {
            return;
        }
        recents.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let keep: std::collections::HashSet<usize> = recents
            .into_iter()
            .take(MAX_RECENT_STICKERS)
            .map(|(index, _)| index)
            .collect();
        let mut index = 0usize;
        self.entries.retain(|entry| {
            let current = index;
            index += 1;
            entry.favorite || !entry.recent || keep.contains(&current)
        });
    }

    pub fn entries(&self) -> Vec<StickerEntry> {
        let mut entries = self.entries.clone();
        entries.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.recent.cmp(&a.recent))
                .then_with(|| b.last_used.cmp(&a.last_used))
                .then_with(|| a.filehash.cmp(&b.filehash))
        });
        entries
    }

    pub fn favorites(&self) -> Vec<StickerEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.favorite)
            .cloned()
            .collect()
    }

    pub fn recents(&self) -> Vec<StickerEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.recent && !entry.favorite)
            .cloned()
            .collect()
    }

    pub fn record_sent(
        &mut self,
        filehash: impl Into<String>,
        path: PathBuf,
        timestamp: i64,
        width: Option<u32>,
        height: Option<u32>,
    ) -> bool {
        let filehash = filehash.into();
        if filehash.is_empty() || path.as_os_str().is_empty() {
            return false;
        }
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.filehash == filehash)
        {
            let changed = entry.path != path
                || !entry.recent
                || entry.last_used != timestamp
                || (entry.width.is_none() && width.is_some())
                || (entry.height.is_none() && height.is_some());
            entry.path = path;
            entry.recent = true;
            entry.last_used = timestamp;
            if entry.width.is_none() {
                entry.width = width;
            }
            if entry.height.is_none() {
                entry.height = height;
            }
            self.prune_recents();
            return changed;
        }
        self.entries.push(StickerEntry {
            filehash,
            path,
            favorite: false,
            recent: true,
            last_used: timestamp,
            width,
            height,
        });
        self.prune_recents();
        true
    }

    pub fn record_sent_file(
        &mut self,
        path: &Path,
        timestamp: i64,
        width: Option<u32>,
        height: Option<u32>,
    ) -> bool {
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let (width, height) = match (width, height) {
            (Some(w), Some(h)) => (Some(w), Some(h)),
            _ => webp_dimensions(&bytes).map_or((width, height), |(w, h)| (Some(w), Some(h))),
        };
        self.record_sent(sticker_filehash(&bytes), path.to_path_buf(), timestamp, width, height)
    }

    pub fn set_favorite(
        &mut self,
        filehash: &str,
        favorite: bool,
        timestamp: i64,
        path: Option<PathBuf>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> bool {
        if filehash.is_empty() {
            return false;
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.filehash == filehash)
        {
            let entry = &mut self.entries[index];
            let mut changed = entry.favorite != favorite;
            entry.favorite = favorite;
            if favorite && timestamp > entry.last_used {
                entry.last_used = timestamp;
                changed = true;
            }
            if let Some(path) = path.filter(|p| !p.as_os_str().is_empty())
                && entry.path != path
            {
                entry.path = path;
                changed = true;
            }
            if entry.width.is_none() && width.is_some() {
                entry.width = width;
                changed = true;
            }
            if entry.height.is_none() && height.is_some() {
                entry.height = height;
                changed = true;
            }
            if !entry.favorite && !entry.recent {
                self.entries.remove(index);
            }
            return changed;
        }
        if !favorite {
            return false;
        }
        self.entries.push(StickerEntry {
            filehash: filehash.to_owned(),
            path: path.unwrap_or_default(),
            favorite: true,
            recent: false,
            last_used: timestamp,
            width,
            height,
        });
        true
    }

    pub fn remove_recent(&mut self, filehash: &str, last_sent_ts: Option<i64>) -> bool {
        let Some(index) = self.entries.iter().position(|entry| {
            entry.filehash == filehash && entry.recent
        }) else {
            return false;
        };
        if let Some(cutoff) = last_sent_ts
            && self.entries[index].last_used > cutoff
        {
            return false;
        }
        self.entries[index].recent = false;
        if !self.entries[index].favorite {
            self.entries.remove(index);
        }
        true
    }

    pub fn import_webp(
        cache_dir: &Path,
        source: &Path,
        timestamp: i64,
    ) -> io::Result<StickerEntry> {
        let bytes = fs::read(source)?;
        if !is_webp(&bytes) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Stickers must be WebP images",
            ));
        }
        let dir = cache_dir.join(STICKERS_DIR);
        let dest = dir.join(format!("{}.webp", hex_digest(&bytes)));
        write_private(&dir, &dest, &bytes)?;
        let dimensions = webp_dimensions(&bytes);
        Ok(StickerEntry {
            filehash: sticker_filehash(&bytes),
            path: dest,
            favorite: true,
            recent: true,
            last_used: timestamp,
            width: dimensions.map(|d| d.0),
            height: dimensions.map(|d| d.1),
        })
    }

    pub fn attach_path(
        &mut self,
        filehash: &str,
        path: &Path,
        width: Option<u32>,
        height: Option<u32>,
    ) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.filehash == filehash)
        else {
            return false;
        };
        let mut changed = false;
        if !path.as_os_str().is_empty() && entry.path != path {
            entry.path = path.to_path_buf();
            changed = true;
        }
        if entry.width.is_none() && width.is_some() {
            entry.width = width;
            changed = true;
        }
        if entry.height.is_none() && height.is_some() {
            entry.height = height;
            changed = true;
        }
        changed
    }

    pub fn add_imported(&mut self, entry: StickerEntry) -> bool {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|existing| existing.filehash == entry.filehash)
        {
            existing.path = entry.path;
            existing.favorite = true;
            existing.recent = true;
            existing.last_used = entry.last_used;
            existing.width = entry.width.or(existing.width);
            existing.height = entry.height.or(existing.height);
        } else {
            self.entries.push(entry);
        }
        self.sanitize();
        true
    }
}

pub fn sticker_dimensions(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::test_dir::TestDir;

    fn webp_bytes() -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([20, 140, 90, 255]),
        ));
        image
            .write_to(&mut cursor, image::ImageFormat::WebP)
            .unwrap();
        cursor.into_inner()
    }

    #[test]
    fn base64_and_hashes_match_whatsapp_filehash_shape() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        let hash = sticker_filehash(b"hello");
        assert_eq!(hash.len(), 44);
        assert!(hash.ends_with('='));
        assert_eq!(hash, sticker_filehash(b"hello"));
    }

    #[test]
    fn catalog_round_trips_privately_and_merges_favorite_and_recent() {
        let dir = TestDir::new();
        let cache = dir.path().join("media");
        let mut catalog = StickerCatalog::default();
        let path = dir.path().join("a.webp");
        fs::write(&path, webp_bytes()).unwrap();
        assert!(catalog.record_sent_file(&path, 100, None, None));
        let filehash = sticker_filehash_of_path(&path).unwrap();
        let entry = catalog
            .entries
            .iter()
            .find(|entry| entry.filehash == filehash)
            .unwrap();
        assert!(entry.recent && !entry.favorite);
        assert_eq!((entry.width, entry.height), (Some(4), Some(4)));
        assert!(catalog.set_favorite(&filehash, true, 120, Some(path.clone()), None, None));
        assert!(!catalog.set_favorite(&filehash, true, 120, Some(path.clone()), None, None));
        catalog.save(&cache).unwrap();
        let mut catalog = StickerCatalog::load(&cache);
        assert_eq!(
            catalog
                .entries
                .iter()
                .find(|entry| entry.filehash == filehash)
                .map(|entry| (entry.favorite, entry.recent, entry.path.as_path())),
            Some((true, true, path.as_path()))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(StickerCatalog::file_path(&cache))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!catalog.set_favorite(&filehash, true, 120, Some(path.clone()), None, None));
        assert!(catalog.set_favorite(&filehash, false, 130, None, None, None));
        assert!(catalog.entries.iter().any(|entry| entry.filehash == filehash && !entry.favorite));
        assert!(!catalog.remove_recent(&filehash, Some(119)));
        assert!(catalog.entries.iter().any(|entry| entry.filehash == filehash));
        assert!(catalog.remove_recent(&filehash, Some(120)));
        assert!(!catalog.entries.iter().any(|entry| entry.filehash == filehash));
    }

    #[test]
    fn remove_recent_respects_cutoff_and_unconditional_removal() {
        let dir = TestDir::new();
        let mut catalog = StickerCatalog::default();
        let path = dir.path().join("s.webp");
        fs::write(&path, webp_bytes()).unwrap();
        let hash = sticker_filehash_of_path(&path).unwrap();
        catalog.record_sent(hash.clone(), path.clone(), 500, Some(512), Some(512));
        assert!(!catalog.remove_recent(&hash, Some(499)));
        assert!(catalog.entries.iter().any(|entry| entry.filehash == hash));
        assert!(catalog.remove_recent(&hash, Some(500)));
        assert!(catalog.entries.is_empty());

        catalog.record_sent(hash.clone(), path.clone(), 600, None, None);
        catalog.set_favorite(&hash, true, 600, Some(path), None, None);
        assert!(catalog.remove_recent(&hash, None));
        let entry = catalog.entries.iter().find(|entry| entry.filehash == hash).unwrap();
        assert!(entry.favorite && !entry.recent);
    }

    #[test]
    fn recents_are_capped_and_imported_stickers_are_private_webp() {
        let dir = TestDir::new();
        let cache = dir.path().join("cache");
        let mut catalog = StickerCatalog::default();
        for index in 0..(MAX_RECENT_STICKERS + 5) {
            catalog.record_sent(
                format!("hash-{index}"),
                dir.path().join(format!("{index}.webp")),
                index as i64,
                None,
                None,
            );
        }
        assert_eq!(
            catalog.entries.iter().filter(|entry| entry.recent).count(),
            MAX_RECENT_STICKERS
        );
        assert!(!catalog.entries.iter().any(|entry| entry.filehash == "hash-0"));
        assert!(catalog.entries.iter().any(|entry| entry.filehash == "hash-30"));

        let source = dir.path().join("import.webp");
        fs::write(&source, webp_bytes()).unwrap();
        let entry = StickerCatalog::import_webp(&cache, &source, 700).unwrap();
        assert!(entry.favorite && entry.recent);
        assert_eq!((entry.width, entry.height), (Some(4), Some(4)));
        assert!(entry.path.starts_with(cache.join(STICKERS_DIR)));
        assert!(entry.path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&entry.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(catalog.add_imported(entry.clone()));
        assert!(catalog.favorites().iter().any(|e| e.filehash == entry.filehash));

        let bad = dir.path().join("bad.webp");
        fs::write(&bad, b"not webp").unwrap();
        let error = StickerCatalog::import_webp(&cache, &bad, 700).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn corrupted_catalog_loads_empty() {
        let dir = TestDir::new();
        fs::write(StickerCatalog::file_path(dir.path()), b"{nope").unwrap();
        assert!(StickerCatalog::load(dir.path()).entries.is_empty());
    }
}
