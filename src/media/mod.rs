#![forbid(unsafe_code)]

pub mod rune_backed;

pub use whatsapp_rune_backend::media::core;
pub use whatsapp_rune_backend::media::{
    DecodedAnimation, DecodedFrame, DecodedMedia, DecodedVideo, FfmpegVoipVideo, GIF_DEFAULT_DELAY_MS,
    GROUP_MAX_DECODERS, GROUP_PEER_HEIGHT, GROUP_PEER_WIDTH, GROUP_PEER_STALE, GroupPeerVideo,
    PeerVideoSlotSnapshot,
    GIF_MAX_DELAY_MS, GIF_MAX_DIM, GIF_MAX_FRAMES, GIF_MIN_DELAY_MS, LatestFrameSlot, MediaError,
    OutgoingMediaKind, PHOTO_FPS, PHOTO_HEIGHT, PHOTO_WIDTH, PhotoCamera, PhotoCameraError,
    PhotoSource, Result, StickerCatalog, VIDEO_POSTER_DIR, VIDEO_PREVIEW_FPS,
    photo_capture_args, photo_source_for_choice,
    VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_FPS, VIDEO_PREVIEW_MAX_FRAMES, VIDEO_PREVIEW_MAX_SECS,
    PortalResponseCode, PortalValue, SCREEN_FFMPEG_MISSING_MESSAGE, SCREEN_FFMPEG_X264_MESSAGE,
    SCREEN_HEIGHT, SCREEN_MISSING_MESSAGE, SCREEN_WIDTH, ScreenShareCancellation,
    ScreenShareError, ScreenShareProvider, ScreenSource, ScreenSourceLease, VOIP_FRAME_MILLIS,
    VOIP_FRAME_SAMPLES, VOIP_SAMPLE_RATE, VideoDecodeJob, VideoDecodeOutcome, VideoProbeInfo,
    VoipAudioError, VoipAudioIo, VoipAudioOpener, VoipAudioSink, VoipAudioSource, VoipVideoError,
    VoipVideoIo, VoipVideoOpener, VoipVideoRequest, VoipVideoSink, VoipVideoSource,
    WAVEFORM_BINS, base64_encode, compute_waveform, decode_gif_frames, decode_video_preview,
    flip_rgba_horizontal,
    extract_video_poster, infer_outgoing_kind, is_webp, normalize_gif_delay_ms, open_externally,
    portal_first_stream_node, portal_request_path, portal_response_code, portal_response_error,
    portal_session_handle, probe_video, prune_cache, prune_cache_paths, save_temp_attachment,
    scaled_dimensions, spawn_video_decode, sticker_dimensions, sticker_filehash,
    sticker_filehash_of_path, touch, unavailable_screen_share, unavailable_voip_audio,
    unavailable_voip_video, video_poster_cache_path,
};
pub use whatsapp_rune_backend::media::{cache, stickers};

pub use rune_backed::audio::{AudioPlayback, PlaybackStatus};
pub use rune_backed::recorder::{
    RecordedVoiceNote, RecordingPhase, RecordingPreview, RecordingStatus, VoiceRecorder,
};
pub use rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
pub use rune_backed::voip_audio::{RuneVoipAudio, VoipAudioBridge};
pub use rune_backed::voip_video::CallVideoDisplay;

pub use rune_backed::{audio, recorder, voip_audio, voip_video};

pub mod video {
    pub use super::core::video_decode::*;
    pub use super::rune_backed::video::{VideoAdvance, VideoPlayback, VideoPlaybackStatus};
}
