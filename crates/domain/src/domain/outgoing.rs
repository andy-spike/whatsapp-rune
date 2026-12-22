use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutgoingMediaKind {
    Image,
    Video,
    Audio,
    Document,
    Sticker,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumItem {
    pub path: std::path::PathBuf,
    pub kind: OutgoingMediaKind,
    pub caption: Option<String>,
    pub hd: bool,
    pub gif_playback: bool,
}
