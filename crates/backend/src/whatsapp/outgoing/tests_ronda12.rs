use super::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use image::ImageDecoder;
use image::metadata::Orientation;
use std::io::Read;
use whatsapp_rust::wacore::upload::{
    UploadSource, encrypt_media_with_key_and_sidecar, encrypted_len,
};

const GPS_MARKER: &[u8] = b"GPS_SECRET_37.7749_-122.4194\0";

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

fn build_exif_app1(orientation: u16, gps_payload: &[u8]) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&[0, 0]);

    tiff.extend_from_slice(&0x8825u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&38u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    assert_eq!(tiff.len(), 38);
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x001Bu16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&(gps_payload.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&56u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    assert_eq!(tiff.len(), 56);
    tiff.extend_from_slice(gps_payload);

    let mut payload = Vec::with_capacity(6 + tiff.len());
    payload.extend_from_slice(b"Exif\0\0");
    payload.extend_from_slice(&tiff);

    let seg_len = (payload.len() + 2) as u16;
    let mut app1 = Vec::with_capacity(4 + payload.len());
    app1.extend_from_slice(&[0xff, 0xe1]);
    app1.extend_from_slice(&seg_len.to_be_bytes());
    app1.extend_from_slice(&payload);
    app1
}

fn write_exif_jpeg(path: &Path, image: &image::RgbImage, orientation: u16, gps_payload: &[u8]) {
    let mut base_jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut base_jpeg, 95);
    encoder.encode_image(image).unwrap();
    assert!(base_jpeg.starts_with(&[0xff, 0xd8]));

    let app1 = build_exif_app1(orientation, gps_payload);
    let mut out = Vec::with_capacity(base_jpeg.len() + app1.len());
    out.extend_from_slice(&base_jpeg[..2]);
    out.extend_from_slice(&app1);
    out.extend_from_slice(&base_jpeg[2..]);
    std::fs::write(path, out).unwrap();
}

fn split_top_red_bottom_blue(width: u32, height: u32) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |_x, y| {
        if y < height / 2 {
            image::Rgb([240, 20, 20])
        } else {
            image::Rgb([20, 20, 240])
        }
    })
}

fn read_source_from(source: &TempEncryptedSource, offset: u64) -> Vec<u8> {
    let mut reader = source.reader_from(offset).unwrap();
    let mut out = Vec::new();
    reader.read_to_end(&mut out).unwrap();
    out
}

#[test]
fn hd_and_standard_images_always_reencode_and_strip_exif_gps() {
    let dir = TestDir::new();
    let source = dir.path().join("exif_gps.jpg");
    let raw = split_top_red_bottom_blue(400, 200);
    write_exif_jpeg(&source, &raw, 1, GPS_MARKER);

    let input_bytes = std::fs::read(&source).unwrap();
    assert!(contains_subslice(&input_bytes, b"Exif\0\0"));
    assert!(contains_subslice(&input_bytes, GPS_MARKER));

    for hd in [true, false] {
        let processed = process_outgoing_image(&source, hd).unwrap();
        let encoded = processed.encoded.expect("must always re-encode");
        assert_eq!((processed.width, processed.height), (400, 200));
        assert!(encoded.starts_with(&[0xff, 0xd8]));
        assert!(!contains_subslice(&encoded, b"Exif\0\0"));
        assert!(!contains_subslice(&encoded, &[0xff, 0xe1]));
        assert!(!contains_subslice(&encoded, GPS_MARKER));
        assert!(!contains_subslice(&processed.thumbnail, b"Exif\0\0"));
        assert!(!contains_subslice(&processed.thumbnail, GPS_MARKER));
        let decoded = image::load_from_memory(&encoded).unwrap();
        assert_eq!(decoded.dimensions(), (400, 200));
    }
}

#[test]
fn decode_and_process_apply_exif_orientation_6_rotate_90() {
    let dir = TestDir::new();
    let source = dir.path().join("rotated.jpg");
    let raw = split_top_red_bottom_blue(400, 200);
    write_exif_jpeg(&source, &raw, 6, GPS_MARKER);

    let mut decoder = image::ImageReader::open(&source)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .into_decoder()
        .unwrap();
    assert_eq!(decoder.orientation().unwrap(), Orientation::Rotate90);

    assert_eq!(image_dimensions(&source), Some((200, 400)));
    let decoded = decode_image(&source).unwrap();
    assert_eq!(decoded.dimensions(), (200, 400));
    let rgb = decoded.to_rgb8();
    let left_px = rgb.get_pixel(25, 200);
    let right_px = rgb.get_pixel(175, 200);
    assert!(left_px[2] > left_px[0] + 100);
    assert!(right_px[0] > right_px[2] + 100);

    for hd in [true, false] {
        let processed = process_outgoing_image(&source, hd).unwrap();
        assert_eq!((processed.width, processed.height), (200, 400));
        let encoded = processed.encoded.expect("must re-encode oriented photo");
        assert!(!contains_subslice(&encoded, b"Exif\0\0"));
        assert!(!contains_subslice(&encoded, GPS_MARKER));
        let out_img = image::load_from_memory(&encoded).unwrap();
        assert_eq!(out_img.dimensions(), (200, 400));
    }
}

