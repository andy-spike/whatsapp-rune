use crate::media::{FfmpegVoipVideo, LatestFrameSlot};
use crate::ui::state::AppUiState;

pub struct CallVideoDisplay {
    local_seq: u64,
    peer_seq: u64,
    local_slot: LatestFrameSlot,
    peer_slot: LatestFrameSlot,
}

impl CallVideoDisplay {
    pub fn new(video: FfmpegVoipVideo) -> Self {
        Self {
            local_seq: 0,
            peer_seq: 0,
            local_slot: video.local_slot(),
            peer_slot: video.peer_slot(),
        }
    }

    pub fn poll(&mut self, s: &mut AppUiState) -> bool {
        let mut changed = false;
        let local_seq = self.local_slot.seq();
        if local_seq != self.local_seq {
            self.local_seq = local_seq;
            let image = self.local_slot.latest().and_then(|frame| {
                s.runtime.image_cache.as_ref().map(|cache| {
                    let rgba = crate::media::flip_rgba_horizontal(
                        &frame.rgba,
                        frame.width,
                        frame.height,
                    );
                    cache.rgba(frame.width, frame.height, rgba)
                })
            });
            if let Some(image) = &image {
                s.pin_image(image);
            }
            s.calls.video_local = image;
            changed = true;
        }
        let peer_seq = self.peer_slot.seq();
        if peer_seq != self.peer_seq {
            self.peer_seq = peer_seq;
            let image = self.peer_slot.latest().and_then(|frame| {
                s.runtime.image_cache.as_ref().map(|cache| {
                    cache.rgba(frame.width, frame.height, frame.rgba.clone())
                })
            });
            if let Some(image) = &image {
                s.pin_image(image);
            }
            s.calls.video_remote = image;
            changed = true;
        }
        changed
    }
}
