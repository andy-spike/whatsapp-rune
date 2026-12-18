use std::sync::Arc;

use whatsapp_rust::async_channel::{Receiver, Sender};
use whatsapp_rust::voip::audio::{AudioSink, AudioSource, WA_FRAME_SAMPLES, WA_SAMPLE_RATE};

pub const VOIP_SAMPLE_RATE: u32 = WA_SAMPLE_RATE;
pub const VOIP_FRAME_SAMPLES: usize = WA_FRAME_SAMPLES;
pub const VOIP_FRAME_MILLIS: u64 = 60;

#[derive(Clone)]
pub struct VoipAudioSource {
    frames: Receiver<Vec<i16>>,
}

impl VoipAudioSource {
    pub fn new(frames: Receiver<Vec<i16>>) -> Self {
        Self { frames }
    }
}

impl AudioSource for VoipAudioSource {
    fn frames(&self) -> Receiver<Vec<i16>> {
        self.frames.clone()
    }
}

#[derive(Clone)]
pub struct VoipAudioSink {
    playout: Sender<Vec<i16>>,
}

impl VoipAudioSink {
    pub fn new(playout: Sender<Vec<i16>>) -> Self {
        Self { playout }
    }
}

impl AudioSink for VoipAudioSink {
    fn playout(&self) -> Sender<Vec<i16>> {
        self.playout.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct VoipAudioError(String);

impl VoipAudioError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

pub trait VoipAudioIo: Send + Sync {
    fn source(&self) -> VoipAudioSource;
    fn sink(&self) -> VoipAudioSink;
    fn set_mic_muted(&self, muted: bool);
    fn mic_muted(&self) -> bool;
    fn set_speaker_muted(&self, muted: bool);
    fn speaker_muted(&self) -> bool;
    fn stop(&self);
}

pub trait VoipAudioOpener: Send + Sync {
    fn open(&self) -> Result<Box<dyn VoipAudioIo>, VoipAudioError>;
}

struct UnavailableVoipAudio;

impl VoipAudioOpener for UnavailableVoipAudio {
    fn open(&self) -> Result<Box<dyn VoipAudioIo>, VoipAudioError> {
        Err(VoipAudioError::new("call audio is unavailable"))
    }
}

pub fn unavailable_voip_audio() -> Arc<dyn VoipAudioOpener> {
    Arc::new(UnavailableVoipAudio)
}
