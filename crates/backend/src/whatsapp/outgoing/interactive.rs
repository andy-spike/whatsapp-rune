use super::*;
use crate::domain::{InteractiveAction, InteractiveSource, MessageKind};

pub fn respond(
    core: &Core,
    chat: &ChatId,
    message_id: &MessageId,
    card_index: usize,
    action_index: usize,
    row_id: Option<&str>,
) -> Option<Delivery> {
    let chat = core.resolve_merged(chat);
    let original = match core.get_message(&chat, message_id) {
        Some(message) if !message.deleted => message,
        _ => {
            core.error(Some(chat), "That option is no longer available");
            return None;
        }
    };
    let MessageKind::Interactive { cards } = &original.kind else {
        core.error(Some(chat), "That message is no longer available");
        return None;
    };
    let Some(card) = cards.get(card_index) else {
        core.error(Some(chat), "That option is no longer available");
        return None;
    };
    let Some(action) = card.actions.get(action_index) else {
        core.error(Some(chat), "That option is no longer available");
        return None;
    };
    let context = reply_context(core, &chat, Some(message_id), None);
    let (message, label) = match action {
        InteractiveAction::QuickReply {
            id,
            label,
            params_json,
            index,
        } => {
            let Some(message) = quick_reply_message(
                &card.source,
                cards.len() > 1,
                card_index,
                action_index,
                id,
                label,
                params_json.as_deref(),
                *index,
                context,
            ) else {
                core.error(Some(chat), "That option is no longer available");
                return None;
            };
            (message, label.clone())
        }
        InteractiveAction::SelectFromList { sections, .. } => {
            let Some(row_id) = row_id else {
                core.error(Some(chat), "Pick an option from the list");
                return None;
            };
            let row = sections
                .iter()
                .flat_map(|section| section.rows.iter())
                .find(|row| row.id == row_id);
            let Some(row) = row else {
                core.error(Some(chat), "That option is no longer available");
                return None;
            };
            let mut response = wa::message::ListResponseMessage::default();
            response.title = Some(row.title.clone());
            response.description = row.description.clone();
            response.list_type = Some(wa::message::list_response_message::ListType::SINGLE_SELECT);
            let mut reply = wa::message::list_response_message::SingleSelectReply::default();
            reply.selected_row_id = Some(row.id.clone());
            response.single_select_reply = MessageField::some(reply);
            if let Some(context) = context.clone() {
                response.context_info = MessageField::some(context);
            }
            let mut message = wa::Message::default();
            message.list_response_message = MessageField::some(response);
            (message, row.title.clone())
        }
        InteractiveAction::OpenUrl { .. }
        | InteractiveAction::CallPhone { .. }
        | InteractiveAction::CopyCode { .. }
        | InteractiveAction::Unsupported { .. } => {
            return None;
        }
    };
    let item = pending(
        core,
        &chat,
        MessageKind::Text(label),
        Some(message_id),
        None,
    );
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
    })
}

#[allow(clippy::too_many_arguments)]
fn quick_reply_message(
    source: &InteractiveSource,
    carousel: bool,
    card_index: usize,
    action_index: usize,
    id: &str,
    label: &str,
    params_json: Option<&str>,
    button_index: Option<u32>,
    context: Option<wa::ContextInfo>,
) -> Option<wa::Message> {
    let context_field = context.map_or_else(MessageField::none, MessageField::some);
    let mut message = wa::Message::default();
    match source {
        InteractiveSource::Buttons => {
            let mut response = wa::message::ButtonsResponseMessage::default();
            response.selected_button_id = Some(id.to_owned());
            response.r#type = Some(wa::message::buttons_response_message::Type::DISPLAY_TEXT);
            response.response = Some(
                wa::message::buttons_response_message::Response::SelectedDisplayText(
                    label.to_owned(),
                ),
            );
            response.context_info = context_field;
            message.buttons_response_message = MessageField::some(response);
        }
        InteractiveSource::List => {
            let mut response = wa::message::ListResponseMessage::default();
            response.title = Some(label.to_owned());
            response.list_type = Some(wa::message::list_response_message::ListType::SINGLE_SELECT);
            let mut reply = wa::message::list_response_message::SingleSelectReply::default();
            reply.selected_row_id = Some(id.to_owned());
            response.single_select_reply = MessageField::some(reply);
            response.context_info = context_field;
            message.list_response_message = MessageField::some(response);
        }
        InteractiveSource::Template => {
            let mut response = wa::message::TemplateButtonReplyMessage::default();
            response.selected_id = Some(id.to_owned());
            response.selected_display_text = Some(label.to_owned());
            response.context_info = context_field;
            response.selected_index = Some(button_index.unwrap_or(action_index as u32));
            response.selected_carousel_card_index = carousel.then_some(card_index as u32);
            message.template_button_reply_message = MessageField::some(response);
        }
        InteractiveSource::NativeFlow { version } => {
            let mut response = wa::message::InteractiveResponseMessage::default();
            let mut body = wa::message::interactive_response_message::Body::default();
            body.text = Some(label.to_owned());
            body.format = Some(wa::message::interactive_response_message::body::Format::DEFAULT);
            response.body = MessageField::some(body);
            response.context_info = context_field;
            let mut native =
                wa::message::interactive_response_message::NativeFlowResponseMessage::default();
            native.name = Some(id.to_owned());
            native.params_json = Some(params_json.unwrap_or("{}").to_owned());
            native.version = Some(*version);
            response.interactive_response_message = Some(
                wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
                    Box::new(native),
                ),
            );
            message.interactive_response_message = MessageField::some(response);
        }
        InteractiveSource::Carousel | InteractiveSource::None => return None,
    }
    Some(message)
}
