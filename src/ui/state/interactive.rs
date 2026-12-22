use super::*;
use crate::domain::{
    BusinessProfile, InteractiveAction, InteractiveListSection, MessageItem, MessageKind,
    OrderDetails, ProductCard, ReceiptState,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ListPickerState {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub card_index: usize,
    pub action_index: usize,
    pub label: String,
    pub sections: Vec<InteractiveListSection>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProductDialogState {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub sender_name: String,
    pub product: ProductCard,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderDialogPhase {
    Loading,
    Loaded(OrderDetails),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrderDialogState {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub order_id: String,
    pub title: Option<String>,
    pub phase: OrderDialogPhase,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Default, PartialEq)]
pub enum InteractiveModal {
    #[default]
    Closed,
    ListPick(ListPickerState),
    Product(ProductDialogState),
    Order(OrderDialogState),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CardKey {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub card_index: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CardAnswerPhase {
    #[default]
    Idle,
    Sending {
        action_index: usize,
        label: String,
        repeatable: bool,
        response_id: Option<MessageId>,
    },
    Answered {
        action_index: usize,
        label: String,
    },
    Failed,
}

impl CardAnswerPhase {
    pub fn is_locked(&self) -> bool {
        matches!(self, Self::Sending { .. } | Self::Answered { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed)
    }

    pub fn action_index(&self) -> Option<usize> {
        match self {
            Self::Sending { action_index, .. } | Self::Answered { action_index, .. } => {
                Some(*action_index)
            }
            Self::Idle | Self::Failed => None,
        }
    }

    pub fn is_sending(&self) -> bool {
        matches!(self, Self::Sending { .. })
    }

    pub fn step(&mut self, event: CardAnswerEvent) -> CardAnswerOutcome {
        let current = self.clone();
        match (current, event) {
            (
                Self::Idle | Self::Failed,
                CardAnswerEvent::Click {
                    action_index,
                    label,
                    repeatable,
                },
            ) => {
                *self = Self::Sending {
                    action_index,
                    label,
                    repeatable,
                    response_id: None,
                };
                CardAnswerOutcome::Send
            }
            (
                Self::Sending {
                    action_index,
                    label,
                    repeatable,
                    response_id,
                },
                CardAnswerEvent::ResponseCreated { response_id: created },
            ) => {
                if response_id.is_some() {
                    return CardAnswerOutcome::Unchanged;
                }
                *self = Self::Sending {
                    action_index,
                    label,
                    repeatable,
                    response_id: Some(created),
                };
                CardAnswerOutcome::Changed
            }
            (
                Self::Sending {
                    action_index,
                    label,
                    repeatable,
                    ..
                },
                CardAnswerEvent::Receipt { failed },
            ) => {
                if failed {
                    *self = Self::Failed;
                } else if repeatable {
                    *self = Self::Idle;
                } else {
                    *self = Self::Answered {
                        action_index,
                        label,
                    };
                }
                CardAnswerOutcome::Changed
            }
            (
                Self::Idle | Self::Failed,
                CardAnswerEvent::Restore {
                    answered: Some((action_index, label)),
                    ..
                },
            ) => {
                *self = Self::Answered {
                    action_index,
                    label,
                };
                CardAnswerOutcome::Changed
            }
            (Self::Idle, CardAnswerEvent::Restore { failed: true, .. }) => {
                *self = Self::Failed;
                CardAnswerOutcome::Changed
            }
            _ => CardAnswerOutcome::Unchanged,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CardAnswerEvent {
    Click {
        action_index: usize,
        label: String,
        repeatable: bool,
    },
    ResponseCreated {
        response_id: MessageId,
    },
    Receipt {
        failed: bool,
    },
    Restore {
        answered: Option<(usize, String)>,
        failed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAnswerOutcome {
    Unchanged,
    Changed,
    Send,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum InteractiveEvent {
    OpenList(ListPickerState),
    OpenProduct(ProductDialogState),
    OpenOrder(OrderDialogState),
    PickRow {
        row_id: String,
    },
    RetryOrder,
    OrderLoaded {
        chat: ChatId,
        message_id: MessageId,
        result: Result<OrderDetails, String>,
    },
    BusinessProfileLoaded {
        user: UserId,
        profile: Option<BusinessProfile>,
    },
    ClickQuickReply {
        chat: ChatId,
        message_id: MessageId,
        card_index: usize,
        action_index: usize,
        label: String,
    },
    CardResponse {
        key: CardKey,
        response_id: MessageId,
    },
    CardReceipt {
        chat: ChatId,
        message_ids: Vec<MessageId>,
        receipt: ReceiptState,
    },
    RestoreCard {
        key: CardKey,
        answered: Option<(usize, String)>,
        failed: bool,
    },
    FailUnacknowledged {
        chat: Option<ChatId>,
    },
    Close,
}

pub struct InteractiveUiState {
    pub modal: InteractiveModal,
    pub business_profiles: HashMap<UserId, Option<BusinessProfile>>,
    pub card_answers: HashMap<CardKey, CardAnswerPhase>,
}

impl Default for InteractiveUiState {
    fn default() -> Self {
        Self {
            modal: InteractiveModal::Closed,
            business_profiles: HashMap::new(),
            card_answers: HashMap::new(),
        }
    }
}

impl InteractiveUiState {
    pub fn modal_open(&self) -> bool {
        !matches!(self.modal, InteractiveModal::Closed)
    }

    pub fn business_profile(&self, user: &UserId) -> Option<&BusinessProfile> {
        self.business_profiles.get(user).and_then(Option::as_ref)
    }

    pub fn card_answer(
        &self,
        chat: &ChatId,
        message_id: &MessageId,
        card_index: usize,
    ) -> CardAnswerPhase {
        self.card_answers
            .get(&CardKey {
                chat: chat.clone(),
                message_id: message_id.clone(),
                card_index,
            })
            .cloned()
            .unwrap_or_default()
    }

    fn card_phase_mut(&mut self, key: &CardKey) -> &mut CardAnswerPhase {
        self.card_answers.entry(key.clone()).or_default()
    }

    pub fn step(&mut self, event: InteractiveEvent) -> Effect {
        match event {
            InteractiveEvent::OpenList(picker) => {
                self.modal = InteractiveModal::ListPick(picker);
                Effect::changed(true)
            }
            InteractiveEvent::OpenProduct(product) => {
                self.modal = InteractiveModal::Product(product);
                Effect::changed(true)
            }
            InteractiveEvent::OpenOrder(order) => {
                let command = UiCommand::LoadOrderDetails {
                    chat: order.chat.clone(),
                    message_id: order.message_id.clone(),
                };
                self.modal = InteractiveModal::Order(order);
                Effect::changed(true).command(command)
            }
            InteractiveEvent::PickRow { row_id } => {
                let InteractiveModal::ListPick(picker) = &self.modal else {
                    return Effect::none();
                };
                let Some(row) = picker
                    .sections
                    .iter()
                    .flat_map(|section| section.rows.iter())
                    .find(|row| row.id == row_id)
                else {
                    return Effect::none();
                };
                let key = CardKey {
                    chat: picker.chat.clone(),
                    message_id: picker.message_id.clone(),
                    card_index: picker.card_index,
                };
                let action_index = picker.action_index;
                let chat = picker.chat.clone();
                let message_id = picker.message_id.clone();
                let label = row.title.clone();
                if self
                    .card_phase_mut(&key)
                    .step(CardAnswerEvent::Click {
                        action_index,
                        label,
                        repeatable: true,
                    })
                    != CardAnswerOutcome::Send
                {
                    return Effect::none();
                }
                self.modal = InteractiveModal::Closed;
                Effect::changed(true).command(UiCommand::RespondInteractive {
                    chat,
                    message_id,
                    card_index: key.card_index,
                    action_index,
                    row_id: Some(row_id),
                })
            }
            InteractiveEvent::RetryOrder => {
                let InteractiveModal::Order(order) = &mut self.modal else {
                    return Effect::none();
                };
                let retrying = !matches!(order.phase, OrderDialogPhase::Loading);
                order.phase = OrderDialogPhase::Loading;
                let effect = Effect::changed(retrying);
                if retrying {
                    effect.command(UiCommand::LoadOrderDetails {
                        chat: order.chat.clone(),
                        message_id: order.message_id.clone(),
                    })
                } else {
                    effect
                }
            }
            InteractiveEvent::OrderLoaded {
                chat,
                message_id,
                result,
            } => {
                let InteractiveModal::Order(order) = &mut self.modal else {
                    return Effect::none();
                };
                if order.chat != chat || order.message_id != message_id {
                    return Effect::none();
                }
                let phase = match result {
                    Ok(details) => OrderDialogPhase::Loaded(details),
                    Err(error) => OrderDialogPhase::Failed(error),
                };
                let changed = order.phase != phase;
                order.phase = phase;
                Effect::changed(changed)
            }
            InteractiveEvent::BusinessProfileLoaded { user, profile } => {
                let changed = self.business_profiles.get(&user) != Some(&profile);
                self.business_profiles.insert(user, profile);
                Effect::changed(changed)
            }
            InteractiveEvent::ClickQuickReply {
                chat,
                message_id,
                card_index,
                action_index,
                label,
            } => {
                let key = CardKey {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    card_index,
                };
                if self
                    .card_phase_mut(&key)
                    .step(CardAnswerEvent::Click {
                        action_index,
                        label: label.clone(),
                        repeatable: false,
                    })
                    != CardAnswerOutcome::Send
                {
                    return Effect::none();
                }
                Effect::changed(true).command(UiCommand::RespondInteractive {
                    chat,
                    message_id,
                    card_index,
                    action_index,
                    row_id: None,
                })
            }
            InteractiveEvent::CardResponse { key, response_id } => {
                let changed = self
                    .card_phase_mut(&key)
                    .step(CardAnswerEvent::ResponseCreated { response_id })
                    == CardAnswerOutcome::Changed;
                Effect::changed(changed)
            }
            InteractiveEvent::CardReceipt {
                chat,
                message_ids,
                receipt,
            } => {
                let keys: Vec<CardKey> = self
                    .card_answers
                    .iter()
                    .filter_map(|(key, phase)| match phase {
                        CardAnswerPhase::Sending {
                            response_id: Some(response_id),
                            ..
                        } if key.chat == chat && message_ids.contains(response_id) => {
                            Some(key.clone())
                        }
                        _ => None,
                    })
                    .collect();
                let mut changed = false;
                for key in keys {
                    let outcome = self.card_answers.get_mut(&key).map(|phase| {
                        phase.step(CardAnswerEvent::Receipt {
                            failed: receipt == ReceiptState::Failed,
                        })
                    });
                    changed |= outcome == Some(CardAnswerOutcome::Changed);
                }
                Effect::changed(changed)
            }
            InteractiveEvent::RestoreCard {
                key,
                answered,
                failed,
            } => {
                let outcome = self.card_phase_mut(&key).step(CardAnswerEvent::Restore {
                    answered,
                    failed,
                });
                Effect::changed(outcome == CardAnswerOutcome::Changed)
            }
            InteractiveEvent::FailUnacknowledged { chat } => {
                let mut changed = false;
                for (key, phase) in &mut self.card_answers {
                    if chat.as_ref().is_none_or(|chat| &key.chat == chat)
                        && matches!(
                            phase,
                            CardAnswerPhase::Sending {
                                response_id: None,
                                ..
                            }
                        )
                    {
                        *phase = CardAnswerPhase::Failed;
                        changed = true;
                    }
                }
                Effect::changed(changed)
            }
            InteractiveEvent::Close => {
                let changed = self.modal_open();
                self.modal = InteractiveModal::Closed;
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn interactive_step(&mut self, event: InteractiveEvent) -> bool {
        let effect = self.interactive.step(event);
        self.apply_effect(effect)
    }

    pub fn open_list_picker(
        &mut self,
        chat: ChatId,
        message_id: MessageId,
        card_index: usize,
        action_index: usize,
        label: String,
        sections: Vec<InteractiveListSection>,
    ) {
        self.interactive_step(InteractiveEvent::OpenList(ListPickerState {
            chat,
            message_id,
            card_index,
            action_index,
            label,
            sections,
        }));
    }

    pub fn open_product_dialog(
        &mut self,
        chat: ChatId,
        message_id: MessageId,
        sender_name: String,
        product: ProductCard,
    ) {
        self.interactive_step(InteractiveEvent::OpenProduct(ProductDialogState {
            chat,
            message_id,
            sender_name,
            product,
        }));
    }

    pub fn open_order_dialog(
        &mut self,
        chat: ChatId,
        message_id: MessageId,
        order_id: String,
        title: Option<String>,
    ) {
        self.interactive_step(InteractiveEvent::OpenOrder(OrderDialogState {
            chat,
            message_id,
            order_id,
            title,
            phase: OrderDialogPhase::Loading,
        }));
    }

    pub fn close_interactive_modal(&mut self) {
        self.interactive_step(InteractiveEvent::Close);
    }

    pub fn retry_order(&mut self) {
        self.interactive_step(InteractiveEvent::RetryOrder);
    }
    pub fn note_response_message(&mut self, msg: &MessageItem) {
        if !msg.outgoing || msg.deleted {
            return;
        }
        let Some(reply) = msg.reply_to.as_ref() else {
            return;
        };
        let MessageKind::Text(label) = &msg.kind else {
            return;
        };
        let key = self.interactive.card_answers.iter().find_map(|(key, phase)| {
            match phase {
                CardAnswerPhase::Sending {
                    label: state_label,
                    response_id: None,
                    ..
                } if key.chat == msg.chat_id
                    && key.message_id == reply.message_id
                    && state_label == label =>
                {
                    Some(key.clone())
                }
                _ => None,
            }
        });
        if let Some(key) = key {
            self.interactive_step(InteractiveEvent::CardResponse {
                key,
                response_id: msg.id.clone(),
            });
        }
    }

    pub fn card_receipt_changed(
        &mut self,
        chat: &ChatId,
        message_ids: &[MessageId],
        receipt: ReceiptState,
    ) -> bool {
        self.interactive_step(InteractiveEvent::CardReceipt {
            chat: chat.clone(),
            message_ids: message_ids.to_vec(),
            receipt,
        })
    }

    pub fn fail_unacknowledged_card_answers(&mut self, chat: Option<&ChatId>) -> bool {
        self.interactive_step(InteractiveEvent::FailUnacknowledged {
            chat: chat.cloned(),
        })
    }

    pub fn apply_card_restores(&mut self, chat: &ChatId, messages: &[MessageItem]) {
        let events = card_restore_events(chat, messages);
        for event in events {
            self.interactive_step(event);
        }
    }
}

pub(crate) fn card_restore_events(chat: &ChatId, messages: &[MessageItem]) -> Vec<InteractiveEvent> {
    let originals: HashMap<&MessageId, &MessageItem> = messages
        .iter()
        .filter(|message| matches!(message.kind, MessageKind::Interactive { .. }))
        .map(|message| (&message.id, message))
        .collect();
    let mut events = Vec::new();
    for response in messages {
        if !response.outgoing || response.deleted {
            continue;
        }
        let Some(reply) = response.reply_to.as_ref() else {
            continue;
        };
        let MessageKind::Text(label) = &response.kind else {
            continue;
        };
        let Some(original) = originals.get(&reply.message_id) else {
            continue;
        };
        let MessageKind::Interactive { cards } = &original.kind else {
            continue;
        };
        let failed = response.receipt == ReceiptState::Failed;
        for (card_index, card) in cards.iter().enumerate() {
            let Some(action_index) = card.actions.iter().position(|action| {
                matches!(
                    action,
                    InteractiveAction::QuickReply { label: action_label, .. }
                        if action_label == label
                )
            }) else {
                continue;
            };
            let key = CardKey {
                chat: chat.clone(),
                message_id: original.id.clone(),
                card_index,
            };
            events.push(InteractiveEvent::RestoreCard {
                key,
                answered: (!failed).then(|| (action_index, label.clone())),
                failed,
            });
        }
    }
    events
}
