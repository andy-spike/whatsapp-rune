use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rune::{
    AudioInputConfig, AudioInputError, AudioInputStream, AudioOutput, AudioOutputError,
    AudioOutputSpec, SampleFormat,
};
use whatsapp_rust::async_channel::{self, Receiver, Sender};
use whatsapp_rust::voip::audio::{AudioSink, AudioSource, WA_FRAME_SAMPLES, WA_SAMPLE_RATE};

pub const VOIP_SAMPLE_RATE: u32 = WA_SAMPLE_RATE;
pub const VOIP_FRAME_SAMPLES: usize = WA_FRAME_SAMPLES;
pub const VOIP_FRAME_MILLIS: u64 = 60;

const SOURCE_CHANNEL_CAPACITY: usize = 8;
const PLAYOUT_CHANNEL_CAPACITY: usize = 8;
const JITTER_CAPACITY_FRAMES: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum VoipAudioError {
    #[error("microphone error: {0}")]
    Input(#[from] AudioInputError),
    #[error("speaker error: {0}")]
    Output(#[from] AudioOutputError),
}

#[derive(Clone)]
pub struct VoipAudioSource {
    frames: Receiver<Vec<i16>>,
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

impl AudioSink for VoipAudioSink {
    fn playout(&self) -> Sender<Vec<i16>> {
        self.playout.clone()
    }
}

struct JitterBuffer {
    frames: VecDeque<Vec<f32>>,
    capacity_frames: usize,
    dropped_frames: u64,
    underruns: u64,
}

impl JitterBuffer {
    fn new(capacity_frames: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity_frames),
            capacity_frames: capacity_frames.max(1),
            dropped_frames: 0,
            underruns: 0,
        }
    }

    fn push_i16(&mut self, frame: &[i16], muted: bool) {
        if frame.is_empty() {
            return;
        }
        let mut converted = Vec::with_capacity(frame.len());
        if muted {
            converted.resize(frame.len(), 0.0);
        } else {
            for &sample in frame {
                converted.push(f32::from(sample) / 32768.0);
            }
        }
        self.push_f32(converted);
    }

    fn push_f32(&mut self, frame: Vec<f32>) {
        if frame.is_empty() {
            return;
        }
        while self.frames.len() >= self.capacity_frames {
            self.frames.pop_front();
            self.dropped_frames = self.dropped_frames.saturating_add(1);
        }
        self.frames.push_back(frame);
    }

    fn drain_into(&mut self, out: &mut [f32]) -> usize {
        let mut written = 0;
        while written < out.len() {
            let Some(front) = self.frames.front_mut() else {
                break;
            };
            let take = (out.len() - written).min(front.len());
            out[written..written + take].copy_from_slice(&front[..take]);
            written += take;
            if take == front.len() {
                self.frames.pop_front();
            } else {
                front.drain(..take);
            }
        }
        if written < out.len() {
            self.underruns = self.underruns.saturating_add(1);
        }
        out[written..].fill(0.0);
        written
    }

    fn clear(&mut self) {
        self.frames.clear();
    }
}

fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn frame_rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f32 = frame
        .iter()
        .map(|&sample| {
            let value = f32::from(sample) / 32768.0;
            value * value
        })
        .sum();
    (sum / frame.len() as f32).sqrt().clamp(0.0, 1.0)
}

fn input_config() -> AudioInputConfig {
    AudioInputConfig::new(VOIP_SAMPLE_RATE, 1)
        .buffer_capacity_samples(VOIP_FRAME_SAMPLES * 4)
}

fn capture_frame(input: &AudioInputStream, muted: bool, level_bits: &AtomicU32) -> [i16; VOIP_FRAME_SAMPLES] {
    let mut frame = [0i16; VOIP_FRAME_SAMPLES];
    if muted {
        input.clear();
        level_bits.store(0.0f32.to_bits(), Ordering::Release);
        return frame;
    }
    let mut samples = [0f32; VOIP_FRAME_SAMPLES];
    let read = input.try_read_samples(&mut samples);
    for index in 0..read {
        frame[index] = f32_to_i16(samples[index]);
    }
    let rms = frame_rms(&frame);
    level_bits.store(rms.to_bits(), Ordering::Release);
    frame
}

