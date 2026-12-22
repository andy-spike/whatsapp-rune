use super::*;
use crate::domain::{
    InteractiveAction, InteractiveCard, InteractiveHeader, InteractiveListRow,
    InteractiveListSection, InteractiveSource, OrderCard, Price, ProductCard, safe_http_url,
};

mod native;
mod templates;

use native::{json_string, native_flow_action};
use serde_json::Value;
use templates::template_cards;

pub fn kind_of(base: &wa::Message) -> Option<MessageKind> {
    if let Some(message) = base.buttons_message.as_option() {
        return Some(MessageKind::Interactive {
            cards: vec![buttons_card(message)],
        });
    }
    if let Some(message) = base.list_message.as_option() {
        return Some(MessageKind::Interactive {
            cards: vec![list_card(message)],
        });
    }
    if let Some(message) = base.template_message.as_option() {
        return Some(MessageKind::Interactive {
            cards: template_cards(message),
        });
    }
    if let Some(message) = base.interactive_message.as_option() {
        return Some(MessageKind::Interactive {
            cards: interactive_cards(message),
        });
    }
    if let Some(message) = base.product_message.as_option() {
        return Some(MessageKind::Product(Box::new(product_card(message))));
    }
    if let Some(message) = base.order_message.as_option() {
        return Some(MessageKind::Order(order_card(message)));
    }
    response_kind(base)
}

pub fn thumbnail(base: &wa::Message) -> Option<&[u8]> {
    if let Some(message) = base.buttons_message.as_option() {
        return match message.header.as_ref()? {
            wa::message::buttons_message::Header::ImageMessage(image) => {
                non_empty_bytes(&image.jpeg_thumbnail)
            }
            wa::message::buttons_message::Header::VideoMessage(video) => {
                non_empty_bytes(&video.jpeg_thumbnail)
            }
            _ => None,
        };
    }
    if let Some(message) = base.interactive_message.as_option() {
        return interactive_thumbnail(message);
    }
    if let Some(message) = base.template_message.as_option() {
        if let Some(hydrated) = message.hydrated_template.as_option() {
            return template_title_thumbnail(&hydrated.title);
        }
        return match message.format.as_ref()? {
            wa::message::template_message::Format::HydratedFourRowTemplate(template) => {
                template_title_thumbnail(&template.title)
            }
            wa::message::template_message::Format::InteractiveMessageTemplate(inner) => {
                interactive_thumbnail(inner)
            }
            wa::message::template_message::Format::FourRowTemplate(_) => None,
            _ => None,
        };
    }
    if let Some(message) = base.product_message.as_option() {
        let image = message.product.as_option()?.product_image.as_option()?;
        return non_empty_bytes(&image.jpeg_thumbnail);
    }
    if let Some(message) = base.order_message.as_option() {
        return non_empty_bytes(&message.thumbnail);
    }
    None
}

fn non_empty_bytes(bytes: &Option<Vec<u8>>) -> Option<&[u8]> {
    bytes.as_deref().filter(|bytes| !bytes.is_empty())
}

fn interactive_thumbnail(message: &wa::message::InteractiveMessage) -> Option<&[u8]> {
    if let Some(thumb) = interactive_header_thumbnail(message.header.as_option()) {
        return Some(thumb);
    }
    if let Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(carousel)) =
        &message.interactive_message
    {
        return carousel.cards.iter().find_map(interactive_thumbnail);
    }
    None
}

fn interactive_header_thumbnail(
    header: Option<&wa::message::interactive_message::Header>,
) -> Option<&[u8]> {
    match header?.media.as_ref()? {
        wa::message::interactive_message::header::Media::ImageMessage(image) => {
            non_empty_bytes(&image.jpeg_thumbnail)
        }
        wa::message::interactive_message::header::Media::VideoMessage(video) => {
            non_empty_bytes(&video.jpeg_thumbnail)
        }
        wa::message::interactive_message::header::Media::JpegThumbnail(bytes) => {
            (!bytes.is_empty()).then_some(bytes.as_slice())
        }
        _ => None,
    }
}

fn template_title_thumbnail(
    title: &Option<wa::message::template_message::hydrated_four_row_template::Title>,
) -> Option<&[u8]> {
    match title.as_ref()? {
        wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(image) => {
            non_empty_bytes(&image.jpeg_thumbnail)
        }
        wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(video) => {
            non_empty_bytes(&video.jpeg_thumbnail)
        }
        _ => None,
    }
}

