use std::collections::{HashMap, HashSet};

use crate::media::{FfmpegVoipVideo, LatestFrameSlot};
use crate::ui::state::{AppUiState, CallVideoTile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPreviewOrientation {
    Mirrored,
    Normal,
}

pub struct CallVideoDisplay {
    local_seq: u64,
    peer_seq: u64,
    local_slot: LatestFrameSlot,
    peer_slot: LatestFrameSlot,
    video: FfmpegVoipVideo,
    tile_slots: HashMap<String, (u64, u64)>,
}

impl CallVideoDisplay {
    pub fn new(video: FfmpegVoipVideo) -> Self {
        Self {
            local_seq: 0,
            peer_seq: 0,
            local_slot: video.local_slot(),
            peer_slot: video.peer_slot(),
            video,
            tile_slots: HashMap::new(),
        }
    }

    pub fn poll(
        &mut self,
        s: &mut AppUiState,
        local_orientation: LocalPreviewOrientation,
    ) -> bool {
        let mut changed = false;
        let local_seq = self.local_slot.seq();
        if local_seq != self.local_seq {
            self.local_seq = local_seq;
            let image = self.local_slot.latest().and_then(|frame| {
                s.runtime.image_cache.as_ref().map(|cache| {
                    let rgba = match local_orientation {
                        LocalPreviewOrientation::Mirrored => crate::media::flip_rgba_horizontal(
                            &frame.rgba,
                            frame.width,
                            frame.height,
                        ),
                        LocalPreviewOrientation::Normal => frame.rgba.clone(),
                    };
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
        changed |= self.poll_group_tiles(s);
        changed
    }

    fn poll_group_tiles(&mut self, s: &mut AppUiState) -> bool {
        let snapshots = self.video.peer_group_slots();
        let active_keys: HashSet<String> = snapshots.iter().map(|slot| slot.key.clone()).collect();
        let before = s.calls.video_tiles.len();
        s.calls.video_tiles
            .retain(|key, _| active_keys.contains(key));
        let mut changed = s.calls.video_tiles.len() != before;
        for snap in snapshots {
            let seq = snap.slot.seq();
            let previous = self.tile_slots.get(&snap.key).copied();
            if previous == Some((snap.id, seq)) {
                continue;
            }
            let image = if seq == 0 {
                None
            } else {
                snap.slot.latest().and_then(|frame| {
                    s.runtime.image_cache.as_ref().map(|cache| {
                        cache.rgba(frame.width, frame.height, frame.rgba.clone())
                    })
                })
            };
            match image {
                Some(image) => {
                    s.pin_image(&image);
                    s.calls.video_tiles.insert(
                        snap.key.clone(),
                        CallVideoTile {
                            key: snap.key.clone(),
                            sender: snap.sender.clone(),
                            image,
                        },
                    );
                    changed = true;
                }
                None => {
                    if previous.map(|entry| entry.0) != Some(snap.id)
                        && s.calls.video_tiles.remove(&snap.key).is_some()
                    {
                        changed = true;
                    }
                }
            }
            self.tile_slots.insert(snap.key, (snap.id, seq));
        }
        self.tile_slots.retain(|key, _| active_keys.contains(key));
        changed
    }
}
