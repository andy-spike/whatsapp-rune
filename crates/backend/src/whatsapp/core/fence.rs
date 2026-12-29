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

pub struct HistoryImportGuard {
    tracker: Arc<(Mutex<usize>, Condvar)>,
}

impl Drop for HistoryImportGuard {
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
        let _count = lock(&self.active_history_imports.0);
        self.quarantined.store(value, Ordering::Release);
    }

    pub fn is_fenced(&self, epoch: u64) -> bool {
        self.wipe_epoch() != epoch || self.is_quarantined()
    }

    pub fn advance_wipe_epoch(&self) -> u64 {
        self.wipe_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub fn begin_history_import(&self) -> Option<(u64, HistoryImportGuard)> {
        let mut count = lock(&self.active_history_imports.0);
        if self.is_quarantined() {
            return None;
        }
        let epoch = self.wipe_epoch();
        *count = count.saturating_add(1);
        Some((
            epoch,
            HistoryImportGuard {
                tracker: self.active_history_imports.clone(),
            },
        ))
    }

    pub fn wait_for_history_imports(&self, timeout: Duration) -> bool {
        let (count_lock, cvar) = &*self.active_history_imports;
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
    pub fn request_offline_flush(&self) {
        self.offline_flush_requested.store(true, Ordering::Release);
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
}