fn clean(text: &Option<String>) -> Option<String> {
    text.as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn image_media(image: &wa::message::ImageMessage) -> MediaMeta {
    media(
        &image.mimetype,
        image.file_length,
        image.width,
        image.height,
        &image.direct_path,
    )
}

fn video_media(video: &wa::message::VideoMessage) -> MediaMeta {
    media(
        &video.mimetype,
        video.file_length,
        video.width,
        video.height,
        &video.direct_path,
    )
}

fn document_media(document: &wa::message::DocumentMessage) -> MediaMeta {
    media(
        &document.mimetype,
        document.file_length,
        None,
        None,
        &document.direct_path,
    )
}

fn document_file_name(document: &wa::message::DocumentMessage) -> String {
    clean(&document.file_name)
        .or_else(|| clean(&document.title))
        .unwrap_or_else(|| "Document".to_owned())
}

fn location_text(location: &wa::message::LocationMessage) -> String {
    let parts: Vec<String> = [
        clean(&location.name),
        clean(&location.address),
        Some(format!(
            "{:.5}, {:.5}",
            location.degrees_latitude.unwrap_or(0.0),
            location.degrees_longitude.unwrap_or(0.0)
        )),
    ]
    .into_iter()
    .flatten()
    .collect();
    parts.join("\n")
}

fn buttons_card(message: &wa::message::ButtonsMessage) -> InteractiveCard {
    let header = match message.header.as_ref() {
        Some(wa::message::buttons_message::Header::Text(text)) => clean(&Some(text.clone()))
            .map(InteractiveHeader::Text)
            .unwrap_or_default(),
        Some(wa::message::buttons_message::Header::ImageMessage(image)) => {
            InteractiveHeader::Image {
                media: image_media(image),
            }
        }
        Some(wa::message::buttons_message::Header::VideoMessage(video)) => {
            InteractiveHeader::Video {
                media: video_media(video),
            }
        }
        Some(wa::message::buttons_message::Header::DocumentMessage(document)) => {
            InteractiveHeader::Document {
                media: document_media(document),
                file_name: document_file_name(document),
            }
        }
        Some(wa::message::buttons_message::Header::LocationMessage(location)) => {
            InteractiveHeader::Text(location_text(location))
        }
        None => InteractiveHeader::None,
        _ => InteractiveHeader::None,
    };
    let actions = message
        .buttons
        .iter()
        .map(|button| {
            let label = clean(
                &button
                    .button_text
                    .as_option()
                    .and_then(|text| text.display_text.clone()),
            );
            let fallback = label.clone();
            match button.r#type {
                Some(wa::message::buttons_message::button::Type::RESPONSE) => {
                    let id = clean(&button.button_id)
                        .or_else(|| label.clone())
                        .unwrap_or_default();
                    if id.is_empty() {
                        InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        }
                    } else {
                        InteractiveAction::QuickReply {
                            id,
                            label: label.unwrap_or_else(|| "Reply".to_owned()),
                            params_json: None,
                            index: None,
                        }
                    }
                }
                Some(wa::message::buttons_message::button::Type::NATIVE_FLOW) => {
                    let flow = button.native_flow_info.as_option();
                    native_flow_action(
                        flow.and_then(|info| info.name.as_deref()),
                        flow.and_then(|info| info.params_json.as_deref()),
                        fallback.as_deref(),
                    )
                }
                _ => {
                    if let Some(flow) = button.native_flow_info.as_option()
                        && (flow.name.is_some() || flow.params_json.is_some())
                    {
                        native_flow_action(
                            flow.name.as_deref(),
                            flow.params_json.as_deref(),
                            fallback.as_deref(),
                        )
                    } else {
                        InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        }
                    }
                }
            }
        })
        .collect();
    InteractiveCard {
        header,
        body: clean(&message.content_text),
        footer: clean(&message.footer_text),
        actions,
        source: InteractiveSource::Buttons,
    }
}

