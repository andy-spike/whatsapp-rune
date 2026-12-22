#![forbid(unsafe_code)]

pub mod core;
mod error;
pub mod photo_camera;
pub mod voip_audio;
pub mod voip_video;

pub use error::{MediaError, Result};

pub use crate::domain::{OutgoingMediaKind, infer_outgoing_kind};
pub use photo_camera::{
    PHOTO_FPS, PHOTO_HEIGHT, PHOTO_WIDTH, PhotoCamera, PhotoCameraError, PhotoSource,
    photo_capture_args, photo_source_for_choice,
};

#[cfg(test)]
mod photo_camera_tests;
pub use core::cache::{
    open_externally, prune_cache, prune_cache_paths, save_temp_attachment, touch,
};
pub use core::stickers::{
    StickerCatalog, base64_encode, is_webp, sticker_dimensions, sticker_filehash,
    sticker_filehash_of_path,
};
pub use core::video_decode::{
    DecodedAnimation, DecodedFrame, DecodedMedia, DecodedVideo, GIF_DEFAULT_DELAY_MS,
    GIF_MAX_DELAY_MS, GIF_MAX_DIM, GIF_MAX_FRAMES, GIF_MIN_DELAY_MS, VIDEO_POSTER_DIR,
    VIDEO_PREVIEW_FPS, VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_FPS, VIDEO_PREVIEW_MAX_FRAMES,
    VIDEO_PREVIEW_MAX_SECS, VideoDecodeJob, VideoDecodeOutcome, VideoProbeInfo, decode_gif_frames,
    decode_video_preview, extract_video_poster, normalize_gif_delay_ms, probe_video,
    scaled_dimensions, spawn_video_decode, video_poster_cache_path,
};
pub use core::waveform::{WAVEFORM_BINS, compute_waveform};
pub use voip_audio::{
    VOIP_FRAME_MILLIS, VOIP_FRAME_SAMPLES, VOIP_SAMPLE_RATE, VoipAudioError, VoipAudioIo,
    VoipAudioOpener, VoipAudioSink, VoipAudioSource, unavailable_voip_audio,
};
pub use voip_video::{
    AuFlow, AuFlowAction, AuQueue, AuSplitter, DecoderSession, ENCODE_FPS, ENCODE_HEIGHT,
    ENCODE_WIDTH, EncoderSession, EncoderSource, FfmpegVoipVideo, KeyframeRequesterSlot,
    LatestFrameSlot, PEER_VIDEO_HEIGHT, PEER_VIDEO_WIDTH, PREVIEW_VIDEO_HEIGHT,
    PREVIEW_VIDEO_WIDTH, VideoRgbaFrame, VoipVideoError, VoipVideoIo, VoipVideoOpener,
    VoipVideoRequest, VoipVideoSink, VoipVideoSource, flip_rgba_horizontal, step_au_flow,
    unavailable_voip_video,
};

pub use core::cache;
pub use core::stickers;

#[cfg(test)]
pub(crate) mod test_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    pub struct TestDir(PathBuf);

    impl TestDir {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "whatsapp-rune-media-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
