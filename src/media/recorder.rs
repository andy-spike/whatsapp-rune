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
    #[cfg(test)]
    Synthetic(Arc<Mutex<Option<rune::AudioInputFeeder>>>),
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
            #[cfg(test)]
            Input::Synthetic(slot) => start_stream(|config| {
                let (stream, feeder) = AudioInputStream::open_synthetic(config)?;
                *slot.lock().unwrap() = Some(feeder);
                Ok(stream)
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

#[cfg(test)]
pub(crate) fn wav_bytes(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use rune::{AudioInputFeeder, MicPermission};

    use super::*;
    use crate::media::test_dir::TestDir;

    fn synthetic(dir: &TestDir) -> (VoiceRecorder, Arc<Mutex<Option<AudioInputFeeder>>>) {
        let slot = Arc::new(Mutex::new(None));
        let input = Input::Synthetic(slot.clone());
        (
            VoiceRecorder::with_input(dir.path().to_path_buf(), input),
            slot,
        )
    }

    fn feeder(slot: &Mutex<Option<AudioInputFeeder>>) -> AudioInputFeeder {
        slot.lock().unwrap().clone().unwrap()
    }

    fn files(dir: &TestDir) -> usize {
        fs::read_dir(dir.path()).unwrap().count()
    }

    #[test]
    fn captured_audio_is_metered_and_saved() {
        let dir = TestDir::new();
        let (mut recorder, slot) = synthetic(&dir);
        assert!(matches!(recorder.finish(), Err(MediaError::NotRecording)));
        recorder.start().unwrap();
        assert!(matches!(
            recorder.start(),
            Err(MediaError::AlreadyRecording)
        ));
        feeder(&slot).push_sine(440.0, 0.5, SAMPLE_RATE as usize * 2);

        let status = recorder.poll().unwrap();
        assert_eq!(status.phase, RecordingPhase::Recording);
        assert_eq!(status.elapsed_secs, 2.0);
        assert!(status.level > 0.5 && status.level <= 1.0);
        assert_eq!(status.waveform.len(), WAVEFORM_BINS);
        assert!(status.waveform.iter().all(|&bar| bar >= 99));

        let note = recorder.finish().unwrap();
        assert!(!recorder.is_recording());
        assert_eq!(note.duration_secs, 2);
        assert_eq!(note.waveform.len(), WAVEFORM_BINS);
        assert_eq!(note.path.extension().and_then(|e| e.to_str()), Some("ogg"));
        let bytes = fs::read(&note.path).unwrap();
        assert!(bytes.starts_with(b"OggS"));
        let clip = AudioClip::from_file(&note.path).unwrap();
        assert_eq!(clip.sample_rate(), 48_000);
        assert_eq!(clip.total_frames(), u64::from(SAMPLE_RATE) * 3 * 2);
    }

    #[test]
    fn pause_preserves_samples_and_previews_cleanly() {
        let dir = TestDir::new();
        let (mut recorder, slot) = synthetic(&dir);
        recorder.start().unwrap();
        feeder(&slot).push_sine(440.0, 0.5, SAMPLE_RATE as usize);
        recorder.pause().unwrap();
        assert!(recorder.is_paused());
        feeder(&slot).push_sine(880.0, 0.5, SAMPLE_RATE as usize);
        let status = recorder.poll().unwrap();
        assert_eq!(status.phase, RecordingPhase::Paused);
        assert_eq!(status.elapsed_secs, 1.0);
        assert_eq!(status.level, 0.0);

        let preview = recorder.preview().unwrap().unwrap();
        assert!((preview.duration_secs - 1.0).abs() < 0.001);
        let clip = AudioClip::from_file(&preview.path).unwrap();
        assert_eq!(clip.total_frames(), u64::from(SAMPLE_RATE) * 3);
        fs::remove_file(&preview.path).unwrap();

        recorder.resume().unwrap();
        assert!(!recorder.is_paused());
        feeder(&slot).push_sine(660.0, 0.5, SAMPLE_RATE as usize);
        let note = recorder.finish().unwrap();
        assert_eq!(note.duration_secs, 2);
        let clip = AudioClip::from_file(&note.path).unwrap();
        assert_eq!(clip.total_frames(), u64::from(SAMPLE_RATE) * 3 * 2);
    }

    #[test]
    fn pause_and_preview_require_an_active_recording() {
        let dir = TestDir::new();
        let mut recorder = VoiceRecorder::new(dir.path());
        assert!(matches!(recorder.pause(), Err(MediaError::NotRecording)));
        assert!(matches!(recorder.resume(), Err(MediaError::NotRecording)));
        assert!(matches!(recorder.preview(), Err(MediaError::NotRecording)));
    }

    #[test]
    fn a_lost_device_keeps_what_was_captured() {
        let dir = TestDir::new();
        let (mut recorder, slot) = synthetic(&dir);
        recorder.start().unwrap();
        feeder(&slot).push_sine(440.0, 0.5, SAMPLE_RATE as usize);
        feeder(&slot).disconnect("unplugged");
        let status = recorder.poll().unwrap();
        assert_eq!(
            status.phase,
            RecordingPhase::Interrupted("unplugged".into())
        );
        assert_eq!(recorder.finish().unwrap().duration_secs, 1);
    }

    #[test]
    fn cancelled_and_tiny_recordings_leave_no_file() {
        let dir = TestDir::new();
        let (mut recorder, slot) = synthetic(&dir);
        recorder.start().unwrap();
        feeder(&slot).push_sine(440.0, 0.5, SAMPLE_RATE as usize);
        recorder.cancel();
        assert_eq!(recorder.poll(), None);
        recorder.start().unwrap();
        assert!(matches!(recorder.finish(), Err(MediaError::TooShort)));
        assert_eq!(files(&dir), 0);
    }

    #[test]
    fn fake_microphone_state_changes() {
        let dir = TestDir::new();
        let mut recorder = VoiceRecorder::fake(dir.path(), FakeMicrophone::sine(440.0, 0.5));
        recorder.start().unwrap();
        assert_eq!(recorder.poll().unwrap().phase, RecordingPhase::Recording);
        recorder.pause().unwrap();
        assert!(recorder.is_paused());
        assert_eq!(recorder.poll().unwrap().phase, RecordingPhase::Paused);
        recorder.resume().unwrap();
        assert!(!recorder.is_paused());
        assert_eq!(recorder.poll().unwrap().phase, RecordingPhase::Recording);
        recorder.cancel();
        assert_eq!(files(&dir), 0);

        recorder.start().unwrap();
        assert!(matches!(recorder.finish(), Err(MediaError::TooShort)));
        assert_eq!(files(&dir), 0);

        recorder.start().unwrap();
        drop(recorder);
        assert_eq!(files(&dir), 0);
    }

    #[test]
    fn denied_microphone_is_an_error() {
        let dir = TestDir::new();
        let microphone = FakeMicrophone::silence().permission(MicPermission::Denied);
        let mut recorder = VoiceRecorder::fake(dir.path(), microphone);
        assert!(matches!(recorder.start(), Err(MediaError::Record(_))));
        assert!(!recorder.is_recording());
    }
}
