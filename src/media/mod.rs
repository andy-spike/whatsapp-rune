#![forbid(unsafe_code)]

pub mod rune_backed;

pub use whatsapp_rune_backend::media::{
    DecodedAnimation, DecodedFrame, DecodedMedia, DecodedVideo, GIF_DEFAULT_DELAY_MS,
    GIF_MAX_DELAY_MS, GIF_MAX_DIM, GIF_MAX_FRAMES, GIF_MIN_DELAY_MS, MediaError,
    OutgoingMediaKind, Result, StickerCatalog, VIDEO_POSTER_DIR, VIDEO_PREVIEW_FPS,
    VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_FPS, VIDEO_PREVIEW_MAX_FRAMES,
    VIDEO_PREVIEW_MAX_SECS, VideoDecodeJob, VideoDecodeOutcome, VideoProbeInfo, VOIP_FRAME_MILLIS,
    VOIP_FRAME_SAMPLES, VOIP_SAMPLE_RATE, VoipAudioError, VoipAudioIo, VoipAudioOpener,
    VoipAudioSink, VoipAudioSource, WAVEFORM_BINS, base64_encode, compute_waveform,
    decode_gif_frames, decode_video_preview, extract_video_poster, infer_outgoing_kind, is_webp,
    normalize_gif_delay_ms, open_externally, probe_video, prune_cache, prune_cache_paths,
    save_temp_attachment, scaled_dimensions, spawn_video_decode, sticker_dimensions,
    sticker_filehash, sticker_filehash_of_path, touch, unavailable_voip_audio,
    video_poster_cache_path,
};
pub use whatsapp_rune_backend::media::core;
pub use whatsapp_rune_backend::media::{cache, stickers};

pub use rune_backed::audio::{AudioPlayback, PlaybackStatus};
pub use rune_backed::recorder::{
    RecordedVoiceNote, RecordingPhase, RecordingPreview, RecordingStatus, VoiceRecorder,
};
pub use rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
pub use rune_backed::voip_audio::{RuneVoipAudio, VoipAudioBridge};

pub use rune_backed::{audio, recorder, voip_audio};

pub mod video {
    pub use super::core::video_decode::*;
    pub use super::rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
}
