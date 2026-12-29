use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::{Core, lock};

pub const UPLOAD_MEMORY_LIMIT_MIB: usize = 512;

thread_local! {
    static SCOPED_STORAGE_FAILURES: Cell<Option<u64>> = const { Cell::new(None) };
}

struct StorageFailureScopeGuard {
    previous: Option<u64>,
}

impl Drop for StorageFailureScopeGuard {
    fn drop(&mut self) {
        SCOPED_STORAGE_FAILURES.with(|cell| {
            let current = cell.get().unwrap_or(0);
            cell.set(self.previous.map(|prev| prev.saturating_add(current)));
        });
    }
}

#[allow(dead_code)]
pub struct OfflineClaimGuard {
    core: Arc<Core>,
    id: i64,
}

impl Drop for OfflineClaimGuard {
    fn drop(&mut self) {
        lock(&self.core.in_flight_offline_ids).remove(&self.id);
    }
}

pub struct BlockingDbGuard {
    tracker: Arc<(Mutex<usize>, Condvar)>,
}

pub type HistoryImportGuard = BlockingDbGuard;

impl Drop for BlockingDbGuard {
    fn drop(&mut self) {
        let (count_lock, cvar) = &*self.tracker;
        let mut count = lock(count_lock);
        *count = count.saturating_sub(1);
        if *count == 0 {
            cvar.notify_all();
        }
    }
}

impl Core {
    pub fn wipe_epoch(&self) -> u64 {
        self.wipe_epoch.load(Ordering::Acquire)
    }

    pub fn is_quarantined(&self) -> bool {
        self.quarantined.load(Ordering::Acquire)
    }

    pub fn set_quarantined(&self, value: bool) {
        let _count = lock(&self.active_blocking_db_work.0);
        self.quarantined.store(value, Ordering::Release);
    }

    pub fn fence_for_wipe(&self) -> u64 {
        let _count = lock(&self.active_blocking_db_work.0);
        self.quarantined.store(true, Ordering::Release);
        self.advance_wipe_epoch()
    }

    pub fn is_fenced(&self, epoch: u64) -> bool {
        self.wipe_epoch() != epoch || self.is_quarantined()
    }

    pub fn advance_wipe_epoch(&self) -> u64 {
        self.wipe_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub fn begin_blocking_db_work(&self) -> Option<(u64, BlockingDbGuard)> {
        let mut count = lock(&self.active_blocking_db_work.0);
        if self.is_quarantined() {
            return None;
        }
        let epoch = self.wipe_epoch();
        *count = count.saturating_add(1);
        Some((
            epoch,
            BlockingDbGuard {
                tracker: self.active_blocking_db_work.clone(),
            },
        ))
    }

    pub fn wait_for_blocking_db_work(&self, timeout: Duration) -> bool {
        let (count_lock, cvar) = &*self.active_blocking_db_work;
        let deadline = Instant::now() + timeout;
        let mut count = lock(count_lock);
        while *count > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (next, result) = cvar
                .wait_timeout(count, remaining)
                .unwrap_or_else(|e| e.into_inner());
            count = next;
            if result.timed_out() && *count > 0 {
                return false;
            }
        }
        true
    }

    #[allow(dead_code)]
    pub fn begin_history_import(&self) -> Option<(u64, HistoryImportGuard)> {
        self.begin_blocking_db_work()
    }

    #[allow(dead_code)]
    pub fn wait_for_history_imports(&self, timeout: Duration) -> bool {
        self.wait_for_blocking_db_work(timeout)
    }

    #[allow(dead_code)]
    pub fn request_offline_flush(&self) {
        self.offline_flush_requested.store(true, Ordering::Release);
    }

    #[allow(dead_code)]
    pub fn schedule_offline_flush(&self) {
        self.offline_flush_requested.store(true, Ordering::Release);
        self.offline_flush_wake.notify_one();
    }

    pub fn offline_flush_requested(&self) -> bool {
        self.offline_flush_requested.load(Ordering::Acquire)
    }

    pub fn offline_flush_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.offline_flush_wake.notified()
    }

    #[allow(dead_code)]
    pub fn take_offline_flush_requested(&self) -> bool {
        self.offline_flush_requested.swap(false, Ordering::AcqRel)
    }

    #[allow(dead_code)]
    pub fn upload_memory_permits(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.upload_memory_permits
    }

    pub(super) fn record_storage_failure(&self) {
        self.storage_failures.fetch_add(1, Ordering::SeqCst);
        SCOPED_STORAGE_FAILURES.with(|cell| {
            if let Some(count) = cell.get() {
                cell.set(Some(count.saturating_add(1)));
            }
        });
    }

    pub fn scope_storage_failures<R>(&self, f: impl FnOnce() -> R) -> (R, bool) {
        let previous = SCOPED_STORAGE_FAILURES.with(|cell| cell.replace(Some(0)));
        let _guard = StorageFailureScopeGuard { previous };
        let result = f();
        let failed = SCOPED_STORAGE_FAILURES.with(|cell| cell.get().unwrap_or(0) > 0);
        (result, failed)
    }

    #[allow(dead_code)]
    pub fn claim_offline_id(self: &Arc<Self>, id: i64) -> OfflineClaimGuard {
        lock(&self.in_flight_offline_ids).insert(id);
        OfflineClaimGuard {
            core: self.clone(),
            id,
        }
    }

    #[allow(dead_code)]
    pub fn is_offline_id_claimed(&self, id: i64) -> bool {
        lock(&self.in_flight_offline_ids).contains(&id)
    }

    pub fn clear_offline_claims(&self) {
        lock(&self.in_flight_offline_ids).clear();
    }

    pub fn record_integrity_check(&self, ok: bool, detail: Option<String>, at: i64) {
        *lock(&self.last_integrity_check) = Some((ok, detail, at));
    }

    pub fn last_integrity_check(&self) -> Option<(bool, Option<String>, i64)> {
        lock(&self.last_integrity_check).clone()
    }

    pub fn clear_integrity_check(&self) {
        *lock(&self.last_integrity_check) = None;
    }
}
