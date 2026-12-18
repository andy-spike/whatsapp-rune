#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoTick {
    Arming,
    Running { last: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum VideoPlaybackState {
    Idle,
    Paused {
        position_secs: f64,
        frame_index: usize,
    },
    Playing {
        position_secs: f64,
        frame_index: usize,
        tick: VideoTick,
    },
    Ended {
        position_secs: f64,
        frame_index: usize,
    },
}

impl VideoPlaybackState {
    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Playing { .. })
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn position_secs(&self) -> f64 {
        match self {
            Self::Idle => 0.0,
            Self::Paused { position_secs, .. }
            | Self::Playing { position_secs, .. }
            | Self::Ended { position_secs, .. } => *position_secs,
        }
    }

    pub fn frame_index(&self) -> usize {
        match self {
            Self::Idle => 0,
            Self::Paused { frame_index, .. }
            | Self::Playing { frame_index, .. }
            | Self::Ended { frame_index, .. } => *frame_index,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoTimeline<'a> {
    pub duration_secs: f64,
    pub frame_ends: &'a [f64],
    pub looping: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoPlaybackEvent {
    Loaded,
    Play,
    Pause,
    TogglePlay,
    Seek { fraction: f32 },
    Advance { now: f64 },
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPlaybackEffect {
    ClearFrameCache,
    ReleaseTrack,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoPlaybackStep {
    pub state: VideoPlaybackState,
    pub effects: Vec<VideoPlaybackEffect>,
    pub frame_changed: bool,
    pub next_wake_delay: Option<f64>,
    pub finished: bool,
}

impl VideoPlaybackStep {
    fn quiet(state: VideoPlaybackState) -> Self {
        Self {
            state,
            effects: Vec::new(),
            frame_changed: false,
            next_wake_delay: None,
            finished: false,
        }
    }
}

fn frame_index_at(frame_ends: &[f64], position_secs: f64) -> usize {
    if frame_ends.is_empty() {
        return 0;
    }
    let position = position_secs.max(0.0);
    frame_ends
        .iter()
        .position(|end| position < *end)
        .unwrap_or(frame_ends.len() - 1)
}

fn next_frame_delay(frame_ends: &[f64], position_secs: f64, frame_index: usize) -> f64 {
    let Some(end) = frame_ends.get(frame_index) else {
        return 0.1;
    };
    (end - position_secs).clamp(0.001, 5.0)
}

fn play_transition(
    state: VideoPlaybackState,
    timeline: VideoTimeline<'_>,
) -> VideoPlaybackStep {
    let (mut position_secs, mut frame_index) = match state {
        VideoPlaybackState::Idle => return VideoPlaybackStep::quiet(VideoPlaybackState::Idle),
        VideoPlaybackState::Paused {
            position_secs,
            frame_index,
        }
        | VideoPlaybackState::Playing {
            position_secs,
            frame_index,
            ..
        }
        | VideoPlaybackState::Ended {
            position_secs,
            frame_index,
        } => (position_secs, frame_index),
    };
    let mut effects = Vec::new();
    if !timeline.looping && position_secs >= timeline.duration_secs {
        position_secs = 0.0;
        frame_index = 0;
        effects.push(VideoPlaybackEffect::ClearFrameCache);
    }
    VideoPlaybackStep {
        state: VideoPlaybackState::Playing {
            position_secs,
            frame_index,
            tick: VideoTick::Arming,
        },
        effects,
        frame_changed: false,
        next_wake_delay: None,
        finished: false,
    }
}

fn pause_transition(state: VideoPlaybackState) -> VideoPlaybackStep {
    match state {
        VideoPlaybackState::Playing {
            position_secs,
            frame_index,
            ..
        } => VideoPlaybackStep::quiet(VideoPlaybackState::Paused {
            position_secs,
            frame_index,
        }),
        current => VideoPlaybackStep::quiet(current),
    }
}

fn seek_transition(
    state: VideoPlaybackState,
    fraction: f32,
    timeline: VideoTimeline<'_>,
) -> VideoPlaybackStep {
    if !fraction.is_finite() || state.is_idle() {
        return VideoPlaybackStep::quiet(state);
    }
    let fraction = fraction.clamp(0.0, 1.0);
    let mut position_secs = timeline.duration_secs * f64::from(fraction);
    if position_secs >= timeline.duration_secs && !timeline.looping {
        position_secs = timeline.duration_secs;
    }
    let current_index = state.frame_index();
    let index = frame_index_at(timeline.frame_ends, position_secs)
        .min(timeline.frame_ends.len().saturating_sub(1));
    let effects = if index != current_index {
        vec![VideoPlaybackEffect::ClearFrameCache]
    } else {
        Vec::new()
    };
    let next = match state {
        VideoPlaybackState::Paused { .. } => VideoPlaybackState::Paused {
            position_secs,
            frame_index: index,
        },
        VideoPlaybackState::Playing { .. } => VideoPlaybackState::Playing {
            position_secs,
            frame_index: index,
            tick: VideoTick::Arming,
        },
        VideoPlaybackState::Ended { .. } => {
            if !timeline.looping && position_secs >= timeline.duration_secs {
                VideoPlaybackState::Ended {
                    position_secs,
                    frame_index: index,
                }
            } else {
                VideoPlaybackState::Paused {
                    position_secs,
                    frame_index: index,
                }
            }
        }
        VideoPlaybackState::Idle => unreachable!(),
    };
    VideoPlaybackStep {
        state: next,
        effects,
        frame_changed: false,
        next_wake_delay: None,
        finished: false,
    }
}

fn advance_transition(
    state: VideoPlaybackState,
    now: f64,
    timeline: VideoTimeline<'_>,
) -> VideoPlaybackStep {
    let VideoPlaybackState::Playing {
        position_secs,
        frame_index,
        tick,
    } = state
    else {
        return VideoPlaybackStep::quiet(state);
    };
    match tick {
        VideoTick::Arming => {
            let delay = next_frame_delay(timeline.frame_ends, position_secs, frame_index);
            VideoPlaybackStep {
                state: VideoPlaybackState::Playing {
                    position_secs,
                    frame_index,
                    tick: VideoTick::Running { last: now },
                },
                effects: Vec::new(),
                frame_changed: false,
                next_wake_delay: Some(delay),
                finished: false,
            }
        }
        VideoTick::Running { last } => {
            let delta = (now - last).max(0.0);
            let running_tick = VideoTick::Running { last: now };
            if delta <= 0.0 {
                let delay = next_frame_delay(timeline.frame_ends, position_secs, frame_index);
                return VideoPlaybackStep {
                    state: VideoPlaybackState::Playing {
                        position_secs,
                        frame_index,
                        tick: running_tick,
                    },
                    effects: Vec::new(),
                    frame_changed: false,
                    next_wake_delay: Some(delay),
                    finished: false,
                };
            }
            let mut new_position = position_secs + delta;
            let mut finished = false;
            if new_position >= timeline.duration_secs {
                if timeline.looping {
                    let duration = timeline.duration_secs.max(0.001);
                    new_position = new_position.rem_euclid(duration);
                    if new_position >= duration {
                        new_position = 0.0;
                    }
                } else {
                    new_position = timeline.duration_secs;
                    finished = true;
                }
            }
            let new_index = frame_index_at(timeline.frame_ends, new_position)
                .min(timeline.frame_ends.len().saturating_sub(1));
            let frame_changed = new_index != frame_index;
            let effects = if frame_changed {
                vec![VideoPlaybackEffect::ClearFrameCache]
            } else {
                Vec::new()
            };
            if finished {
                VideoPlaybackStep {
                    state: VideoPlaybackState::Ended {
                        position_secs: new_position,
                        frame_index: new_index,
                    },
                    effects,
                    frame_changed,
                    next_wake_delay: None,
                    finished: true,
                }
            } else {
                let delay = next_frame_delay(timeline.frame_ends, new_position, new_index);
                VideoPlaybackStep {
                    state: VideoPlaybackState::Playing {
                        position_secs: new_position,
                        frame_index: new_index,
                        tick: running_tick,
                    },
                    effects,
                    frame_changed,
                    next_wake_delay: Some(delay),
                    finished: false,
                }
            }
        }
    }
}

pub fn transition_video_playback(
    state: VideoPlaybackState,
    event: VideoPlaybackEvent,
    timeline: VideoTimeline<'_>,
) -> VideoPlaybackStep {
    match event {
        VideoPlaybackEvent::Loaded => {
            VideoPlaybackStep::quiet(VideoPlaybackState::Paused {
                position_secs: 0.0,
                frame_index: 0,
            })
        }
        VideoPlaybackEvent::Play => play_transition(state, timeline),
        VideoPlaybackEvent::Pause => pause_transition(state),
        VideoPlaybackEvent::TogglePlay => {
            if state.is_playing() {
                pause_transition(state)
            } else {
                play_transition(state, timeline)
            }
        }
        VideoPlaybackEvent::Seek { fraction } => seek_transition(state, fraction, timeline),
        VideoPlaybackEvent::Advance { now } => advance_transition(state, now, timeline),
        VideoPlaybackEvent::Stop => VideoPlaybackStep {
            state: VideoPlaybackState::Idle,
            effects: vec![
                VideoPlaybackEffect::ReleaseTrack,
                VideoPlaybackEffect::ClearFrameCache,
            ],
            frame_changed: false,
            next_wake_delay: None,
            finished: false,
        },
    }
}
