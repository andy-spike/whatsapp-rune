use super::*;

pub(super) struct Durable {
    pub(super) core: Arc<Core>,
}

pub(super) struct HistoryDurable {
    pub(super) core: Arc<Core>,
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
        let core = self.core.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = notification.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || {
            core.store
                .stage_history_notification(&key, &meta, &owned, created_at)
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
        let core = self.core.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = compressed.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || {
            core.store
                .stage_history_chunk(&key, &meta, &owned, created_at)
        })
        .await??;
        Ok(())
    }
}

pub(crate) fn recover_staged_chunks(core: &Core) {
    let Some(chunks) = core.checked(core.store.list_pending_staged_history_chunks()) else {
        return;
    };
    for chunk in chunks {
        let failures_before = core.storage_failures();
        match ingest::history_stream(
            core,
            &chunk.compressed,
            whatsapp_rust::wacore::history_sync::MAX_DECOMPRESSED,
        ) {
            Ok(_) => {
                if core.storage_failures() == failures_before {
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
}

#[async_trait::async_trait]
impl InboundDurabilityHook for Durable {
    async fn on_messages(
        &self,
        client: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        learn_batch_identities(&self.core, &client, batch).await;
        let core = self.core.clone();
        let owned = batch.to_vec();
        let failures_before = core.storage_failures();
        let failed = tokio::task::spawn_blocking(move || {
            ingest::persist_batch(&core, &owned);
            core.storage_failures() != failures_before
        })
        .await?;
        if failed {
            return Err("could not save incoming messages; WhatsApp will resend them".into());
        }
        Ok(())
    }
}
