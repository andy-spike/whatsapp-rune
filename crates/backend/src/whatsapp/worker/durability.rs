use super::*;

pub(super) struct Durable {
    pub(super) core: Arc<Core>,
}

pub(super) struct HistoryDurable {
    pub(super) core: Arc<Core>,
    pub(super) client: Arc<std::sync::OnceLock<std::sync::Weak<Client>>>,
}

impl HistoryDurable {
    pub(super) fn verify_owner(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Self::verify_owner_for(&self.core, &self.client)
    }

    fn verify_owner_for(
        core: &Core,
        client_slot: &std::sync::OnceLock<std::sync::Weak<Client>>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(client) = client_slot.get().and_then(std::sync::Weak::upgrade) {
            let pn = client.pn();
            let lid = client.lid();
            if pn.is_some() || lid.is_some() {
                match core.account_owner_mismatch(pn.as_ref(), lid.as_ref()) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        core.set_quarantined(true);
                        return Err("account switch pending; history writes paused".into());
                    }
                    Err(()) => {
                        core.set_quarantined(true);
                        return Err(
                            "account owner verification failed; history writes paused".into(),
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn staged_key(key: &HistorySyncKey) -> StagedHistoryKey {
    StagedHistoryKey {
        chat: key.chat.clone(),
        sender: key.sender.clone(),
        id: key.id.clone(),
    }
}

pub(super) fn staged_meta(meta: &HistorySyncMetadata<'_>) -> StagedHistoryMeta {
    StagedHistoryMeta {
        sync_type: meta.sync_type,
        chunk_order: meta.chunk_order,
        progress: meta.progress,
        session_id: meta.peer_data_request_session_id.map(str::to_owned),
    }
}

#[async_trait::async_trait]
impl HistorySyncDurabilityHook for HistoryDurable {
    async fn on_notification(
        &self,
        key: &HistorySyncKey,
        metadata: &HistorySyncMetadata<'_>,
        notification: &[u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.core.is_quarantined() {
            return Err("account switch or logout in progress; writes paused".into());
        }
        self.verify_owner()?;
        let epoch = self.core.wipe_epoch();
        let core = self.core.clone();
        let client = self.client.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = notification.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            let Some((db_epoch, _db_guard)) = core.begin_blocking_db_work() else {
                return Err("account switch or logout in progress; writes paused".into());
            };
            if db_epoch != epoch || core.is_fenced(epoch) || core.is_fenced(db_epoch) {
                return Err("account switch or logout in progress; writes paused".into());
            }
            HistoryDurable::verify_owner_for(&core, &client)?;
            core.store
                .stage_history_notification(&key, &meta, &owned, created_at)?;
            Ok(())
        })
        .await??;
        Ok(())
    }

    async fn on_compressed_chunk(
        &self,
        key: &HistorySyncKey,
        metadata: &HistorySyncMetadata<'_>,
        compressed: &[u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.core.is_quarantined() {
            return Err("account switch or logout in progress; writes paused".into());
        }
        self.verify_owner()?;
        let epoch = self.core.wipe_epoch();
        let core = self.core.clone();
        let client = self.client.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = compressed.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            let Some((db_epoch, _db_guard)) = core.begin_blocking_db_work() else {
                return Err("account switch or logout in progress; writes paused".into());
            };
            if db_epoch != epoch || core.is_fenced(epoch) || core.is_fenced(db_epoch) {
                return Err("account switch or logout in progress; writes paused".into());
            }
            HistoryDurable::verify_owner_for(&core, &client)?;
            core.store
                .stage_history_chunk(&key, &meta, &owned, created_at)?;
            Ok(())
        })
        .await??;
        Ok(())
    }
}

pub(crate) fn recover_staged_chunks(core: &Core) {
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return;
    };
    let Some(chunks) = core.checked(core.store.list_pending_staged_history_chunks()) else {
        return;
    };
    let mut recovered_any = false;
    for chunk in chunks {
        if core.is_fenced(epoch) {
            break;
        }
        let (result, had_failure) = core.scope_storage_failures(|| {
            ingest::history_stream(
                core,
                &chunk.compressed,
                whatsapp_rust::wacore::history_sync::MAX_DECOMPRESSED,
            )
        });
        if core.is_fenced(epoch) {
            break;
        }
        match result {
            Ok(_) => {
                recovered_any = true;
                if !had_failure {
                    let _ =
                        core.checked(core.store.mark_staged_history_ingested_by_key(&chunk.key));
                } else {
                    tracing::warn!(
                        sync_type = ?chunk.meta.sync_type,
                        chunk_order = ?chunk.meta.chunk_order,
                        "left staged history chunk pending after storage failure"
                    );
                }
            }
            Err(error) => {
                tracing::error!(
                    sync_type = ?chunk.meta.sync_type,
                    chunk_order = ?chunk.meta.chunk_order,
                    %error,
                    "discarded corrupt staged history chunk"
                );
                let _ = core.checked(core.store.mark_staged_history_ingested_by_key(&chunk.key));
            }
        }
    }
    if recovered_any && !core.is_fenced(epoch) {
        core.wake_expiry();
    }
}

#[async_trait::async_trait]
impl InboundDurabilityHook for Durable {
    async fn on_messages(
        &self,
        client: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.core.is_quarantined() {
            return Err("account switch or logout in progress; writes paused".into());
        }
        let epoch = self.core.wipe_epoch();
        let pn = client.pn();
        let lid = client.lid();
        if pn.is_some() || lid.is_some() {
            match self.core.account_owner_mismatch(pn.as_ref(), lid.as_ref()) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.core.set_quarantined(true);
                    return Err("account switch or logout in progress; writes paused".into());
                }
                Err(()) => {
                    return Err(
                        "could not verify local account owner; WhatsApp will resend".into(),
                    );
                }
            }
        }
        learn_batch_identities(&self.core, &client, batch, epoch).await;
        if self.core.is_fenced(epoch) {
            return Err("account switch or logout in progress; writes paused".into());
        }
        let core = self.core.clone();
        let owned = batch.to_vec();
        let outcome = tokio::task::spawn_blocking(move || {
            let Some((db_epoch, _db_guard)) = core.begin_blocking_db_work() else {
                return Err("account switch or logout in progress; writes paused");
            };
            if db_epoch != epoch || core.is_fenced(epoch) || core.is_fenced(db_epoch) {
                return Err("account switch or logout in progress; writes paused");
            }
            if pn.is_some() || lid.is_some() {
                match core.account_owner_mismatch(pn.as_ref(), lid.as_ref()) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        core.set_quarantined(true);
                        return Err("account switch or logout in progress; writes paused");
                    }
                    Err(()) => {
                        return Err("could not verify local account owner; WhatsApp will resend");
                    }
                }
            }
            let (completed, failed) =
                core.scope_storage_failures(|| ingest::persist_batch(&core, &owned));
            if !completed {
                return Err("account switch or logout in progress; writes paused");
            }
            if failed {
                return Err("could not save incoming messages; WhatsApp will resend them");
            }
            Ok(())
        })
        .await?;
        outcome?;
        Ok(())
    }
}
