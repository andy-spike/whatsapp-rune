use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::{
    AudioClip, AudioInputConfig, AudioInputState, AudioInputStream, FakeMicrophone, Recorder,
    RecorderState,
};

use crate::media::core::cache::{unique_path, save_temp_attachment};
use crate::media::core::ogg::encode_ogg_opus;
use crate::media::core::recorder_state::{
    VoiceRecorderEffect, VoiceRecorderEvent, VoiceRecorderState, transition_voice_recorder,
};
use crate::media::core::waveform::{WAVEFORM_BINS, compute_waveform};
use crate::media::{MediaError, Result};

const SAMPLE_RATE: u32 = 16_000;
const MAX_SAMPLES: usize = SAMPLE_RATE as usize * 60 * 15;
const BLOCK: usize = SAMPLE_RATE as usize / 10;
const MIN_SECS: f64 = 0.5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedVoiceNote {
    pub path: PathBuf,
    pub duration_secs: u32,
    pub waveform: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingPreview {
    pub path: PathBuf,
    pub duration_secs: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingPhase {
    Starting,
    Recording,
    Paused,
    Interrupted(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingStatus {
    pub phase: RecordingPhase,
    pub level: f32,
    pub elapsed_secs: f32,
    pub waveform: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CapturePhase {
    #[default]
    Capturing,
    Paused,
}

#[derive(Default)]
struct Capture {
    phase: CapturePhase,
    samples: Vec<f32>,
    blocks: Vec<f32>,
}

impl Capture {
    fn push(&mut self, chunk: &[f32]) {
        if self.phase == CapturePhase::Paused {
            return;
        }
        let room = MAX_SAMPLES - self.samples.len();
        self.samples
            .extend_from_slice(&chunk[..chunk.len().min(room)]);
        while (self.blocks.len() + 1) * BLOCK <= self.samples.len() {
            let block = &self.samples[self.blocks.len() * BLOCK..][..BLOCK];
            let mean = block.iter().map(|s| s * s).sum::<f32>() / BLOCK as f32;
            self.blocks.push(mean.sqrt());
        }
    }
}

fn lock(capture: &Mutex<Capture>) -> MutexGuard<'_, Capture> {
    capture.lock().unwrap_or_else(PoisonError::into_inner)
}

enum SourceSlot {
    Empty,
    Rune {
        recorder: Recorder,
        levels: Vec<f32>,
    },
    Stream {
        stream: AudioInputStream,
        capture: Arc<Mutex<Capture>>,
    },
}

enum Input {
    Device,
    Fake(FakeMicrophone),
}

pub struct VoiceRecorder {
    cache_dir: PathBuf,
    input: Input,
    state: VoiceRecorderState,
    source: SourceSlot,
}

fn recording_phase(state: &VoiceRecorderState) -> RecordingPhase {
    match state {
        VoiceRecorderState::Idle => RecordingPhase::Interrupted("recording stopped".into()),
        VoiceRecorderState::Starting => RecordingPhase::Starting,
        VoiceRecorderState::Recording => RecordingPhase::Recording,
        VoiceRecorderState::Paused => RecordingPhase::Paused,
        VoiceRecorderState::Interrupted(reason) => RecordingPhase::Interrupted(reason.clone()),
    }
}

impl VoiceRecorder {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self::with_input(cache_dir.into(), Input::Device)
    }

    pub fn fake(cache_dir: impl Into<PathBuf>, microphone: FakeMicrophone) -> Self {
        Self::with_input(cache_dir.into(), Input::Fake(microphone))
    }

    fn with_input(cache_dir: PathBuf, input: Input) -> Self {
        Self {
            cache_dir,
            input,
            state: VoiceRecorderState::Idle,
            source: SourceSlot::Empty,
        }
    }

    pub fn is_recording(&self) -> bool {
        !matches!(self.state, VoiceRecorderState::Idle)
    }

    pub fn is_paused(&self) -> bool {
        match &self.source {
            SourceSlot::Rune { recorder, .. } => {
                matches!(recorder.state(), RecorderState::Paused)
            }
            SourceSlot::Stream { capture, .. } => {
                lock(capture).phase == CapturePhase::Paused
            }
            SourceSlot::Empty => false,
        }
    }

    fn execute_effects(&mut self, effects: Vec<VoiceRecorderEffect>) -> Result<()> {
        for effect in effects {
            match effect {
                VoiceRecorderEffect::Open => self.open_capture()?,
                VoiceRecorderEffect::Pause => self.pause_capture(),
                VoiceRecorderEffect::Resume => self.resume_capture(),
                VoiceRecorderEffect::Finish => {}
                VoiceRecorderEffect::Cancel => self.cancel_capture(),
            }
        }
        Ok(())
    }

    fn open_capture(&mut self) -> Result<()> {
        let source = match &self.input {
            Input::Fake(microphone) => self.start_rune(Some(microphone.clone()))?,
            Input::Device if cfg!(target_os = "macos") => self.start_rune(None)?,
            Input::Device => start_stream(|config| {
                if rune::is_headless() {
                    AudioInputStream::open_silent(config)
                } else {
                    AudioInputStream::open(config)
                }
            })?,
        };
        self.source = source;
        Ok(())
    }

    fn pause_capture(&mut self) {
        match &mut self.source {
            SourceSlot::Rune { recorder, .. } => recorder.pause(),
            SourceSlot::Stream { capture, .. } => lock(capture).phase = CapturePhase::Paused,
            SourceSlot::Empty => {}
        }
    }

    fn resume_capture(&mut self) {
        match &mut self.source {
            SourceSlot::Rune { recorder, .. } => recorder.resume(),
            SourceSlot::Stream { capture, .. } => lock(capture).phase = CapturePhase::Capturing,
            SourceSlot::Empty => {}
        }
    }

    fn cancel_capture(&mut self) {
        match std::mem::replace(&mut self.source, SourceSlot::Empty) {
            SourceSlot::Empty => {}
            SourceSlot::Rune { recorder, .. } => recorder.cancel(),
            SourceSlot::Stream { stream, .. } => stream.stop(),
        }
    }

    pub fn pause(&mut self) -> Result<()> {
        let step = transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Pause)
            .map_err(|_| MediaError::NotRecording)?;
        self.state = step.state;
        self.execute_effects(step.effects)
    }

    pub fn resume(&mut self) -> Result<()> {
        let step = transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Resume)
            .map_err(|_| MediaError::NotRecording)?;
        self.state = step.state;
        self.execute_effects(step.effects)
    }

    pub fn preview(&self) -> Result<Option<RecordingPreview>> {
        let capture = match &self.source {
            SourceSlot::Empty => return Err(MediaError::NotRecording),
            SourceSlot::Rune { .. } => return Ok(None),
            SourceSlot::Stream { capture, .. } => capture,
        };
        let samples = lock(capture).samples.clone();
        if samples.is_empty() {
            return Ok(None);
        }
        let bytes = encode_ogg_opus(&samples, SAMPLE_RATE)?;
        let path = save_temp_attachment(&self.cache_dir, &bytes, "ogg")?;
        Ok(Some(RecordingPreview {
            path,
            duration_secs: samples.len() as f32 / SAMPLE_RATE as f32,
        }))
    }

    pub fn start(&mut self) -> Result<()> {
        let step = transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Start)
            .map_err(|_| MediaError::AlreadyRecording)?;
        self.state = step.state;
        if let Err(error) = self.execute_effects(step.effects) {
            if let Ok(reset) =
                transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::StartFailed)
            {
                self.state = reset.state;
            }
            return Err(error);
        }
        if let Ok(started) =
            transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Started)
        {
            self.state = started.state;
        }
        Ok(())
    }

    fn start_rune(&self, fake: Option<FakeMicrophone>) -> Result<SourceSlot> {
        fs::create_dir_all(&self.cache_dir)?;
        let mut recorder = Recorder::to_file(unique_path(&self.cache_dir, "m4a"));
        if let Some(microphone) = fake {
            recorder = recorder.fake(microphone);
        }
        recorder.start();
        if let RecorderState::Failed(reason) = recorder.state() {
            return Err(MediaError::Record(reason));
        }
        Ok(SourceSlot::Rune {
            recorder,
            levels: Vec::new(),
        })
    }

    pub fn poll(&mut self) -> Option<RecordingStatus> {
        let (observed, level, elapsed_secs, waveform) = match &mut self.source {
            SourceSlot::Empty => return None,
            SourceSlot::Rune { recorder, levels } => {
                let observed = match recorder.state() {
                    RecorderState::Starting => VoiceRecorderState::Starting,
                    RecorderState::Recording => VoiceRecorderState::Recording,
                    RecorderState::Paused => VoiceRecorderState::Paused,
                    RecorderState::Interrupted(reason) | RecorderState::Failed(reason) => {
                        VoiceRecorderState::Interrupted(reason)
                    }
                    _ => VoiceRecorderState::Interrupted("recording stopped".into()),
                };
                let level = recorder.level();
                if observed == VoiceRecorderState::Recording {
                    levels.push(10_f32.powf(level.rms_db() / 20.0));
                }
                let status_level = if observed == VoiceRecorderState::Paused {
                    0.0
                } else {
                    level.meter()
                };
                let elapsed_secs = recorder.elapsed() as f32;
                let waveform = compute_waveform(levels, WAVEFORM_BINS);
                (observed, status_level, elapsed_secs, waveform)
            }
            SourceSlot::Stream { stream, capture } => {
                let state = stream.state();
                let stream_level = stream.level().meter();
                let capture = lock(capture);
                let observed = if capture.phase == CapturePhase::Paused {
                    VoiceRecorderState::Paused
                } else if capture.samples.len() >= MAX_SAMPLES {
                    VoiceRecorderState::Interrupted("reached the 15 minute limit".into())
                } else {
                    match state {
                        AudioInputState::Running => VoiceRecorderState::Recording,
                        AudioInputState::DeviceLost(reason) => {
                            VoiceRecorderState::Interrupted(reason)
                        }
                        _ => VoiceRecorderState::Interrupted("recording stopped".into()),
                    }
                };
                let level = if observed == VoiceRecorderState::Recording {
                    stream_level
                } else {
                    0.0
                };
                let elapsed_secs = capture.samples.len() as f32 / SAMPLE_RATE as f32;
                let waveform = compute_waveform(&capture.blocks, WAVEFORM_BINS);
                (observed, level, elapsed_secs, waveform)
            }
        };
        let step = transition_voice_recorder(
            self.state.clone(),
            VoiceRecorderEvent::Observe(observed.clone()),
        )
        .ok()?;
        self.state = step.state;
        Some(RecordingStatus {
            phase: recording_phase(&observed),
            level,
            elapsed_secs,
            waveform,
        })
    }

    pub fn cancel(&mut self) {
        if let Ok(step) =
            transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Cancel)
        {
            self.state = step.state;
            let _ = self.execute_effects(step.effects);
        }
    }

    pub fn finish(&mut self) -> Result<RecordedVoiceNote> {
        let step = transition_voice_recorder(self.state.clone(), VoiceRecorderEvent::Finish)
            .map_err(|_| MediaError::NotRecording)?;
        self.state = step.state;
        match std::mem::replace(&mut self.source, SourceSlot::Empty) {
            SourceSlot::Empty => Err(MediaError::NotRecording),
            SourceSlot::Rune { recorder, .. } => {
                let recording = recorder.stop().map_err(MediaError::Record)?;
                let note = read_note(&recording.path, recording.duration);
                if note.is_err() {
                    let _ = fs::remove_file(&recording.path);
                }
                note
            }
            SourceSlot::Stream { stream, capture } => {
                stream.stop();
                let samples = std::mem::take(&mut lock(&capture).samples);
                let seconds = samples.len() as f64 / f64::from(SAMPLE_RATE);
                if seconds < MIN_SECS {
                    return Err(MediaError::TooShort);
                }
                let ogg = encode_ogg_opus(&samples, SAMPLE_RATE)?;
                Ok(RecordedVoiceNote {
                    path: save_temp_attachment(&self.cache_dir, &ogg, "ogg")?,
                    duration_secs: whole_secs(seconds),
                    waveform: compute_waveform(&samples, WAVEFORM_BINS),
                })
            }
        }
    }
}

impl Drop for VoiceRecorder {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn start_stream(
    open: impl FnOnce(AudioInputConfig) -> std::result::Result<AudioInputStream, rune::AudioInputError>,
) -> Result<SourceSlot> {
    let capture = Arc::new(Mutex::new(Capture::default()));
    let sink = capture.clone();
    let config =
        AudioInputConfig::new(SAMPLE_RATE, 1).on_samples(move |chunk| lock(&sink).push(chunk));
    let stream = open(config).map_err(|error| MediaError::Record(error.to_string()))?;
    Ok(SourceSlot::Stream { stream, capture })
}

fn read_note(path: &Path, seconds: f64) -> Result<RecordedVoiceNote> {
    if seconds < MIN_SECS {
        return Err(MediaError::TooShort);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    let clip = AudioClip::from_file(path)
        .map_err(|error| MediaError::Decode(error.to_string()))?;
    Ok(RecordedVoiceNote {
        path: path.to_path_buf(),
        duration_secs: whole_secs(seconds),
        waveform: compute_waveform(clip.samples(), WAVEFORM_BINS),
    })
}

fn whole_secs(seconds: f64) -> u32 {
    (seconds.round() as u32).max(1)
}
