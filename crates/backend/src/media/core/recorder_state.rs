#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceRecorderState {
    Idle,
    Starting,
    Recording,
    Paused,
    Interrupted(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceRecorderEvent {
    Start,
    Started,
    StartFailed,
    Pause,
    Resume,
    Observe(VoiceRecorderState),
    Finish,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceRecorderEffect {
    Open,
    Pause,
    Resume,
    Finish,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceRecorderRejection {
    AlreadyRecording,
    NotRecording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceRecorderStep {
    pub state: VoiceRecorderState,
    pub effects: Vec<VoiceRecorderEffect>,
}

pub fn transition_voice_recorder(
    state: VoiceRecorderState,
    event: VoiceRecorderEvent,
) -> Result<VoiceRecorderStep, VoiceRecorderRejection> {
    use VoiceRecorderEvent as Event;
    use VoiceRecorderState as State;
    match event {
        Event::Start => match state {
            State::Idle => Ok(VoiceRecorderStep {
                state: State::Starting,
                effects: vec![VoiceRecorderEffect::Open],
            }),
            _ => Err(VoiceRecorderRejection::AlreadyRecording),
        },
        Event::Started => Ok(VoiceRecorderStep {
            state: match state {
                State::Starting | State::Recording => State::Recording,
                other => other,
            },
            effects: Vec::new(),
        }),
        Event::StartFailed => Ok(VoiceRecorderStep {
            state: State::Idle,
            effects: Vec::new(),
        }),
        Event::Pause => match state {
            State::Idle => Err(VoiceRecorderRejection::NotRecording),
            State::Paused => Ok(VoiceRecorderStep {
                state: State::Paused,
                effects: Vec::new(),
            }),
            _ => Ok(VoiceRecorderStep {
                state: State::Paused,
                effects: vec![VoiceRecorderEffect::Pause],
            }),
        },
        Event::Resume => match state {
            State::Idle => Err(VoiceRecorderRejection::NotRecording),
            State::Paused => Ok(VoiceRecorderStep {
                state: State::Recording,
                effects: vec![VoiceRecorderEffect::Resume],
            }),
            State::Recording => Ok(VoiceRecorderStep {
                state: State::Recording,
                effects: Vec::new(),
            }),
            State::Starting => Ok(VoiceRecorderStep {
                state: State::Starting,
                effects: vec![VoiceRecorderEffect::Resume],
            }),
            State::Interrupted(reason) => Ok(VoiceRecorderStep {
                state: State::Interrupted(reason),
                effects: vec![VoiceRecorderEffect::Resume],
            }),
        },
        Event::Observe(next) => Ok(VoiceRecorderStep {
            state: next,
            effects: Vec::new(),
        }),
        Event::Finish => match state {
            State::Idle => Err(VoiceRecorderRejection::NotRecording),
            _ => Ok(VoiceRecorderStep {
                state: State::Idle,
                effects: vec![VoiceRecorderEffect::Finish],
            }),
        },
        Event::Cancel => Ok(VoiceRecorderStep {
            state: State::Idle,
            effects: if state == State::Idle {
                Vec::new()
            } else {
                vec![VoiceRecorderEffect::Cancel]
            },
        }),
    }
}