#[tokio::test]
async fn unreadable_image_is_rejected_without_raw_fallback() {
    let dir = TestDir::new();
    let bad = dir.path().join("corrupt.jpg");
    let mut payload = b"not a valid jpeg ".to_vec();
    payload.extend_from_slice(GPS_MARKER);
    std::fs::write(&bad, &payload).unwrap();

    assert!(process_outgoing_image(&bad, false).is_none());
    assert!(process_outgoing_image(&bad, true).is_none());

    let app_db = dir.path().join("app.db");
    let cache_dir = dir.path().join("cache");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), cache_dir);
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let staged = stage_attachment(
        &core,
        Attachment {
            chat: chat.clone(),
            path: bad.clone(),
            kind: OutgoingMediaKind::Image,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: true,
            gif_playback: false,
            video_note: false,
        },
    )
    .await;
    assert!(staged.is_none());
    assert!(store.list_messages(&chat, None, 20).unwrap().is_empty());
    assert!(!core.media_dir.exists() || std::fs::read_dir(&core.media_dir).unwrap().count() == 0);

    let mut saw_error = false;
    while let Some(event) = app.try_recv_event() {
        if let BackendEvent::Error {
            chat: Some(err_chat),
            message,
        } = event
            && err_chat == chat
            && message.contains("Couldn't process that image")
        {
            saw_error = true;
        }
    }
    assert!(saw_error);
}

#[test]
fn upload_timeout_scales_monotonically_with_file_size() {
    let sizes = [
        0u64,
        1_024,
        8 * 1024 * 1024,
        50 * 1024 * 1024,
        250 * 1024 * 1024,
        1024 * 1024 * 1024,
        2 * 1024 * 1024 * 1024,
    ];
    let timeouts: Vec<Duration> = sizes.iter().map(|&size| upload_timeout_for(size)).collect();
    assert_eq!(timeouts[0], Duration::from_secs(180));
    assert_eq!(timeouts[1], Duration::from_secs(180));
    assert_eq!(timeouts[2], Duration::from_secs(180));
    assert_eq!(timeouts[4], Duration::from_secs(2_000));
    assert_eq!(timeouts[5], Duration::from_secs(7_200));
    assert_eq!(timeouts[6], Duration::from_secs(7_200));
    for pair in timeouts.windows(2) {
        assert!(pair[0] <= pair[1]);
    }
    assert!(timeouts.iter().all(|&t| t <= MAX_UPLOAD_TIMEOUT));
}

#[test]
fn temp_encrypted_source_encrypts_reads_offsets_and_unlinks_on_drop() {
    let dir = TestDir::new();
    let cache_dir = dir.path().join("cache");
    let source_path = dir.path().join("sample.mp4");
    let plaintext: Vec<u8> = (0..(200 * 1024)).map(|i| (i * 37 + 13) as u8).collect();
    std::fs::write(&source_path, &plaintext).unwrap();

    let (source, info) = encrypt_to_temp_file(&cache_dir, &source_path, MediaType::Video).unwrap();
    let temp_path = source.path().to_path_buf();
    assert!(temp_path.exists());
    assert!(
        temp_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("tmp-upload-"))
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&temp_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    assert_eq!(info.file_length, plaintext.len() as u64);
    assert_eq!(source.len(), encrypted_len(plaintext.len()) as u64);
    assert!(info.streaming_sidecar.is_some());

    let expected = encrypt_media_with_key_and_sidecar(
        &plaintext,
        MediaType::Video,
        Some(&info.media_key),
        None,
    )
    .unwrap();
    assert_eq!(info.file_sha256, expected.file_sha256);
    assert_eq!(info.file_enc_sha256, expected.file_enc_sha256);
    assert_eq!(info.streaming_sidecar, expected.streaming_sidecar);

    let full = read_source_from(&source, 0);
    assert_eq!(full, expected.data_to_upload);

    for offset in [
        1u64,
        137,
        65_536,
        source.len() - 10,
        source.len(),
        source.len() + 100,
    ] {
        let clamped = (offset as usize).min(full.len());
        assert_eq!(read_source_from(&source, offset), full[clamped..]);
    }

    drop(source);
    assert!(!temp_path.exists());
}

#[test]
fn temp_encrypted_source_leaves_no_temp_file_for_missing_input() {
    let dir = TestDir::new();
    let cache_dir = dir.path().join("cache");
    let missing = dir.path().join("missing.mp4");
    assert!(encrypt_to_temp_file(&cache_dir, &missing, MediaType::Video).is_err());
    if cache_dir.exists() {
        let leftovers: Vec<_> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(leftovers.is_empty());
    }
}
