use std::path::PathBuf;

use crate::domain::{ChatId, MessageId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioPlaybackState {
    Idle,
    Playing,
    Paused,
    Ended,
    DeviceLost(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioPlaybackEvent {
    Start {
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
    },
    Play,
    Pause,
    Resume,
    Stop,
    Ended,
    DeviceLost(String),
    Replaced {
        playing: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioPlaybackEffect {
    LoadAndPlay {
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
    },
    PlayPlayer,
    PausePlayer,
    ResumePlayer,
    StopPlayer,
    ReleaseTrack,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioPlaybackStep {
    pub state: AudioPlaybackState,
    pub effects: Vec<AudioPlaybackEffect>,
}

fn quiet(state: AudioPlaybackState) -> AudioPlaybackStep {
    AudioPlaybackStep {
        state,
        effects: Vec::new(),
    }
}

pub fn transition_audio_playback(
    state: AudioPlaybackState,
    event: AudioPlaybackEvent,
) -> AudioPlaybackStep {
    use AudioPlaybackEffect::{
        LoadAndPlay, PausePlayer, PlayPlayer, ReleaseTrack, ResumePlayer, StopPlayer,
    };
    use AudioPlaybackEvent as Event;
    use AudioPlaybackState as State;
    match (state, event) {
        (
            State::Idle,
            Event::Start {
                chat_id,
                message_id,
                path,
            },
        ) => AudioPlaybackStep {
            state: State::Playing,
            effects: vec![LoadAndPlay {
                chat_id,
                message_id,
                path,
            }],
        },
        (
            _,
            Event::Start {
                chat_id,
                message_id,
                path,
            },
        ) => AudioPlaybackStep {
            state: State::Playing,
            effects: vec![
                StopPlayer,
                ReleaseTrack,
                LoadAndPlay {
                    chat_id,
                    message_id,
                    path,
                },
            ],
        },
        (State::Idle, Event::Play | Event::Stop | Event::DeviceLost(_)) => quiet(State::Idle),
        (State::Playing | State::Paused | State::Ended, Event::Play) => AudioPlaybackStep {
            state: State::Playing,
            effects: vec![PlayPlayer],
        },
        (State::DeviceLost(_), Event::Play | Event::Pause | Event::Resume) => AudioPlaybackStep {
            state: State::Idle,
            effects: vec![StopPlayer, ReleaseTrack],
        },
        (State::Playing, Event::Pause) => AudioPlaybackStep {
            state: State::Paused,
            effects: vec![PausePlayer],
        },
        (State::Paused | State::Ended, Event::Resume) => AudioPlaybackStep {
            state: State::Playing,
            effects: vec![ResumePlayer],
        },
        (_, Event::Stop) => AudioPlaybackStep {
            state: State::Idle,
            effects: vec![StopPlayer, ReleaseTrack],
        },
        (State::Playing | State::Paused, Event::Ended) => quiet(State::Ended),
        (_, Event::DeviceLost(reason)) => quiet(State::DeviceLost(reason)),
        (current, Event::Ended | Event::Pause | Event::Resume) => quiet(current),
        (_, Event::Replaced { playing }) => quiet(if playing {
            State::Playing
        } else {
            State::Paused
        }),
    }
}
