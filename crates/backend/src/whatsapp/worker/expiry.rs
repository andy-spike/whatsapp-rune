use super::*;

const MAX_EXPIRY_SLEEP_SECS: u64 = 60;

pub(super) fn capped_expiry_sleep_secs(remaining_secs: u64) -> u64 {
    remaining_secs.clamp(1, MAX_EXPIRY_SLEEP_SECS)
}

impl Worker {
    pub(super) fn spawn_expiry_scheduler(&mut self) {
        let core = self.core.clone();
        self.bg_tasks.spawn(async move {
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
                        let sleep_for =
                            Duration::from_secs(capped_expiry_sleep_secs(delay.as_secs()));
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep(sleep_for) => {}
                        }
                    }
                    Some(_) => {}
                    None => notified.await,
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{sample_chat, test_worker};
    use super::*;
    use crate::whatsapp::test_support::*;

    #[tokio::test]
    async fn bg_tasks_survive_end_session_and_set_resync() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, bridge_worker) = bridge::channel(None);
        let cache_dir = std::env::temp_dir().join(format!("wr-bg-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache_dir));
        let mut worker = test_worker(core.clone(), PathBuf::from("/nonexistent/bg.db"));
        worker.spawn_expiry_scheduler();
        tokio::time::sleep(Duration::from_millis(20)).await;
        worker.end_session(false).await;
        assert_eq!(worker.app_state_sync, AppStateSyncHealth::Clean);
        assert_eq!(
            app_state_sync_after_session_end(AppStateSyncHealth::Clean, true, false),
            AppStateSyncHealth::Clean
        );
        assert_eq!(
            app_state_sync_after_session_end(AppStateSyncHealth::Clean, false, false),
            AppStateSyncHealth::NeedsResync
        );
        assert_eq!(
            app_state_sync_after_session_end(AppStateSyncHealth::Clean, true, true),
            AppStateSyncHealth::NeedsResync
        );
        assert_eq!(
            app_state_sync_after_session_end(AppStateSyncHealth::NeedsResync, true, false),
            AppStateSyncHealth::NeedsResync
        );
        assert!(worker.tasks.is_empty());
        assert!(!worker.bg_tasks.is_empty());
        let chat = ChatId::new(ANA);
        let mut summary = sample_chat(&chat, "expiring");
        summary.unread_count = 1;
        store.upsert_chat(&summary).unwrap();
        let msg_id = MessageId::new("EXP-1");
        store
            .upsert_message(&MessageItem {
                id: msg_id.clone(),
                chat_id: chat.clone(),
                sender_id: UserId::new(ANA),
                sender_name: "Ana".into(),
                outgoing: false,
                timestamp: super::super::core::now() - 120,
                seq: 0,
                kind: MessageKind::Text("expiring".into()),
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Delivered,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 60,
                ephemeral_start: super::super::core::now() - 120,
                link_preview: None,
                label_ids: Vec::new(),
            })
            .unwrap();
        worker
            .core
            .observe_authoritative_server_timestamp(super::super::core::now());
        worker.core.wake_expiry();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if store.get_message(&chat, &msg_id).unwrap().is_none()
                && store.get_chat(&chat).unwrap().unwrap().unread_count == 0
            {
                break;
            }
            assert!(Instant::now() < deadline, "expiry scheduler did not run");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        worker.bg_tasks.shutdown().await;
    }
}
