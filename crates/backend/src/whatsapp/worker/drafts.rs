use super::*;

pub(super) const DRAFT_DEBOUNCE: Duration = Duration::from_millis(450);

#[derive(Default)]
pub(super) struct DraftQueue {
    next_seq: u64,
    pending: HashMap<ChatId, PendingDraft>,
}

struct PendingDraft {
    seq: u64,
    epoch: u64,
    draft: ChatDraft,
}

impl DraftQueue {
    fn schedule(&mut self, chat: ChatId, epoch: u64, draft: ChatDraft) -> u64 {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        self.pending
            .insert(chat, PendingDraft { seq, epoch, draft });
        seq
    }

    fn cancel(&mut self, chat: &ChatId) {
        self.pending.remove(chat);
    }

    fn take(&mut self, chat: &ChatId, seq: u64) -> Option<(u64, ChatDraft)> {
        if self
            .pending
            .get(chat)
            .is_some_and(|pending| pending.seq == seq)
        {
            self.pending
                .remove(chat)
                .map(|pending| (pending.epoch, pending.draft))
        } else {
            None
        }
    }

    fn drain(&mut self) -> Vec<(ChatId, u64, ChatDraft)> {
        self.pending
            .drain()
            .map(|(chat, pending)| (chat, pending.epoch, pending.draft))
            .collect()
    }
}

pub(super) type DraftWrites = Arc<Mutex<DraftQueue>>;

fn apply_draft_write(core: &Core, result: crate::storage::Result<()>) {
    if result.is_err() {
        core.error(None, "Couldn't save your draft");
    }
}

pub(super) fn save_draft_now(core: &Core, chat: &ChatId, epoch: u64, draft: Option<ChatDraft>) {
    let _guard = lock(&core.writes);
    if core.is_fenced(epoch) {
        return;
    }
    let chat = core.resolve_merged(chat);
    match draft {
        Some(draft) => apply_draft_write(core, core.store.save_draft(&chat, &draft)),
        None => {
            let _ = core.checked(core.store.delete_draft(&chat));
        }
    }
}

pub(super) fn flush_drafts(core: &Core, queue: &DraftWrites) {
    let drained = lock(queue).drain();
    for (chat, epoch, draft) in drained {
        save_draft_now(core, &chat, epoch, Some(draft));
    }
}

pub(super) fn clear_drafts(queue: &DraftWrites) {
    lock(queue).pending.clear();
}

impl Worker {
    pub(super) fn save_draft(&mut self, core: Arc<Core>, chat: ChatId, draft: Option<ChatDraft>) {
        let epoch = core.wipe_epoch();
        let Some(draft) = draft else {
            lock(&self.draft_writes).cancel(&chat);
            save_draft_now(&core, &chat, epoch, None);
            return;
        };
        let seq = lock(&self.draft_writes).schedule(chat.clone(), epoch, draft);
        let queue = self.draft_writes.clone();
        self.bg_tasks.spawn(async move {
            tokio::time::sleep(DRAFT_DEBOUNCE).await;
            let ready = lock(&queue).take(&chat, seq);
            if let Some((epoch, draft)) = ready {
                save_draft_now(&core, &chat, epoch, Some(draft));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> ChatDraft {
        ChatDraft {
            text: text.into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 0,
        }
    }

    #[test]
    fn queue_coalesces_by_chat_and_only_latest_sequence_wins() {
        let mut queue = DraftQueue::default();
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let first = queue.schedule(chat.clone(), 0, draft("one"));
        let second = queue.schedule(chat.clone(), 0, draft("two"));
        assert!(first < second);
        assert!(queue.take(&chat, first).is_none());
        let other = ChatId::new("15550002222@s.whatsapp.net");
        let other_seq = queue.schedule(other.clone(), 0, draft("other"));
        assert_eq!(queue.take(&chat, second).unwrap().1.text, "two");
        assert!(queue.take(&chat, second).is_none());
        assert_eq!(queue.take(&other, other_seq).unwrap().1.text, "other");
    }

    #[test]
    fn queue_cancel_and_drain_drop_pending_writes() {
        let mut queue = DraftQueue::default();
        let chat = ChatId::new("a@s.whatsapp.net");
        let seq = queue.schedule(chat.clone(), 0, draft("one"));
        queue.cancel(&chat);
        assert!(queue.take(&chat, seq).is_none());
        let chat_b = ChatId::new("b@s.whatsapp.net");
        queue.schedule(chat_b.clone(), 0, draft("two"));
        queue.schedule(chat.clone(), 0, draft("three"));
        let drained = queue.drain();
        assert_eq!(drained.len(), 2);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn apply_draft_write_reports_storage_failure() {
        let rig = crate::whatsapp::test_support::Rig::new();
        apply_draft_write(
            &rig.core,
            Err(crate::storage::StorageError::Corrupt("disk full".into())),
        );
        let events = rig.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. } if message == "Couldn't save your draft"
        )));
    }

    #[test]
    fn save_draft_now_success_has_no_error_event() {
        let rig = crate::whatsapp::test_support::Rig::new();
        save_draft_now(&rig.core, &ChatId::new("c"), 0, Some(draft("x")));
        let events = rig.events();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, BackendEvent::Error { .. })),
            "{events:?}"
        );
    }
}
