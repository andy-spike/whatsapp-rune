use super::*;
use crate::domain::{BusinessProfile, InteractiveListSection, OrderDetails, ProductCard};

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
    Close,
}

pub struct InteractiveUiState {
    pub modal: InteractiveModal,
    pub business_profiles: HashMap<UserId, Option<BusinessProfile>>,
}

impl Default for InteractiveUiState {
    fn default() -> Self {
        Self {
            modal: InteractiveModal::Closed,
            business_profiles: HashMap::new(),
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
                let command = UiCommand::RespondInteractive {
                    chat: picker.chat.clone(),
                    message_id: picker.message_id.clone(),
                    card_index: picker.card_index,
                    action_index: picker.action_index,
                    row_id: Some(row_id),
                };
                self.modal = InteractiveModal::Closed;
                Effect::changed(true).command(command)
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
}
