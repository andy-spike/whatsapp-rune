#![forbid(unsafe_code)]

pub mod audio;
pub mod cache;
pub(crate) mod ogg;
pub mod recorder;
pub mod stickers;
pub mod video;
pub mod voip_audio;

pub use audio::{AudioPlayback, PlaybackStatus};
pub use cache::{
    WAVEFORM_BINS, compute_waveform, infer_outgoing_kind, open_externally, prune_cache,
    prune_cache_paths, save_temp_attachment, touch,
};
pub use recorder::{
    RecordedVoiceNote, RecordingPhase, RecordingPreview, RecordingStatus, VoiceRecorder,
};
pub use stickers::{
    StickerCatalog, base64_encode, is_webp, sticker_dimensions, sticker_filehash,
    sticker_filehash_of_path,
};
pub use video::{
    DecodedAnimation, DecodedFrame, DecodedMedia, DecodedVideo, GIF_DEFAULT_DELAY_MS,
    GIF_MAX_DELAY_MS, GIF_MAX_DIM, GIF_MAX_FRAMES, GIF_MIN_DELAY_MS, VIDEO_POSTER_DIR,
    VIDEO_PREVIEW_FPS, VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_FPS, VIDEO_PREVIEW_MAX_FRAMES,
    VIDEO_PREVIEW_MAX_SECS, VideoAdvance, VideoDecodeJob, VideoDecodeOutcome, VideoPlayback,
    VideoPlaybackStatus, VideoProbeInfo, decode_gif_frames, decode_video_preview,
    extract_video_poster, normalize_gif_delay_ms, probe_video, scaled_dimensions,
    spawn_video_decode, video_poster_cache_path,
};
pub use voip_audio::{
    VOIP_FRAME_MILLIS, VOIP_FRAME_SAMPLES, VOIP_SAMPLE_RATE, VoipAudioBridge, VoipAudioError,
    VoipAudioSink, VoipAudioSource,
};

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Decode(#[from] rune::AudioClipError),
    #[error(transparent)]
    Output(#[from] rune::AudioOutputError),
    #[error("couldn't record: {0}")]
    Record(String),
    #[error("already recording")]
    AlreadyRecording,
    #[error("not recording")]
    NotRecording,
    #[error("recording is too short")]
    TooShort,
    #[error("couldn't encode audio: {0}")]
    Encode(String),
    #[error("couldn't decode video: {0}")]
    Video(String),
    #[error("{0} is not available")]
    VideoTool(String),
    #[error("this file type could run as a program, so its folder was opened instead")]
    UnsafeToOpen,
}

pub type Result<T> = std::result::Result<T, MediaError>;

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
