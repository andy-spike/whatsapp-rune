use super::*;

pub struct LocationRequest {
    pub chat: ChatId,
    pub latitude: f64,
    pub longitude: f64,
    pub name: Option<String>,
    pub address: Option<String>,
    pub reply_to: Option<MessageId>,
    pub reply_chat: Option<ChatId>,
}

pub fn location(core: &Core, request: LocationRequest) -> Option<Delivery> {
    let LocationRequest {
        chat,
        latitude,
        longitude,
        name,
        address,
        reply_to,
        reply_chat,
    } = request;
    let Some(coords) = crate::domain::Coordinates::new(latitude, longitude) else {
        core.error(
            Some(chat),
            "Latitude must be between -90 and 90, longitude between -180 and 180.",
        );
        return None;
    };
    let name = name
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let address = address
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let mut location = wa::message::LocationMessage::default();
    location.degrees_latitude = Some(coords.latitude);
    location.degrees_longitude = Some(coords.longitude);
    location.name = name.clone();
    location.address = address.clone();
    if let Some(context) = reply_context(core, &chat, reply_to.as_ref(), reply_chat.as_ref()) {
        location.context_info = MessageField::some(context);
    }
    let mut message = wa::Message::default();
    message.location_message = MessageField::some(location);
    let item = pending(
        core,
        &chat,
        MessageKind::Location {
            latitude: coords.latitude,
            longitude: coords.longitude,
            name,
            address,
            live: false,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        },
        reply_to.as_ref(),
        reply_chat.as_ref(),
    );
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
        mode: DeliveryMode::Initial,
    })
}
