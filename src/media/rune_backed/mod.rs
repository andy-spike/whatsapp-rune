pub mod audio;
pub mod recorder;
pub mod video;
pub mod voip_audio;

use crate::media::MediaError;

impl From<rune::AudioClipError> for MediaError {
    fn from(error: rune::AudioClipError) -> Self {
        Self::Decode(error.to_string())
    }
}

impl From<rune::AudioOutputError> for MediaError {
    fn from(error: rune::AudioOutputError) -> Self {
        Self::Output(error.to_string())
    }
}