async fn capture_loop(
    input: AudioInputStream,
    mic_muted: Arc<AtomicBool>,
    mic_level: Arc<AtomicU32>,
    frames: Sender<Vec<i16>>,
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(VOIP_FRAME_MILLIS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    loop {
        ticker.tick().await;
        let frame = capture_frame(&input, mic_muted.load(Ordering::Relaxed), &mic_level);
        let _ = frames.try_send(frame.to_vec());
        if frames.is_closed() {
            break;
        }
    }
}

pub struct VoipAudioBridge {
    mic_muted: Arc<AtomicBool>,
    speaker_muted: Arc<AtomicBool>,
    mic_level: Arc<AtomicU32>,
    frames_rx: Receiver<Vec<i16>>,
    playout_tx: Sender<Vec<i16>>,
    input: AudioInputStream,
    output: AudioOutput,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stopped: AtomicBool,
}

impl VoipAudioBridge {
    pub fn open() -> Result<Self, VoipAudioError> {
        let input = AudioInputStream::open(input_config())?;
        Self::with_input(input, AudioOutput::open)
    }

    pub fn open_silent() -> Result<Self, VoipAudioError> {
        let input = AudioInputStream::open_silent(input_config())?;
        Self::with_input(input, AudioOutput::open_silent)
    }

    fn with_input(
        input: AudioInputStream,
        open_output: impl FnOnce(AudioOutputSpec) -> Result<AudioOutput, AudioOutputError>,
    ) -> Result<Self, VoipAudioError> {
        let (playout_tx, playout_rx) =
            async_channel::bounded::<Vec<i16>>(PLAYOUT_CHANNEL_CAPACITY);
        let speaker_muted = Arc::new(AtomicBool::new(false));
        let jitter = Arc::new(Mutex::new(JitterBuffer::new(JITTER_CAPACITY_FRAMES)));
        let muted = speaker_muted.clone();
        let jitter_for_render = jitter.clone();
        let spec = AudioOutputSpec::new(SampleFormat::F32, VOIP_SAMPLE_RATE, 1)
            .buffer_duration(Duration::from_millis(100))
            .target_latency(Duration::from_millis(20))
            .app_name("WhatsApp Rune")
            .stream_name("Call audio")
            .on_render(move |out, _info| {
                let mut buffer = jitter_for_render
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if muted.load(Ordering::Relaxed) {
                    buffer.clear();
                    while playout_rx.try_recv().is_ok() {}
                    out.fill(0.0);
                    return out.len();
                }
                while let Ok(frame) = playout_rx.try_recv() {
                    buffer.push_i16(&frame, false);
                }
                let _ = buffer.drain_into(out);
                out.len()
            });
        let output = open_output(spec)?;
        output.play();
        let (frames_tx, frames_rx) =
            async_channel::bounded::<Vec<i16>>(SOURCE_CHANNEL_CAPACITY);
        let mic_muted = Arc::new(AtomicBool::new(false));
        let mic_level = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let task = tokio::spawn(capture_loop(
            input.clone(),
            mic_muted.clone(),
            mic_level.clone(),
            frames_tx,
        ));
        Ok(Self {
            mic_muted,
            speaker_muted,
            mic_level,
            frames_rx,
            playout_tx,
            input,
            output,
            task: Mutex::new(Some(task)),
            stopped: AtomicBool::new(false),
        })
    }

    pub fn source(&self) -> VoipAudioSource {
        VoipAudioSource {
            frames: self.frames_rx.clone(),
        }
    }

    pub fn sink(&self) -> VoipAudioSink {
        VoipAudioSink {
            playout: self.playout_tx.clone(),
        }
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Relaxed);
    }

    pub fn mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::Relaxed)
    }

    pub fn set_speaker_muted(&self, muted: bool) {
        self.speaker_muted.store(muted, Ordering::Relaxed);
    }

    pub fn speaker_muted(&self) -> bool {
        self.speaker_muted.load(Ordering::Relaxed)
    }

    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.mic_level.load(Ordering::Acquire))
    }

    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        self.input.stop();
        self.output.pause();
        self.output.flush();
        self.frames_rx.close();
        self.playout_tx.close();
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }
}

impl Drop for VoipAudioBridge {
    fn drop(&mut self) {
        self.stop();
    }
}
