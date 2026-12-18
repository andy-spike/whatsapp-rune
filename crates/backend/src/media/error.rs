#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Decode(String),
    #[error("{0}")]
    Output(String),
    #[error("couldn't record: {0}")]
    Record(String),
    #[error("already recording")]
    AlreadyRecording,
    #[error("not recording")]
    NotRecording,
    #[error("recording is too short")]
    TooShort,
    #[error("couldn't encode audio: {0}")]
    Encode(String),
    #[error("couldn't decode video: {0}")]
    Video(String),
    #[error("{0} is not available")]
    VideoTool(String),
    #[error("this file type could run as a program, so its folder was opened instead")]
    UnsafeToOpen,
}

pub type Result<T> = std::result::Result<T, MediaError>;
