use super::*;

impl Worker {
    pub(super) fn spawn_expiry_scheduler(&mut self) {
        let core = self.core.clone();
        self.tasks.spawn(async move {
            loop {
                let cleanup_core = core.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    actions::expire_messages(&cleanup_core);
                })
                .await;
                let notified = core.expiry_wake_notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                match actions::next_wake(&core) {
                    Some(delay) if !delay.is_zero() => {
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep(delay) => {}
                        }
                    }
                    Some(_) => {}
                    None => notified.await,
                }
            }
        });
    }
}
