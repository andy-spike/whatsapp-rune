use super::*;

impl AppUiState {
    pub(crate) fn apply_drafts_loaded(&mut self, entries: Vec<DraftEntry>) -> bool {
        let mut changed = false;
        self.composer.draft_entries.clear();
        self.composer.drafts.clear();
        for entry in entries {
            if entry.draft.is_empty() {
                continue;
            }
            if entry.draft.has_text() {
                self.composer
                    .drafts
                    .insert(entry.chat_id.clone(), entry.draft.text.clone());
            }
            self.composer
                .draft_entries
                .insert(entry.chat_id, entry.draft);
            changed = true;
        }
        if changed {
            self.bump_chats_version();
        }
        changed
    }

    fn current_draft(&self, chat: &ChatId) -> Option<ChatDraft> {
        let active = self.chat.active_chat.id() == Some(chat);
        if let ComposerMode::Editing {
            chat: editing_chat,
            stashed_draft,
            stashed_reply,
            ..
        } = &self.composer.mode
            && editing_chat == chat
        {
            let draft = ChatDraft {
                text: stashed_draft.clone(),
                reply: stashed_reply.clone(),
                mentions: self
                    .composer
                    .draft_entries
                    .get(chat)
                    .map(|draft| draft.mentions.clone())
                    .unwrap_or_default(),
                updated_at: crate::ui::format::now_ts(),
            };
            return (!draft.is_empty()).then_some(draft);
        }
        let (text, reply, mentions) = if active {
            (
                self.composer.composer_draft.text.clone(),
                self.composer.reply().cloned(),
                self.composer
                    .composer_mentions
                    .iter()
                    .map(|(label, token, mention)| DraftMention {
                        label: label.clone(),
                        token: token.clone(),
                        mention: mention.clone(),
                    })
                    .collect(),
            )
        } else {
            let stored = self.composer.draft_entries.get(chat);
            let text = stored
                .map(|draft| draft.text.clone())
                .or_else(|| self.composer.drafts.get(chat).cloned())
                .unwrap_or_default();
            (
                text,
                stored.and_then(|draft| draft.reply.clone()),
                stored.map(|draft| draft.mentions.clone()).unwrap_or_default(),
            )
        };
        let draft = ChatDraft {
            text,
            reply,
            mentions,
            updated_at: crate::ui::format::now_ts(),
        };
        (!draft.is_empty()).then_some(draft)
    }

    pub fn sync_active_draft(&mut self) {
        if !self.composer.pending_attachments.is_empty() {
            return;
        }
        let Some(chat) = self.chat.active_chat.id_cloned() else {
            return;
        };
        let draft = self.current_draft(&chat);
        self.store_local_draft(&chat, draft.clone());
        self.dispatch(UiCommand::SaveDraft { chat, draft });
    }

    pub fn save_draft_before_lock(&mut self) {
        let Some(chat) = self.chat.active_chat.id_cloned() else {
            return;
        };
        let draft = self.current_draft(&chat);
        self.store_local_draft(&chat, draft.clone());
        self.dispatch(UiCommand::SaveDraft { chat, draft });
    }

    pub fn sync_draft_for(&mut self, chat: &ChatId) {
        let draft = self.current_draft(chat);
        self.store_local_draft(chat, draft.clone());
        self.dispatch(UiCommand::SaveDraft {
            chat: chat.clone(),
            draft,
        });
    }

    fn store_local_draft(&mut self, chat: &ChatId, draft: Option<ChatDraft>) {
        match draft {
            Some(draft) if !draft.is_empty() => {
                if draft.has_text() {
                    self.composer
                        .drafts
                        .insert(chat.clone(), draft.text.clone());
                } else {
                    self.composer.drafts.remove(chat);
                }
                self.composer.draft_entries.insert(chat.clone(), draft);
            }
            _ => {
                self.composer.drafts.remove(chat);
                self.composer.draft_entries.remove(chat);
            }
        }
        self.bump_chats_version();
    }

    pub fn clear_draft_after_send(&mut self, chat: &ChatId) {
        self.composer.drafts.remove(chat);
        self.composer.draft_entries.remove(chat);
        self.bump_chats_version();
        self.dispatch(UiCommand::SaveDraft {
            chat: chat.clone(),
            draft: None,
        });
    }

    pub(crate) fn restore_draft_for(&mut self, chat: &ChatId) {
        let draft = self
            .composer
            .draft_entries
            .get(chat)
            .cloned()
            .or_else(|| {
                self.composer.drafts.get(chat).map(|text| ChatDraft {
                    text: text.clone(),
                    ..ChatDraft::default()
                })
            });
        let Some(draft) = draft.filter(|draft| !draft.is_empty()) else {
            self.composer.composer_draft = TextEdit::new(String::new());
            return;
        };
        self.composer.composer_draft = TextEdit::new(draft.text);
        if let Some(reply) = draft.reply {
            self.composer.mode = ComposerMode::Reply(reply);
        }
        self.composer.composer_mentions = draft
            .mentions
            .into_iter()
            .map(|mention| (mention.label, mention.token, mention.mention))
            .collect();
    }

    pub(crate) fn merge_local_drafts(&mut self, from: &ChatId, into: &ChatId) -> (Option<ChatDraft>, Option<ChatDraft>) {
        let source = self.composer.draft_entries.remove(from);
        let target = self.composer.draft_entries.remove(into);
        let mut merged = target.or_else(|| {
            self.composer.drafts.get(into).map(|text| ChatDraft {
                text: text.clone(),
                ..ChatDraft::default()
            })
        });
        self.composer.drafts.remove(from);
        self.composer.drafts.remove(into);
        if let Some(source) = source.clone() {
            match merged.as_mut() {
                Some(target) => {
                    if target.text.is_empty() {
                        target.text = source.text;
                    } else if !source.text.is_empty() {
                        target.text = format!("{}\n{}", target.text, source.text);
                    }
                    if target.reply.is_none() {
                        target.reply = source.reply;
                    }
                    for mention in source.mentions {
                        if !target.mentions.iter().any(|existing| existing.token == mention.token) {
                            target.mentions.push(mention);
                        }
                    }
                    target.updated_at = target.updated_at.max(source.updated_at);
                }
                None => merged = Some(source),
            }
        }
        if let Some(draft) = &merged {
            if draft.has_text() {
                self.composer.drafts.insert(into.clone(), draft.text.clone());
            }
            self.composer.draft_entries.insert(into.clone(), draft.clone());
        }
        for (chat_id, draft) in &mut self.composer.draft_entries {
            if let Some(reply) = draft.reply.as_mut()
                && reply.remote_jid.as_ref() == Some(from)
            {
                reply.remote_jid = (chat_id != into).then(|| into.clone());
            }
        }
        self.bump_chats_version();
        (source, self.composer.draft_entries.get(into).cloned())
    }
}
