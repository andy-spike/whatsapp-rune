use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::{
    AudioClip, AudioInputConfig, AudioInputState, AudioInputStream, FakeMicrophone, Recorder,
    RecorderState,
};

use super::cache::{WAVEFORM_BINS, compute_waveform, save_temp_attachment, unique_path};
use super::ogg::encode_ogg_opus;
use super::{MediaError, Result};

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

#[derive(Default)]
struct Capture {
    samples: Vec<f32>,
    blocks: Vec<f32>,
    paused: bool,
}

impl Capture {
    fn push(&mut self, chunk: &[f32]) {
        if self.paused {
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

enum Source {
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
    active: Option<Source>,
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
            active: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_paused(&self) -> bool {
        match &self.active {
            Some(Source::Rune { recorder, .. }) => {
                matches!(recorder.state(), RecorderState::Paused)
            }
            Some(Source::Stream { capture, .. }) => lock(capture).paused,
            None => false,
        }
    }

    pub fn pause(&mut self) -> Result<()> {
        match self.active.as_mut().ok_or(MediaError::NotRecording)? {
            Source::Rune { recorder, .. } => recorder.pause(),
            Source::Stream { capture, .. } => lock(capture).paused = true,
        }
        Ok(())
    }

    pub fn resume(&mut self) -> Result<()> {
        match self.active.as_mut().ok_or(MediaError::NotRecording)? {
            Source::Rune { recorder, .. } => recorder.resume(),
            Source::Stream { capture, .. } => lock(capture).paused = false,
        }
        Ok(())
    }

    pub fn preview(&self) -> Result<Option<RecordingPreview>> {
        let Source::Stream { capture, .. } = self.active.as_ref().ok_or(MediaError::NotRecording)?
        else {
            return Ok(None);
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
        if self.active.is_some() {
            return Err(MediaError::AlreadyRecording);
        }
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
        self.active = Some(source);
        Ok(())
    }

    fn start_rune(&self, fake: Option<FakeMicrophone>) -> Result<Source> {
        fs::create_dir_all(&self.cache_dir)?;
        let mut recorder = Recorder::to_file(unique_path(&self.cache_dir, "m4a"));
        if let Some(microphone) = fake {
            recorder = recorder.fake(microphone);
        }
        recorder.start();
        if let RecorderState::Failed(reason) = recorder.state() {
            return Err(MediaError::Record(reason));
        }
        Ok(Source::Rune {
            recorder,
            levels: Vec::new(),
        })
    }

    pub fn poll(&mut self) -> Option<RecordingStatus> {
        let status = match self.active.as_mut()? {
            Source::Rune { recorder, levels } => {
                let phase = match recorder.state() {
                    RecorderState::Starting => RecordingPhase::Starting,
                    RecorderState::Recording => RecordingPhase::Recording,
                    RecorderState::Paused => RecordingPhase::Paused,
                    RecorderState::Interrupted(reason) | RecorderState::Failed(reason) => {
                        RecordingPhase::Interrupted(reason)
                    }
                    _ => RecordingPhase::Interrupted("recording stopped".into()),
                };
                let level = recorder.level();
                if phase == RecordingPhase::Recording {
                    levels.push(10_f32.powf(level.rms_db() / 20.0));
                }
                RecordingStatus {
                    phase: phase.clone(),
                    level: if phase == RecordingPhase::Paused {
                        0.0
                    } else {
                        level.meter()
                    },
                    elapsed_secs: recorder.elapsed() as f32,
                    waveform: compute_waveform(levels, WAVEFORM_BINS),
                }
            }
            Source::Stream { stream, capture } => {
                let state = stream.state();
                let stream_level = stream.level().meter();
                let capture = lock(capture);
                let phase = if capture.paused {
                    RecordingPhase::Paused
                } else if capture.samples.len() >= MAX_SAMPLES {
                    RecordingPhase::Interrupted("reached the 15 minute limit".into())
                } else {
                    match state {
                        AudioInputState::Running => RecordingPhase::Recording,
                        AudioInputState::DeviceLost(reason) => RecordingPhase::Interrupted(reason),
                        _ => RecordingPhase::Interrupted("recording stopped".into()),
                    }
                };
                RecordingStatus {
                    phase: phase.clone(),
                    level: if phase == RecordingPhase::Recording {
                        stream_level
                    } else {
                        0.0
                    },
                    elapsed_secs: capture.samples.len() as f32 / SAMPLE_RATE as f32,
                    waveform: compute_waveform(&capture.blocks, WAVEFORM_BINS),
                }
            }
        };
        Some(status)
    }

    pub fn cancel(&mut self) {
        match self.active.take() {
            Some(Source::Rune { recorder, .. }) => recorder.cancel(),
            Some(Source::Stream { stream, .. }) => stream.stop(),
            None => {}
        }
    }

    pub fn finish(&mut self) -> Result<RecordedVoiceNote> {
        match self.active.take().ok_or(MediaError::NotRecording)? {
            Source::Rune { recorder, .. } => {
                let recording = recorder.stop().map_err(MediaError::Record)?;
                let note = read_note(&recording.path, recording.duration);
                if note.is_err() {
                    let _ = fs::remove_file(&recording.path);
                }
                note
            }
            Source::Stream { stream, capture } => {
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
) -> Result<Source> {
    let capture = Arc::new(Mutex::new(Capture::default()));
    let sink = capture.clone();
    let config =
        AudioInputConfig::new(SAMPLE_RATE, 1).on_samples(move |chunk| lock(&sink).push(chunk));
    let stream = open(config).map_err(|error| MediaError::Record(error.to_string()))?;
    Ok(Source::Stream { stream, capture })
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
    let clip = AudioClip::from_file(path)?;
    Ok(RecordedVoiceNote {
        path: path.to_path_buf(),
        duration_secs: whole_secs(seconds),
        waveform: compute_waveform(clip.samples(), WAVEFORM_BINS),
    })
}

fn whole_secs(seconds: f64) -> u32 {
    (seconds.round() as u32).max(1)
}
