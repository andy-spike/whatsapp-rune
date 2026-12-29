use super::*;
use crate::updates::{self, UpdateCheck, UpdatePolicy};

async fn run_check(core: &Core, repository: &'static str, version: &'static str) -> UpdateCheck {
    if !core.settings().check_for_updates {
        return UpdateCheck::TurnedOff;
    }
    match tokio::task::spawn_blocking(move || updates::check(repository, version)).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            tracing::info!(%error, "could not check for a new version");
            UpdateCheck::Failed
        }
        Err(error) => {
            tracing::warn!(%error, "the update check stopped unexpectedly");
            UpdateCheck::Failed
        }
    }
}

impl Worker {
    pub(super) fn spawn_update_checks(&mut self, policy: UpdatePolicy) {
        let UpdatePolicy::Check {
            repository,
            version,
        } = policy
        else {
            return;
        };
        let core = self.core.clone();
        self.bg_tasks.spawn(async move {
            let mut last = UpdateCheck::NotStarted;
            loop {
                tokio::time::sleep(last.next_delay()).await;
                last = run_check(&core, repository, version).await;
                if let UpdateCheck::Newer(version) = &last {
                    core.emit(BackendEvent::UpdateAvailable {
                        version: version.clone(),
                    });
                }
            }
        });
    }
}
