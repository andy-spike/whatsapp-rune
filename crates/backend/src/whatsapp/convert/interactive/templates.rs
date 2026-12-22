use super::*;
use crate::domain::{InteractiveAction, InteractiveCard, InteractiveHeader, InteractiveSource};

fn hsm_text(message: &wa::message::HighlyStructuredMessage) -> Option<String> {
    clean(&message.fallback_lg)
        .or_else(|| clean(&message.fallback_lc))
        .or_else(|| {
            message
                .params
                .iter()
                .find_map(|param| clean(&Some(param.clone())))
        })
}

pub(super) fn template_cards(message: &wa::message::TemplateMessage) -> Vec<InteractiveCard> {
    if let Some(hydrated) = message.hydrated_template.as_option() {
        return vec![hydrated_template_card(hydrated)];
    }
    match message.format.as_ref() {
        Some(wa::message::template_message::Format::HydratedFourRowTemplate(template)) => {
            vec![hydrated_template_card(template)]
        }
        Some(wa::message::template_message::Format::InteractiveMessageTemplate(inner)) => {
            interactive_cards(inner)
        }
        Some(wa::message::template_message::Format::FourRowTemplate(template)) => {
            vec![four_row_card(template)]
        }
        None => vec![InteractiveCard::default()],
        _ => vec![InteractiveCard::default()],
    }
}

fn hydrated_title_header(
    title: &Option<wa::message::template_message::hydrated_four_row_template::Title>,
) -> InteractiveHeader {
    match title.as_ref() {
        Some(
            wa::message::template_message::hydrated_four_row_template::Title::HydratedTitleText(
                text,
            ),
        ) => clean(&Some(text.clone()))
            .map(InteractiveHeader::Text)
            .unwrap_or_default(),
        Some(wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(
            image,
        )) => InteractiveHeader::Image {
            media: image_media(image),
        },
        Some(wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(
            video,
        )) => InteractiveHeader::Video {
            media: video_media(video),
        },
        Some(
            wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
                document,
            ),
        ) => InteractiveHeader::Document {
            media: document_media(document),
            file_name: document_file_name(document),
        },
        Some(
            wa::message::template_message::hydrated_four_row_template::Title::LocationMessage(
                location,
            ),
        ) => InteractiveHeader::Text(location_text(location)),
        None => InteractiveHeader::None,
        _ => InteractiveHeader::None,
    }
}

fn hydrated_template_card(
    template: &wa::message::template_message::HydratedFourRowTemplate,
) -> InteractiveCard {
    let actions = template
        .hydrated_buttons
        .iter()
        .enumerate()
        .map(|(position, button)| {
            let index = button.index.or(Some(position as u32));
            match button.hydrated_button.as_ref() {
                Some(wa::hydrated_template_button::HydratedButton::QuickReplyButton(quick)) => {
                    let label = clean(&quick.display_text)
                        .or_else(|| clean(&quick.id))
                        .unwrap_or_else(|| "Reply".to_owned());
                    let id = clean(&quick.id).unwrap_or_default();
                    if id.is_empty() {
                        InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        }
                    } else {
                        InteractiveAction::QuickReply {
                            id,
                            label,
                            params_json: None,
                            index,
                        }
                    }
                }
                Some(wa::hydrated_template_button::HydratedButton::UrlButton(button)) => {
                    let label =
                        clean(&button.display_text).unwrap_or_else(|| "Open link".to_owned());
                    match clean(&button.url).and_then(|url| safe_http_url(&url)) {
                        Some(url) => InteractiveAction::OpenUrl { label, url },
                        None => InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        },
                    }
                }
                Some(wa::hydrated_template_button::HydratedButton::CallButton(button)) => {
                    let label = clean(&button.display_text).unwrap_or_else(|| "Call".to_owned());
                    match clean(&button.phone_number) {
                        Some(phone) => InteractiveAction::CallPhone { label, phone },
                        None => InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        },
                    }
                }
                None => InteractiveAction::Unsupported {
                    label: "Continue on your phone".to_owned(),
                },
                _ => InteractiveAction::Unsupported {
                    label: "Continue on your phone".to_owned(),
                },
            }
        })
        .collect();
    InteractiveCard {
        header: hydrated_title_header(&template.title),
        body: clean(&template.hydrated_content_text),
        footer: clean(&template.hydrated_footer_text),
        actions,
        source: InteractiveSource::Template,
    }
}

fn four_row_card(template: &wa::message::template_message::FourRowTemplate) -> InteractiveCard {
    let header = match template.title.as_ref() {
        Some(wa::message::template_message::four_row_template::Title::HighlyStructuredMessage(
            hsm,
        )) => hsm_text(hsm.as_ref())
            .map(InteractiveHeader::Text)
            .unwrap_or_default(),
        Some(wa::message::template_message::four_row_template::Title::ImageMessage(image)) => {
            InteractiveHeader::Image {
                media: image_media(image),
            }
        }
        Some(wa::message::template_message::four_row_template::Title::VideoMessage(video)) => {
            InteractiveHeader::Video {
                media: video_media(video),
            }
        }
        Some(wa::message::template_message::four_row_template::Title::DocumentMessage(
            document,
        )) => InteractiveHeader::Document {
            media: document_media(document),
            file_name: document_file_name(document),
        },
        Some(wa::message::template_message::four_row_template::Title::LocationMessage(
            location,
        )) => InteractiveHeader::Text(location_text(location)),
        None => InteractiveHeader::None,
        _ => InteractiveHeader::None,
    };
    let actions = template
        .buttons
        .iter()
        .enumerate()
        .map(|(position, button)| {
            let index = button.index.or(Some(position as u32));
            match button.button.as_ref() {
                Some(wa::template_button::Button::QuickReplyButton(quick)) => {
                    let label = quick
                        .display_text
                        .as_option()
                        .and_then(hsm_text)
                        .or_else(|| clean(&quick.id))
                        .unwrap_or_else(|| "Reply".to_owned());
                    let id = clean(&quick.id).unwrap_or_default();
                    if id.is_empty() {
                        InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        }
                    } else {
                        InteractiveAction::QuickReply {
                            id,
                            label,
                            params_json: None,
                            index,
                        }
                    }
                }
                Some(wa::template_button::Button::UrlButton(button)) => {
                    let label = button
                        .display_text
                        .as_option()
                        .and_then(hsm_text)
                        .unwrap_or_else(|| "Open link".to_owned());
                    let url = button
                        .url
                        .as_option()
                        .and_then(hsm_text)
                        .and_then(|url| safe_http_url(url.as_str()));
                    match url {
                        Some(url) => InteractiveAction::OpenUrl { label, url },
                        None => InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        },
                    }
                }
                Some(wa::template_button::Button::CallButton(button)) => {
                    let label = button
                        .display_text
                        .as_option()
                        .and_then(hsm_text)
                        .unwrap_or_else(|| "Call".to_owned());
                    match button.phone_number.as_option().and_then(hsm_text) {
                        Some(phone) => InteractiveAction::CallPhone { label, phone },
                        None => InteractiveAction::Unsupported {
                            label: "Continue on your phone".to_owned(),
                        },
                    }
                }
                None => InteractiveAction::Unsupported {
                    label: "Continue on your phone".to_owned(),
                },
                _ => InteractiveAction::Unsupported {
                    label: "Continue on your phone".to_owned(),
                },
            }
        })
        .collect();
    InteractiveCard {
        header,
        body: template.content.as_option().and_then(hsm_text),
        footer: template.footer.as_option().and_then(hsm_text),
        actions,
        source: InteractiveSource::Template,
    }
}
