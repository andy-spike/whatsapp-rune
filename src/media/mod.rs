//! Desktop media runtime: voice-note playback and recording, and the on-disk media cache.
//!
//! # Recording formats
//!
//! Rune has no OGG/Opus **encoder** (`RecordFormat` is only `Aac` or `Wav`), so recorded voice
//! notes are AAC (`.m4a`) on macOS and 16 kHz mono 16-bit WAV elsewhere. WhatsApp's own voice
//! notes are OGG/Opus: the transport must transcode, or recipients may be unable to play them.
//! Playback decodes OGG/Opus, M4A/AAC, MP3, WAV and FLAC.

#![forbid(unsafe_code)]

pub mod audio;
pub mod cache;
pub mod recorder;

pub use audio::{AudioPlayback, PlaybackStatus};
pub use cache::{
    WAVEFORM_BINS, compute_waveform, infer_outgoing_kind, open_externally, prune_cache,
    save_temp_attachment, touch,
};
pub use recorder::{RecordedVoiceNote, RecordingPhase, RecordingStatus, VoiceRecorder};

/// Messages never contain message text; they may contain local file paths.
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
    #[error("refusing to open a file that could run as a program")]
    UnsafeToOpen,
}

pub type Result<T> = std::result::Result<T, MediaError>;

#[cfg(test)]
pub(crate) mod test_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh directory under the system temp dir, removed on drop.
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