fn list_card(message: &wa::message::ListMessage) -> InteractiveCard {
    let sections: Vec<InteractiveListSection> = message
        .sections
        .iter()
        .map(|section| InteractiveListSection {
            title: clean(&section.title),
            rows: section
                .rows
                .iter()
                .filter_map(|row| {
                    let id = clean(&row.row_id)?;
                    let title = clean(&row.title).unwrap_or_else(|| id.clone());
                    Some(InteractiveListRow {
                        id,
                        title,
                        description: clean(&row.description),
                    })
                })
                .collect(),
        })
        .filter(|section| !section.rows.is_empty() || section.title.is_some())
        .collect();
    let actions = if sections.iter().any(|section| !section.rows.is_empty()) {
        vec![InteractiveAction::SelectFromList {
            label: clean(&message.button_text).unwrap_or_else(|| "Select an option".to_owned()),
            sections,
        }]
    } else if message.product_list_info.is_set() {
        vec![InteractiveAction::Unsupported {
            label: "Continue on your phone".to_owned(),
        }]
    } else {
        Vec::new()
    };
    InteractiveCard {
        header: clean(&message.title)
            .map(InteractiveHeader::Text)
            .unwrap_or_default(),
        body: clean(&message.description),
        footer: clean(&message.footer_text),
        actions,
        source: InteractiveSource::List,
    }
}

fn interactive_header(
    header: Option<&wa::message::interactive_message::Header>,
) -> InteractiveHeader {
    let Some(header) = header else {
        return InteractiveHeader::None;
    };
    if let Some(media_value) = header.media.as_ref() {
        match media_value {
            wa::message::interactive_message::header::Media::ImageMessage(image) => {
                return InteractiveHeader::Image {
                    media: image_media(image),
                };
            }
            wa::message::interactive_message::header::Media::VideoMessage(video) => {
                return InteractiveHeader::Video {
                    media: video_media(video),
                };
            }
            wa::message::interactive_message::header::Media::DocumentMessage(document) => {
                return InteractiveHeader::Document {
                    media: document_media(document),
                    file_name: document_file_name(document),
                };
            }
            wa::message::interactive_message::header::Media::LocationMessage(location) => {
                return InteractiveHeader::Text(location_text(location));
            }
            wa::message::interactive_message::header::Media::ProductMessage(product) => {
                if let Some(snapshot) = product.product.as_option()
                    && let Some(title) = clean(&snapshot.title)
                {
                    return InteractiveHeader::Text(title);
                }
            }
            wa::message::interactive_message::header::Media::JpegThumbnail(_) => {}
            _ => {}
        }
    }
    let title = clean(&header.title);
    let subtitle = clean(&header.subtitle);
    match (title, subtitle) {
        (Some(title), Some(subtitle)) => InteractiveHeader::Text(format!("{title}\n{subtitle}")),
        (Some(title), None) => InteractiveHeader::Text(title),
        (None, Some(subtitle)) => InteractiveHeader::Text(subtitle),
        (None, None) => InteractiveHeader::None,
    }
}

fn interactive_card(message: &wa::message::InteractiveMessage) -> InteractiveCard {
    let header = interactive_header(message.header.as_option());
    let body = message.body.as_option().and_then(|body| clean(&body.text));
    let footer = message
        .footer
        .as_option()
        .and_then(|footer| clean(&footer.text));
    match message.interactive_message.as_ref() {
        Some(wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(flow)) => {
            let actions = flow
                .buttons
                .iter()
                .map(|button| {
                    native_flow_action(
                        button.name.as_deref(),
                        button.button_params_json.as_deref(),
                        None,
                    )
                })
                .collect();
            InteractiveCard {
                header,
                body,
                footer,
                actions,
                source: InteractiveSource::NativeFlow {
                    version: flow.message_version.unwrap_or(1),
                },
            }
        }
        Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(_)) => {
            InteractiveCard {
                header,
                body,
                footer,
                actions: Vec::new(),
                source: InteractiveSource::Carousel,
            }
        }
        Some(
            wa::message::interactive_message::InteractiveMessage::ShopStorefrontMessage(_)
            | wa::message::interactive_message::InteractiveMessage::CollectionMessage(_),
        ) => InteractiveCard {
            header,
            body,
            footer,
            actions: vec![InteractiveAction::Unsupported {
                label: "Continue on your phone".to_owned(),
            }],
            source: InteractiveSource::None,
        },
        None => InteractiveCard {
            header,
            body,
            footer,
            actions: Vec::new(),
            source: InteractiveSource::None,
        },
        _ => InteractiveCard {
            header,
            body,
            footer,
            actions: Vec::new(),
            source: InteractiveSource::None,
        },
    }
}

