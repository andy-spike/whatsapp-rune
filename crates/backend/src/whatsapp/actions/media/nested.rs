use super::*;

pub(super) fn nested_downloadable(base: &wa::Message) -> Option<&dyn Downloadable> {
    if let Some(product) = base.product_message.as_option() {
        let image = product.product.as_option()?.product_image.as_option()?;
        return Some(image);
    }
    if let Some(buttons) = base.buttons_message.as_option() {
        return match buttons.header.as_ref()? {
            wa::message::buttons_message::Header::ImageMessage(image) => Some(image.as_ref()),
            wa::message::buttons_message::Header::VideoMessage(video) => Some(video.as_ref()),
            wa::message::buttons_message::Header::DocumentMessage(document) => {
                Some(document.as_ref())
            }
            _ => None,
        };
    }
    if let Some(template) = base.template_message.as_option() {
        if let Some(hydrated) = template.hydrated_template.as_option() {
            return hydrated_title_downloadable(&hydrated.title);
        }
        return match template.format.as_ref()? {
            wa::message::template_message::Format::HydratedFourRowTemplate(template) => {
                hydrated_title_downloadable(&template.title)
            }
            wa::message::template_message::Format::InteractiveMessageTemplate(inner) => {
                interactive_downloadable(inner)
            }
            wa::message::template_message::Format::FourRowTemplate(_) => None,
            _ => None,
        };
    }
    if let Some(interactive) = base.interactive_message.as_option() {
        return interactive_downloadable(interactive);
    }
    None
}

pub(super) fn interactive_downloadable(
    message: &wa::message::InteractiveMessage,
) -> Option<&dyn Downloadable> {
    if let Some(header) = message.header.as_option()
        && let Some(media) = header.media.as_ref()
    {
        match media {
            wa::message::interactive_message::header::Media::ImageMessage(image) => {
                return Some(image.as_ref());
            }
            wa::message::interactive_message::header::Media::VideoMessage(video) => {
                return Some(video.as_ref());
            }
            wa::message::interactive_message::header::Media::DocumentMessage(document) => {
                return Some(document.as_ref());
            }
            _ => {}
        }
    }
    if let Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(carousel)) =
        &message.interactive_message
    {
        return carousel.cards.iter().find_map(interactive_downloadable);
    }
    None
}

pub(super) fn hydrated_title_downloadable(
    title: &Option<wa::message::template_message::hydrated_four_row_template::Title>,
) -> Option<&dyn Downloadable> {
    match title.as_ref()? {
        wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(image) => {
            Some(image.as_ref())
        }
        wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(video) => {
            Some(video.as_ref())
        }
        wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
            document,
        ) => Some(document.as_ref()),
        _ => None,
    }
}

pub(super) fn patch_interactive_direct_path(
    message: &mut wa::message::InteractiveMessage,
    direct_path: &str,
) -> bool {
    if let Some(header) = message.header.as_option_mut()
        && let Some(media) = header.media.as_mut()
    {
        match media {
            wa::message::interactive_message::header::Media::ImageMessage(image) => {
                image.direct_path = Some(direct_path.to_owned());
                image.url = None;
                image.static_url = None;
                image.file_enc_sha256 = None;
                return true;
            }
            wa::message::interactive_message::header::Media::VideoMessage(video) => {
                video.direct_path = Some(direct_path.to_owned());
                video.url = None;
                video.static_url = None;
                video.file_enc_sha256 = None;
                return true;
            }
            wa::message::interactive_message::header::Media::DocumentMessage(document) => {
                document.direct_path = Some(direct_path.to_owned());
                document.url = None;
                document.file_enc_sha256 = None;
                return true;
            }
            _ => {}
        }
    }
    if let Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(carousel)) =
        message.interactive_message.as_mut()
    {
        return carousel
            .cards
            .iter_mut()
            .any(|card| patch_interactive_direct_path(card, direct_path));
    }
    false
}

pub(super) fn patch_template_direct_path(
    message: &mut wa::message::TemplateMessage,
    direct_path: &str,
) -> bool {
    if let Some(hydrated) = message.hydrated_template.as_option_mut()
        && let Some(title) = hydrated.title.as_mut()
    {
        {
            match title {
                wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(
                    image,
                ) => {
                    image.direct_path = Some(direct_path.to_owned());
                    image.url = None;
                    image.static_url = None;
                    image.file_enc_sha256 = None;
                    return true;
                }
                wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(
                    video,
                ) => {
                    video.direct_path = Some(direct_path.to_owned());
                    video.url = None;
                    video.static_url = None;
                    video.file_enc_sha256 = None;
                    return true;
                }
                wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
                    document,
                ) => {
                    document.direct_path = Some(direct_path.to_owned());
                    document.url = None;
                    document.file_enc_sha256 = None;
                    return true;
                }
                _ => {}
            }
        }
    }
    if let Some(wa::message::template_message::Format::HydratedFourRowTemplate(template)) =
        message.format.as_mut()
        && let Some(title) = template.title.as_mut()
    {
        match title {
            wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(
                image,
            ) => {
                image.direct_path = Some(direct_path.to_owned());
                image.url = None;
                image.static_url = None;
                image.file_enc_sha256 = None;
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(
                video,
            ) => {
                video.direct_path = Some(direct_path.to_owned());
                video.url = None;
                video.static_url = None;
                video.file_enc_sha256 = None;
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
                document,
            ) => {
                document.direct_path = Some(direct_path.to_owned());
                document.url = None;
                document.file_enc_sha256 = None;
                return true;
            }
            _ => {}
        }
    }
    false
}

pub(super) fn patch_interactive_media_key(
    message: &mut wa::message::InteractiveMessage,
    media_key: &[u8; 32],
) -> bool {
    if let Some(header) = message.header.as_option_mut()
        && let Some(media) = header.media.as_mut()
    {
        match media {
            wa::message::interactive_message::header::Media::ImageMessage(image) => {
                image.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::interactive_message::header::Media::VideoMessage(video) => {
                video.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::interactive_message::header::Media::DocumentMessage(document) => {
                document.media_key = Some(media_key.to_vec());
                return true;
            }
            _ => {}
        }
    }
    if let Some(wa::message::interactive_message::InteractiveMessage::CarouselMessage(carousel)) =
        message.interactive_message.as_mut()
    {
        return carousel
            .cards
            .iter_mut()
            .any(|card| patch_interactive_media_key(card, media_key));
    }
    false
}

pub(super) fn patch_template_media_key(
    message: &mut wa::message::TemplateMessage,
    media_key: &[u8; 32],
) -> bool {
    if let Some(hydrated) = message.hydrated_template.as_option_mut()
        && let Some(title) = hydrated.title.as_mut()
    {
        match title {
            wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(
                image,
            ) => {
                image.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(
                video,
            ) => {
                video.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
                document,
            ) => {
                document.media_key = Some(media_key.to_vec());
                return true;
            }
            _ => {}
        }
    }
    if let Some(wa::message::template_message::Format::HydratedFourRowTemplate(template)) =
        message.format.as_mut()
        && let Some(title) = template.title.as_mut()
    {
        match title {
            wa::message::template_message::hydrated_four_row_template::Title::ImageMessage(
                image,
            ) => {
                image.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::VideoMessage(
                video,
            ) => {
                video.media_key = Some(media_key.to_vec());
                return true;
            }
            wa::message::template_message::hydrated_four_row_template::Title::DocumentMessage(
                document,
            ) => {
                document.media_key = Some(media_key.to_vec());
                return true;
            }
            _ => {}
        }
    }
    false
}
