use super::*;

pub fn mime_for(path: &Path, kind: OutgoingMediaKind) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "3gp" => "video/3gpp",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogg" | "opus" => "audio/ogg; codecs=opus",
        "amr" => "audio/amr",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => match kind {
            OutgoingMediaKind::Image => "image/jpeg",
            OutgoingMediaKind::Video => "video/mp4",
            OutgoingMediaKind::Audio => "audio/ogg; codecs=opus",
            OutgoingMediaKind::Sticker => "image/webp",
            OutgoingMediaKind::Document => "application/octet-stream",
        },
    }
}
pub const THUMBNAIL_MAX_SIDE: u32 = 320;
pub const STANDARD_IMAGE_MAX_SIDE: u32 = 1600;
pub const HD_IMAGE_MAX_SIDE: u32 = 4096;
pub const THUMBNAIL_JPEG_QUALITY: u8 = 78;
pub const STANDARD_JPEG_QUALITY: u8 = 84;
pub const HD_JPEG_QUALITY: u8 = 90;
pub struct OutgoingImage {
    pub width: u32,
    pub height: u32,
    pub thumbnail: Vec<u8>,
    pub encoded: Option<Vec<u8>>,
}
pub fn decode_image(path: &Path) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    use image::metadata::Orientation;
    let mut decoder = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}
pub fn fit_within(image: &image::DynamicImage, max_side: u32) -> image::DynamicImage {
    let (w, h) = (image.width(), image.height());
    let longest = w.max(h);
    if longest <= max_side || longest == 0 {
        return image.clone();
    }
    let scale = max_side as f32 / longest as f32;
    let new_w = ((w as f32 * scale).round() as u32).max(1);
    let new_h = ((h as f32 * scale).round() as u32).max(1);
    image.resize_exact(new_w, new_h, image::imageops::FilterType::Triangle)
}
pub fn encode_jpeg(image: &image::DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = image.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(&rgb).ok()?;
    Some(out)
}
pub fn encode_jpeg_thumbnail(image: &image::DynamicImage, max_side: u32) -> Option<Vec<u8>> {
    let resized = fit_within(image, max_side);
    encode_jpeg(&resized, THUMBNAIL_JPEG_QUALITY)
}
pub fn generate_jpeg_thumbnail(path: &Path, max_side: u32) -> Option<Vec<u8>> {
    let decoded = decode_image(path)?;
    encode_jpeg_thumbnail(&decoded, max_side)
}
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    use image::ImageDecoder;
    use image::metadata::Orientation;
    let mut decoder = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = decoder.dimensions();
    let turned = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    (w > 0 && h > 0).then_some(if turned { (h, w) } else { (w, h) })
}
pub fn process_outgoing_image(path: &Path, hd: bool) -> Option<OutgoingImage> {
    let decoded = decode_image(path)?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 {
        return None;
    }
    let thumbnail = encode_jpeg_thumbnail(&decoded, THUMBNAIL_MAX_SIDE)?;
    let max_side = if hd {
        HD_IMAGE_MAX_SIDE
    } else {
        STANDARD_IMAGE_MAX_SIDE
    };
    let resized = fit_within(&decoded, max_side);
    let quality = if hd {
        HD_JPEG_QUALITY
    } else {
        STANDARD_JPEG_QUALITY
    };
    let encoded = encode_jpeg(&resized, quality)?;
    let (out_w, out_h) = resized.dimensions();
    Some(OutgoingImage {
        width: out_w,
        height: out_h,
        thumbnail,
        encoded: Some(encoded),
    })
}
pub const GROUP_AVATAR_MAX_SIDE: u32 = 640;
pub const GROUP_AVATAR_JPEG_QUALITY: u8 = 85;
pub fn encode_group_avatar(path: &Path) -> Option<Vec<u8>> {
    let decoded = decode_image(path)?;
    let resized = fit_within(&decoded, GROUP_AVATAR_MAX_SIDE);
    encode_jpeg(&resized, GROUP_AVATAR_JPEG_QUALITY)
}
pub(crate) struct TempStrippedVideo {
    path: PathBuf,
    armed: bool,
}

impl TempStrippedVideo {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempStrippedVideo {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn allocate_private_strip_path(cache_dir: &Path, ext: &str) -> Result<TempStrippedVideo, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    crate::domain::platform_fs::create_private_dir(cache_dir)
        .map_err(|error| format!("could not create cache directory: {error}"))?;
    let safe_ext = if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        ext.to_ascii_lowercase()
    } else {
        "mp4".to_owned()
    };
    for _ in 0..16 {
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = cache_dir.join(format!("tmp-strip-{}-{seq}.{safe_ext}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(_) => {
                return Ok(TempStrippedVideo { path, armed: true });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("could not create temporary file: {error}")),
        }
    }
    Err("could not allocate temporary video path".to_owned())
}

pub(crate) async fn strip_video_to_path(src: &Path, dst: &Path) -> Result<(), String> {
    let src = src.to_path_buf();
    let dst = dst.to_path_buf();
    tokio::task::spawn_blocking(move || crate::media::strip_video_metadata(&src, &dst))
        .await
        .map_err(|error| format!("video metadata strip task failed: {error}"))?
}

pub(crate) async fn strip_video_to_private_temp(
    cache_dir: &Path,
    src: &Path,
    ext: &str,
) -> Result<TempStrippedVideo, String> {
    let dir_owned = cache_dir.to_path_buf();
    let src_owned = src.to_path_buf();
    let ext_owned = ext.to_owned();
    tokio::task::spawn_blocking(move || {
        let guard = allocate_private_strip_path(&dir_owned, &ext_owned)?;
        crate::media::strip_video_metadata(&src_owned, guard.path())?;
        Ok(guard)
    })
    .await
    .map_err(|error| format!("video strip task failed: {error}"))?
}

pub(crate) struct PreparedGifVideo {
    pub dimensions: Option<(u32, u32)>,
    pub duration_secs: Option<u32>,
    pub thumbnail: Option<Vec<u8>>,
}

pub(crate) async fn transcode_gif_and_inspect(
    cache_dir: &Path,
    src: &Path,
    dst: &Path,
    want_thumbnail: bool,
) -> Result<PreparedGifVideo, String> {
    let cache_dir = cache_dir.to_path_buf();
    let src = src.to_path_buf();
    let dst = dst.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::media::transcode_gif_to_mp4(&src, &dst)?;
        let probe = crate::media::probe_video(&dst);
        let dimensions = probe
            .as_ref()
            .filter(|info| info.width > 0 && info.height > 0)
            .map(|info| (info.width, info.height));
        let duration_secs = probe
            .as_ref()
            .filter(|info| info.duration_secs.is_finite() && info.duration_secs > 0.0)
            .map(|info| info.duration_secs.round().max(1.0) as u32);
        let thumbnail = want_thumbnail.then(|| {
            crate::whatsapp::actions::extract_video_thumbnail_bytes(&cache_dir, &dst)
        }).flatten();
        Ok(PreparedGifVideo {
            dimensions,
            duration_secs,
            thumbnail,
        })
    })
    .await
    .map_err(|error| format!("gif transcode task failed: {error}"))?
}

pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(i..i + 2)?.try_into().ok()?,
        )))
    };
    let le16 = |i: usize| {
        Some(u32::from(u16::from_le_bytes(
            bytes.get(i..i + 2)?.try_into().ok()?,
        )))
    };
    let be32 = |i: usize| Some(u32::from_be_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if bytes.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return Some((be16(at + 7)?, be16(at + 5)?));
        }
        at += 2 + be16(at + 2)? as usize;
    }
}