fn interactive_cards(message: &wa::message::InteractiveMessage) -> Vec<InteractiveCard> {
    if let Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(carousel)) =
        &message.interactive_message
    {
        let mut cards = Vec::new();
        let envelope = interactive_card(message);
        if envelope.header != InteractiveHeader::None
            || envelope.body.is_some()
            || envelope.footer.is_some()
        {
            cards.push(envelope);
        }
        cards.extend(carousel.cards.iter().map(interactive_card));
        if cards.is_empty() {
            cards.push(InteractiveCard::default());
        }
        cards
    } else {
        vec![interactive_card(message)]
    }
}

fn product_card(message: &wa::message::ProductMessage) -> ProductCard {
    let snapshot = message.product.as_option();
    let snapshot_currency = snapshot.and_then(|product| clean(&product.currency_code));
    let price = snapshot.and_then(|product| {
        product.price_amount1000.map(|amount_1000| Price {
            amount_1000,
            currency: snapshot_currency.clone(),
        })
    });
    let sale_price = snapshot.and_then(|product| {
        product.sale_price_amount1000.map(|amount_1000| Price {
            amount_1000,
            currency: snapshot_currency.clone(),
        })
    });
    ProductCard {
        product_id: snapshot.and_then(|product| clean(&product.product_id)),
        title: snapshot.and_then(|product| clean(&product.title)),
        description: snapshot.and_then(|product| clean(&product.description)),
        price,
        sale_price,
        retailer_id: snapshot.and_then(|product| clean(&product.retailer_id)),
        url: snapshot
            .and_then(|product| clean(&product.url))
            .and_then(|url| safe_http_url(&url)),
        seller_jid: clean(&message.business_owner_jid),
        media: snapshot
            .and_then(|product| product.product_image.as_option())
            .map(image_media),
        body: clean(&message.body),
        footer: clean(&message.footer),
        image_count: snapshot.and_then(|product| product.product_image_count),
        catalog_title: message
            .catalog
            .as_option()
            .and_then(|catalog| clean(&catalog.title)),
    }
}

fn order_card(message: &wa::message::OrderMessage) -> OrderCard {
    OrderCard {
        order_id: clean(&message.order_id).unwrap_or_default(),
        title: clean(&message.order_title),
        message: clean(&message.message),
        item_count: message
            .item_count
            .and_then(|count| u32::try_from(count).ok()),
        total: message.total_amount1000.map(|amount_1000| Price {
            amount_1000,
            currency: clean(&message.total_currency_code),
        }),
        seller_jid: clean(&message.seller_jid),
        thumbnail_path: None,
    }
}

fn response_kind(base: &wa::Message) -> Option<MessageKind> {
    if let Some(response) = base.buttons_response_message.as_option() {
        let display = match response.response.as_ref() {
            Some(wa::message::buttons_response_message::Response::SelectedDisplayText(text)) => {
                clean(&Some(text.clone()))
            }
            None => None,
            _ => None,
        };
        let text = display
            .or_else(|| clean(&response.selected_button_id))
            .unwrap_or_else(|| "Selected an option".to_owned());
        return Some(MessageKind::Text(text));
    }
    if let Some(response) = base.list_response_message.as_option() {
        let selected = response
            .single_select_reply
            .as_option()
            .and_then(|reply| clean(&reply.selected_row_id));
        let text = clean(&response.title)
            .or(selected)
            .or_else(|| clean(&response.description))
            .unwrap_or_else(|| "Selected an option".to_owned());
        return Some(MessageKind::Text(text));
    }
    if let Some(response) = base.template_button_reply_message.as_option() {
        let text = clean(&response.selected_display_text)
            .or_else(|| clean(&response.selected_id))
            .unwrap_or_else(|| "Selected an option".to_owned());
        return Some(MessageKind::Text(text));
    }
    if let Some(response) = base.interactive_response_message.as_option() {
        let body = response.body.as_option().and_then(|body| clean(&body.text));
        let native = match response.interactive_response_message.as_ref() {
            Some(
                wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
                    native,
                ),
            ) => Some(native),
            None => None,
            _ => None,
        };
        let params = native
            .and_then(|native| native.params_json.as_deref())
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .unwrap_or(Value::Null);
        let text = body
            .or_else(|| {
                json_string(
                    &params,
                    &["display_text", "displayText", "text", "title", "label"],
                )
            })
            .or_else(|| native.and_then(|native| clean(&native.name)))
            .unwrap_or_else(|| "Selected an option".to_owned());
        return Some(MessageKind::Text(text));
    }
    None
}
