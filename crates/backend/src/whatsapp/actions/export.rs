use super::*;
use crate::export::{ExportError, export_chat_to_zip};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

pub async fn export_chat(
    core: Arc<Core>,
    export_id: u64,
    chat: ChatId,
    include_media: bool,
    target: PathBuf,
    cancel: Arc<AtomicBool>,
) {
    let _ = tokio::task::spawn_blocking(move || {
        export_chat_blocking(core, export_id, chat, include_media, target, cancel);
    })
    .await;
}

fn export_chat_blocking(
    core: Arc<Core>,
    export_id: u64,
    chat: ChatId,
    include_media: bool,
    target: PathBuf,
    cancel: Arc<AtomicBool>,
) {
    let chat = core.resolve_merged(&chat);
    let mut last_emit = Instant::now();
    let mut last_done = 0u64;
    let mut last_total = 0u64;
    let progress_core = core.clone();
    let progress_chat = chat.clone();
    let mut on_progress = |done: u64, total: u64| {
        let final_step = total > 0 && done >= total;
        if done == 0
            || final_step
            || done.saturating_sub(last_done) >= 20
            || last_emit.elapsed() >= Duration::from_millis(75)
        {
            if done == last_done && total == last_total && !final_step {
                return;
            }
            last_emit = Instant::now();
            last_done = done;
            last_total = total;
            progress_core.emit(BackendEvent::ExportProgress {
                export_id,
                chat: progress_chat.clone(),
                done,
                total,
            });
        }
    };
    let result = export_chat_to_zip(
        core.store.as_ref(),
        &chat,
        include_media,
        &target,
        &|| cancel.load(Ordering::Acquire),
        &mut on_progress,
    );
    let outcome = match result {
        Ok(summary) => ExportOutcome::Completed {
            path: target,
            messages: summary.messages,
            excluded: summary.excluded,
            media_files: summary.media_files,
        },
        Err(ExportError::Cancelled) => ExportOutcome::Cancelled,
        Err(ExportError::Failed(message)) => ExportOutcome::Failed(message),
    };
    core.emit(BackendEvent::ExportFinished {
        export_id,
        chat,
        outcome,
    });
}
