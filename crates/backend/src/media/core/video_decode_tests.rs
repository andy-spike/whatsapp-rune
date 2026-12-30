use super::*;
use crate::media::test_dir::TestDir;

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn synthesize_tagged_mp4(path: &Path) -> bool {
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=16000:cl=mono",
            "-t",
            "1",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-metadata",
            "location=+40.6892-074.0445/",
            "-metadata",
            "title=SecretHome",
            "-metadata:s:v:0",
            "comment=PrivatePhone",
            "-y",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && path.is_file()
}

fn ffprobe_dump(path: &Path) -> String {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .expect("ffprobe dump");
    assert!(output.status.success(), "ffprobe failed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn remove_video_posters_for_cleans_source_posters_after_source_deletion() {
    let dir = TestDir::new();
    let cache = dir.path().join("cache");
    let posters = cache.join(VIDEO_POSTER_DIR);
    let source_a = dir.path().join("a.mp4");
    let source_b = dir.path().join("b.mp4");
    assert_eq!(remove_video_posters_for(&cache, &source_a), 0);

    fs::write(&source_a, b"video-a").unwrap();
    fs::write(&source_b, b"video-b").unwrap();
    fs::create_dir_all(&posters).unwrap();
    let poster_a1 = video_poster_cache_path(&cache, &source_a);
    fs::write(&source_a, b"video-a-updated-contents").unwrap();
    let poster_a2 = video_poster_cache_path(&cache, &source_a);
    assert_ne!(poster_a1, poster_a2);
    let poster_b = video_poster_cache_path(&cache, &source_b);
    let prefix_a = video_poster_path_prefix(&source_a);
    assert_eq!(prefix_a.len(), 32);
    assert!(
        poster_a1
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(&format!("{prefix_a}-"))
    );
    let non_jpg = posters.join(format!("{prefix_a}-0123456789abcdef.png"));
    let subdir = posters.join(format!("{prefix_a}-fedcba9876543210.jpg"));
    fs::write(&poster_a1, b"jpg1").unwrap();
    fs::write(&poster_a2, b"jpg2").unwrap();
    fs::write(&poster_b, b"jpgb").unwrap();
    fs::write(&non_jpg, b"png").unwrap();
    fs::create_dir_all(&subdir).unwrap();

    fs::remove_file(&source_a).unwrap();
    assert!(!source_a.exists());
    assert_eq!(remove_video_posters_for(&cache, &source_a), 2);
    assert!(!poster_a1.exists());
    assert!(!poster_a2.exists());
    assert!(poster_b.exists());
    assert!(non_jpg.exists());
    assert!(subdir.exists());
    assert_eq!(remove_video_posters_for(&cache, &source_a), 0);
}

#[test]
fn strip_video_metadata_removes_gps_and_tags_and_sets_private_mode() {
    let dir = TestDir::new();
    let src = dir.path().join("tagged.mp4");
    let dst = dir.path().join("nested").join("stripped.mp4");
    let poster = dir.path().join("poster.jpg");
    if !synthesize_tagged_mp4(&src) {
        return;
    }
    let src_dump = ffprobe_dump(&src);
    let src_bytes = fs::read(&src).expect("read src");
    assert!(src_dump.contains("SecretHome") || bytes_contain(&src_bytes, b"SecretHome"));

    strip_video_metadata(&src, &dst).expect("strip metadata");
    assert!(dst.is_file());
    let probe = probe_video(&dst).expect("probe stripped video");
    assert_eq!((probe.width, probe.height), (64, 64));
    assert!(probe.has_audio);
    let extracted = extract_video_poster(&dst, &poster, 64).expect("poster from stripped video");
    assert!(fs::metadata(extracted).unwrap().len() > 0);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&dst).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let dst_dump = ffprobe_dump(&dst);
    let dst_bytes = fs::read(&dst).expect("read dst");
    for secret in ["40.6892", "074.0445", "SecretHome", "PrivatePhone"] {
        assert!(!dst_dump.contains(secret), "ffprobe leaked {secret}");
        assert!(
            !bytes_contain(&dst_bytes, secret.as_bytes()),
            "raw bytes leaked {secret}"
        );
    }
}

#[test]
fn strip_video_metadata_fails_closed_for_corrupt_and_missing_inputs() {
    let dir = TestDir::new();
    let corrupt = dir.path().join("corrupt.mp4");
    let missing = dir.path().join("missing.mp4");
    let out_dir = dir.path().join("out");
    let dst = out_dir.join("clean.mp4");
    fs::write(&corrupt, b"not a valid video file at all").unwrap();

    assert!(strip_video_metadata(&corrupt, &dst).is_err());
    assert!(!dst.exists());
    let leftovers: Vec<_> = fs::read_dir(&out_dir)
        .map(|entries| entries.flatten().collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "leftover files: {leftovers:?}");

    assert!(strip_video_metadata(&missing, &dst).is_err());
    assert!(!dst.exists());
}

fn synthesize_animated_gif(path: &Path) -> bool {
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=63x47:rate=10:duration=0.6",
            "-y",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && path.is_file()
}

fn ffprobe_video_stream(path: &Path) -> Option<serde_json::Value> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-count_frames",
            "-print_format",
            "json",
            "-show_streams",
            "-i",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

