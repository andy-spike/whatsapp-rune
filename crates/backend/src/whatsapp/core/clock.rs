use std::time::Instant;

use super::{Core, lock, now};

const MIN_VALID_SERVER_TS: i64 = 1_577_836_800;
const MAX_VALID_SERVER_TS: i64 = 4_102_444_800;
const CLOCK_DEADBAND_SECS: i64 = 300;
const CLOCK_AHEAD_THRESHOLD_SECS: i64 = 86_400;
const LIVE_QUORUM_SAMPLES: usize = 3;
const LIVE_QUORUM_AGREEMENT_SECS: i64 = 120;
const LIVE_QUORUM_WINDOW_SECS: i64 = 600;
const MAX_PENDING_CLOCK_SAMPLES: usize = 16;

#[derive(Default)]
pub(super) struct ServerClockState {
    offset_secs: Option<i64>,
    last_anchored_effective: Option<i64>,
    last_anchored_local: Option<i64>,
    last_anchored_instant: Option<Instant>,
    pending_samples: Vec<(i64, i64)>,
}

impl ServerClockState {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    fn effective_now(&self, local: i64) -> i64 {
        match self.offset_secs {
            Some(offset) if offset != 0 => local.saturating_add(offset),
            _ => local,
        }
    }
}

fn is_valid_server_timestamp(ts: i64) -> bool {
    ts > MIN_VALID_SERVER_TS && ts < MAX_VALID_SERVER_TS
}

fn normalize_offset(diff: i64) -> i64 {
    if diff.abs() > CLOCK_DEADBAND_SECS {
        diff
    } else {
        0
    }
}

impl Core {
    pub(super) fn reset_server_clock(&self) {
        lock(&self.server_clock).reset();
    }

    pub fn observe_authoritative_server_timestamp(&self, ts: i64) {
        if !is_valid_server_timestamp(ts) {
            return;
        }
        let local = now();
        let changed_offset = {
            let mut state = lock(&self.server_clock);
            if state.offset_secs.is_some()
                && let Some(last_eff) = state.last_anchored_effective
            {
                let local_jumped_back = state
                    .last_anchored_local
                    .is_some_and(|prev_local| local < prev_local.saturating_sub(CLOCK_DEADBAND_SECS));
                if !local_jumped_back && ts < last_eff.saturating_sub(CLOCK_DEADBAND_SECS) {
                    return;
                }
            }
            let new_offset = normalize_offset(ts.saturating_sub(local));
            let prev_offset = state.offset_secs;
            state.offset_secs = Some(new_offset);
            state.last_anchored_effective = Some(ts);
            state.last_anchored_local = Some(local);
            state.last_anchored_instant = Some(Instant::now());
            state.pending_samples.clear();
            (prev_offset != Some(new_offset)).then_some(new_offset)
        };
        if let Some(offset) = changed_offset {
            self.store.set_clock_offset_secs(offset);
            self.wake_expiry();
        }
    }

    pub fn observe_live_timestamp(&self, ts: i64) {
        if !is_valid_server_timestamp(ts) {
            return;
        }
        let local = now();
        let changed_offset = {
            let mut state = lock(&self.server_clock);
            let current_eff = state.effective_now(local);
            let mono_elapsed = state
                .last_anchored_instant
                .map_or(0, |instant| instant.elapsed().as_secs() as i64);
            let local_ntp_step = state
                .last_anchored_local
                .map_or(0, |last| local.saturating_sub(last.saturating_add(mono_elapsed)));
            let floor_eff = if local_ntp_step > CLOCK_DEADBAND_SECS {
                state
                    .last_anchored_effective
                    .unwrap_or(0)
                    .saturating_add(mono_elapsed)
            } else {
                current_eff
            };
            if state.offset_secs.is_some() && ts < floor_eff.saturating_sub(CLOCK_DEADBAND_SECS) {
                return;
            }
            let candidate_offset = ts.saturating_sub(local);
            state
                .pending_samples
                .retain(|(_, sample_local)| local.saturating_sub(*sample_local).abs() <= LIVE_QUORUM_WINDOW_SECS);
            state.pending_samples.push((candidate_offset, local));
            if state.pending_samples.len() > MAX_PENDING_CLOCK_SAMPLES {
                let excess = state.pending_samples.len() - MAX_PENDING_CLOCK_SAMPLES;
                state.pending_samples.drain(..excess);
            }
            let mut best_cluster: Vec<i64> = Vec::new();
            for &(anchor, _) in &state.pending_samples {
                let cluster: Vec<i64> = state
                    .pending_samples
                    .iter()
                    .map(|(offset, _)| *offset)
                    .filter(|offset| offset.saturating_sub(anchor).abs() <= LIVE_QUORUM_AGREEMENT_SECS)
                    .collect();
                if cluster.len() >= LIVE_QUORUM_SAMPLES && cluster.len() > best_cluster.len() {
                    best_cluster = cluster;
                }
            }
            if best_cluster.len() < LIVE_QUORUM_SAMPLES {
                return;
            }
            best_cluster.sort_unstable();
            let median_offset = best_cluster[best_cluster.len() / 2];
            let new_offset = normalize_offset(median_offset);
            let candidate_eff = local.saturating_add(new_offset);
            if let Some(prev_offset) = state.offset_secs
                && new_offset < prev_offset
                && (local_ntp_step <= CLOCK_DEADBAND_SECS
                    || candidate_eff < floor_eff.saturating_sub(CLOCK_DEADBAND_SECS))
            {
                state.pending_samples.clear();
                return;
            }
            let prev_offset = state.offset_secs;
            state.offset_secs = Some(new_offset);
            state.last_anchored_effective = Some(
                state
                    .last_anchored_effective
                    .map_or(candidate_eff, |last| last.max(candidate_eff)),
            );
            state.last_anchored_local = Some(local);
            state.last_anchored_instant = Some(Instant::now());
            state.pending_samples.clear();
            (prev_offset != Some(new_offset)).then_some(new_offset)
        };
        if let Some(offset) = changed_offset {
            self.store.set_clock_offset_secs(offset);
            self.wake_expiry();
        }
    }

    #[allow(dead_code)]
    pub fn observe_server_timestamp(&self, ts: i64) {
        self.observe_authoritative_server_timestamp(ts);
    }

    #[cfg(test)]
    pub(crate) fn seed_server_clock_for_test(
        &self,
        offset_secs: i64,
        last_anchored_effective: i64,
        last_anchored_local: i64,
    ) {
        let mut state = lock(&self.server_clock);
        state.offset_secs = Some(offset_secs);
        state.last_anchored_effective = Some(last_anchored_effective);
        state.last_anchored_local = Some(last_anchored_local);
        state.last_anchored_instant = Some(Instant::now());
        state.pending_samples.clear();
    }

    pub fn has_server_clock(&self) -> bool {
        lock(&self.server_clock).offset_secs.is_some()
    }

    pub fn effective_now(&self) -> i64 {
        let local = now();
        lock(&self.server_clock).effective_now(local)
    }

    #[allow(dead_code)]
    pub fn clock_ahead(&self) -> bool {
        matches!(
            lock(&self.server_clock).offset_secs,
            Some(offset) if offset < -CLOCK_AHEAD_THRESHOLD_SECS
        )
    }

    pub fn wake_expiry(&self) {
        self.expiry_wake.notify_one();
    }

    pub fn expiry_wake_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.expiry_wake.notified()
    }
}
