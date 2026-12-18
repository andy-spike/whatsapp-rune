#![forbid(unsafe_code)]

pub mod core;
pub mod rune_backed;

mod error;

pub use error::{MediaError, Result};

pub use crate::domain::{OutgoingMediaKind, infer_outgoing_kind};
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
pub use rune_backed::audio::{AudioPlayback, PlaybackStatus};
pub use rune_backed::recorder::{
    RecordedVoiceNote, RecordingPhase, RecordingPreview, RecordingStatus, VoiceRecorder,
};
pub use rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
pub use rune_backed::voip_audio::{
    VOIP_FRAME_MILLIS, VOIP_FRAME_SAMPLES, VOIP_SAMPLE_RATE, VoipAudioBridge, VoipAudioError,
    VoipAudioSink, VoipAudioSource,
};

pub use core::cache;
pub use core::stickers;
pub use rune_backed::{audio, recorder, voip_audio};

pub mod video {
    pub use super::core::video_decode::*;
    pub use super::rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
}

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