#[test]
fn transcode_gif_to_mp4_produces_private_multiframe_h264_and_handles_odd_dims() {
    let dir = TestDir::new();
    let src = dir.path().join("anim.gif");
    let dst = dir.path().join("nested").join("anim.mp4");
    if !synthesize_animated_gif(&src) {
        return;
    }
    let result = transcode_gif_to_mp4(&src, &dst);
    let Ok(()) = result else {
        let err = result.unwrap_err();
        if err.contains("libx264") || err.contains("Unknown encoder") {
            return;
        }
        panic!("unexpected transcode error: {err}");
    };
    assert!(dst.is_file());
    let probe = probe_video(&dst).expect("probe transcoded gif");
    assert_eq!((probe.width, probe.height), (62, 46));
    assert!(!probe.has_audio);

    let streams = ffprobe_video_stream(&dst).expect("ffprobe stream");
    let video = streams["streams"]
        .as_array()
        .and_then(|arr| arr.iter().find(|s| s["codec_type"] == "video"))
        .expect("video stream");
    assert_eq!(video["codec_name"].as_str(), Some("h264"));
    assert_eq!(video["pix_fmt"].as_str(), Some("yuv420p"));
    let frames: u64 = video["nb_read_frames"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    assert!(frames >= 2, "expected multiple frames, got {frames}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&dst).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn transcode_gif_to_mp4_fails_closed_for_corrupt_and_missing_inputs() {
    let dir = TestDir::new();
    let corrupt = dir.path().join("corrupt.gif");
    let missing = dir.path().join("missing.gif");
    let out_dir = dir.path().join("out");
    let dst = out_dir.join("anim.mp4");
    fs::write(&corrupt, b"not a gif").unwrap();

    assert!(transcode_gif_to_mp4(&corrupt, &dst).is_err());
    assert!(!dst.exists());
    let leftovers: Vec<_> = fs::read_dir(&out_dir)
        .map(|entries| entries.flatten().collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "leftover files: {leftovers:?}");

    assert!(transcode_gif_to_mp4(&missing, &dst).is_err());
    assert!(!dst.exists());
}

#[test]
fn video_prep_user_error_maps_missing_ffmpeg_clearly() {
    assert_eq!(
        video_prep_user_error("ffmpeg is required to send videos"),
        "ffmpeg is required to send videos"
    );
    assert_eq!(
        video_prep_user_error("ffmpeg is required to send animated GIFs"),
        "ffmpeg is required to send animated GIFs"
    );
    assert_eq!(
        video_prep_user_error("required tool missing: ffmpeg"),
        "ffmpeg is required to send videos"
    );
    assert_eq!(
        video_prep_user_error("could not strip video metadata: invalid data"),
        "Couldn't prepare the video for sending."
    );
}

fn inject_jpeg_comment(jpeg: &[u8], comment: &[u8]) -> Vec<u8> {
    assert!(jpeg.len() >= 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);
    let seg_len = (comment.len() + 2) as u16;
    let mut out = Vec::with_capacity(jpeg.len() + comment.len() + 4);
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(&[0xFF, 0xFE]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(comment);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn synthesize_mp4_with_attached_pic(src: &Path, cover: &Path) -> bool {
    let raw_cover = cover.with_extension("raw.jpg");
    let cover_ok = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=32x32:d=1",
            "-frames:v",
            "1",
            "-y",
        ])
        .arg(&raw_cover)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
        && raw_cover.is_file();
    if !cover_ok {
        return false;
    }
    let Ok(jpeg) = fs::read(&raw_cover) else {
        return false;
    };
    if fs::write(cover, inject_jpeg_comment(&jpeg, b"CoverSecret")).is_err() {
        return false;
    }
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=16000:cl=mono",
            "-i",
        ])
        .arg(cover)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:v",
            "-t",
            "1",
            "-shortest",
            "-c:v:0",
            "mpeg4",
            "-c:a",
            "aac",
            "-c:v:1",
            "copy",
            "-disposition:v:1",
            "attached_pic",
            "-metadata:s:v:1",
            "comment=CoverTag",
            "-y",
        ])
        .arg(src)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && src.is_file()
}

#[test]
fn strip_video_metadata_drops_attached_pic_cover_art_with_metadata() {
    let dir = TestDir::new();
    let cover = dir.path().join("cover.jpg");
    let src = dir.path().join("with_cover.mp4");
    let dst = dir.path().join("stripped.mp4");
    if !synthesize_mp4_with_attached_pic(&src, &cover) {
        return;
    }
    let src_dump = ffprobe_dump(&src);
    let src_bytes = fs::read(&src).expect("read src");
    assert!(src_dump.contains("\"attached_pic\": 1"));
    assert!(bytes_contain(&src_bytes, b"CoverSecret"));

    strip_video_metadata(&src, &dst).expect("strip metadata");
    let probe = probe_video(&dst).expect("probe stripped video");
    assert_eq!((probe.width, probe.height), (64, 64));
    assert!(probe.has_audio);

    let dst_dump = ffprobe_dump(&dst);
    let dst_json: serde_json::Value = serde_json::from_str(&dst_dump).expect("parse ffprobe json");
    let video_streams: Vec<_> = dst_json["streams"]
        .as_array()
        .expect("streams array")
        .iter()
        .filter(|s| s["codec_type"] == "video")
        .collect();
    assert_eq!(video_streams.len(), 1);
    assert_eq!(video_streams[0]["disposition"]["attached_pic"], 0);
    assert!(!dst_dump.contains("CoverTag"));
    let dst_bytes = fs::read(&dst).expect("read dst");
    assert!(!bytes_contain(&dst_bytes, b"CoverSecret"));
}
