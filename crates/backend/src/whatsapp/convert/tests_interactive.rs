use whatsapp_rust::waproto::protobuf::MessageField;

use super::*;
use crate::domain::{
    InteractiveAction, InteractiveHeader, InteractiveSource, MessageKind, Price, safe_http_url,
    url_host,
};

fn classify_kind(message: &wa::Message) -> MessageKind {
    match classify(message) {
        Content::Message { kind, .. } => kind,
        other => panic!("expected message, got {other:?}"),
    }
}

fn interactive_cards(message: &wa::Message) -> Vec<crate::domain::InteractiveCard> {
    match classify_kind(message) {
        MessageKind::Interactive { cards } => cards,
        other => panic!("expected interactive, got {other:?}"),
    }
}

#[test]
fn buttons_message_normalizes_header_body_footer_and_actions() {
    let mut message = wa::message::ButtonsMessage::default();
    message.header = Some(wa::message::buttons_message::Header::Text(
        "Pick one".into(),
    ));
    message.content_text = Some("Choose an option below".into());
    message.footer_text = Some("Acme Coffee".into());
    let mut reply = wa::message::buttons_message::Button::default();
    reply.button_id = Some("yes-id".into());
    reply.r#type = Some(wa::message::buttons_message::button::Type::RESPONSE);
    let mut text = wa::message::buttons_message::button::ButtonText::default();
    text.display_text = Some("Yes, please".into());
    reply.button_text = MessageField::some(text);
    let mut flow = wa::message::buttons_message::Button::default();
    flow.r#type = Some(wa::message::buttons_message::button::Type::NATIVE_FLOW);
    let mut native = wa::message::buttons_message::button::NativeFlowInfo::default();
    native.name = Some("cta_copy".into());
    native.params_json = Some("{\"display_text\":\"Copy code\",\"copy_code\":\"ABC-123\"}".into());
    flow.native_flow_info = MessageField::some(native);
    let mut unknown = wa::message::buttons_message::Button::default();
    unknown.r#type = Some(wa::message::buttons_message::button::Type::NATIVE_FLOW);
    let mut unknown_native = wa::message::buttons_message::button::NativeFlowInfo::default();
    unknown_native.name = Some("open_webview".into());
    unknown_native.params_json = Some("{\"url\":\"https://example.invalid\"}".into());
    unknown.native_flow_info = MessageField::some(unknown_native);
    message.buttons = vec![reply, flow, unknown];
    let mut outer = wa::Message::default();
    outer.buttons_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.header, InteractiveHeader::Text("Pick one".into()));
    assert_eq!(card.body.as_deref(), Some("Choose an option below"));
    assert_eq!(card.footer.as_deref(), Some("Acme Coffee"));
    assert_eq!(card.source, InteractiveSource::Buttons);
    assert_eq!(
        card.actions[0],
        InteractiveAction::QuickReply {
            id: "yes-id".into(),
            label: "Yes, please".into(),
            params_json: None,
            index: None,
        }
    );
    assert_eq!(
        card.actions[1],
        InteractiveAction::CopyCode {
            label: "Copy code".into(),
            code: "ABC-123".into(),
        }
    );
    assert_eq!(
        card.actions[2],
        InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }
    );
    assert_eq!(classify_kind(&outer).preview(), "Choose an option below");
}

#[test]
fn buttons_image_header_uses_media_fields_and_thumbnail() {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.file_length = Some(1234);
    image.width = Some(640);
    image.height = Some(480);
    image.direct_path = Some("/v/header".into());
    image.file_sha256 = Some(vec![7; 32]);
    image.jpeg_thumbnail = Some(vec![1, 2, 3]);
    let mut message = wa::message::ButtonsMessage::default();
    message.header = Some(wa::message::buttons_message::Header::ImageMessage(
        Box::new(image),
    ));
    message.content_text = Some("Photo header".into());
    let mut outer = wa::Message::default();
    outer.buttons_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    let InteractiveHeader::Image { media } = &cards[0].header else {
        panic!("expected image header");
    };
    assert_eq!(media.mime_type, "image/jpeg");
    assert_eq!(media.size_bytes, Some(1234));
    assert_eq!((media.width, media.height), (Some(640), Some(480)));
    assert_eq!(media.remote_ref.as_deref(), Some("/v/header"));
    assert_eq!(thumbnail(&outer), Some(&[1u8, 2, 3][..]));
}

#[test]
fn list_message_builds_sections_and_select_action() {
    let mut message = wa::message::ListMessage::default();
    message.title = Some("Menu".into());
    message.description = Some("Pick a drink".into());
    message.button_text = Some("View menu".into());
    message.footer_text = Some("Acme Coffee".into());
    let mut section = wa::message::list_message::Section::default();
    section.title = Some("Hot".into());
    let mut row = wa::message::list_message::Row::default();
    row.row_id = Some("flat-white".into());
    row.title = Some("Flat white".into());
    row.description = Some("Double shot".into());
    let mut nameless = wa::message::list_message::Row::default();
    nameless.row_id = Some("missing-title".into());
    let mut no_id = wa::message::list_message::Row::default();
    no_id.title = Some("Ignored".into());
    section.rows = vec![row, nameless, no_id];
    message.sections = vec![section];
    let mut outer = wa::Message::default();
    outer.list_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.header, InteractiveHeader::Text("Menu".into()));
    assert_eq!(card.body.as_deref(), Some("Pick a drink"));
    assert_eq!(card.footer.as_deref(), Some("Acme Coffee"));
    assert_eq!(card.source, InteractiveSource::List);
    let InteractiveAction::SelectFromList { label, sections } = &card.actions[0] else {
        panic!("expected list action");
    };
    assert_eq!(label, "View menu");
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].rows.len(), 2);
    assert_eq!(sections[0].rows[1].title, "missing-title");
    assert_eq!(
        sections[0].rows[0].description.as_deref(),
        Some("Double shot")
    );
}

#[test]
fn list_product_list_without_rows_is_unsupported() {
    let mut info = wa::message::list_message::ProductListInfo::default();
    info.business_owner_jid = Some("15550001111@s.whatsapp.net".into());
    let mut message = wa::message::ListMessage::default();
    message.title = Some("Catalog".into());
    message.product_list_info = MessageField::some(info);
    let mut outer = wa::Message::default();
    outer.list_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    assert_eq!(
        cards[0].actions,
        vec![InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }]
    );
}

#[test]
fn template_message_hydrates_quick_reply_url_and_call_buttons() {
    let mut template = wa::message::template_message::HydratedFourRowTemplate::default();
    template.hydrated_content_text = Some("Autumn menu is here".into());
    template.hydrated_footer_text = Some("Reply to reserve".into());
    template.title = Some(
        wa::message::template_message::hydrated_four_row_template::Title::HydratedTitleText(
            "Seasonal".into(),
        ),
    );
    let mut quick = wa::HydratedTemplateButton::default();
    quick.index = Some(3);
    let mut quick_inner = wa::hydrated_template_button::HydratedQuickReplyButton::default();
    quick_inner.id = Some("reserve".into());
    quick_inner.display_text = Some("Reserve a table".into());
    quick.hydrated_button =
        Some(wa::hydrated_template_button::HydratedButton::QuickReplyButton(Box::new(quick_inner)));
    let mut url_button = wa::HydratedTemplateButton::default();
    let mut url_inner = wa::hydrated_template_button::HydratedURLButton::default();
    url_inner.display_text = Some("Open menu".into());
    url_inner.url = Some("https://menu.acme-coffee.example/autumn".into());
    url_button.hydrated_button = Some(wa::hydrated_template_button::HydratedButton::UrlButton(
        Box::new(url_inner),
    ));
    let mut bad_url = wa::HydratedTemplateButton::default();
    let mut bad_url_inner = wa::hydrated_template_button::HydratedURLButton::default();
    bad_url_inner.display_text = Some("Bad".into());
    bad_url_inner.url = Some("javascript:alert(1)".into());
    bad_url.hydrated_button = Some(wa::hydrated_template_button::HydratedButton::UrlButton(
        Box::new(bad_url_inner),
    ));
    let mut call = wa::HydratedTemplateButton::default();
    let mut call_inner = wa::hydrated_template_button::HydratedCallButton::default();
    call_inner.display_text = Some("Call shop".into());
    call_inner.phone_number = Some("+15550100123".into());
    call.hydrated_button = Some(wa::hydrated_template_button::HydratedButton::CallButton(
        Box::new(call_inner),
    ));
    template.hydrated_buttons = vec![quick, url_button, bad_url, call];
    let mut message = wa::message::TemplateMessage::default();
    message.hydrated_template = MessageField::some(template);
    let mut outer = wa::Message::default();
    outer.template_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.header, InteractiveHeader::Text("Seasonal".into()));
    assert_eq!(card.body.as_deref(), Some("Autumn menu is here"));
    assert_eq!(card.footer.as_deref(), Some("Reply to reserve"));
    assert_eq!(card.source, InteractiveSource::Template);
    assert_eq!(
        card.actions[0],
        InteractiveAction::QuickReply {
            id: "reserve".into(),
            label: "Reserve a table".into(),
            params_json: None,
            index: Some(3),
        }
    );
    assert_eq!(
        card.actions[1],
        InteractiveAction::OpenUrl {
            label: "Open menu".into(),
            url: "https://menu.acme-coffee.example/autumn".into(),
        }
    );
    assert_eq!(
        card.actions[2],
        InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }
    );
    assert_eq!(
        card.actions[3],
        InteractiveAction::CallPhone {
            label: "Call shop".into(),
            phone: "+15550100123".into(),
        }
    );
}

#[test]
fn four_row_template_uses_hsm_fallbacks() {
    let mut content = wa::message::HighlyStructuredMessage::default();
    content.fallback_lg = Some("Your order is ready".into());
    let mut button = wa::TemplateButton::default();
    button.index = Some(1);
    let mut quick = wa::template_button::QuickReplyButton::default();
    quick.id = Some("picked".into());
    let mut display = wa::message::HighlyStructuredMessage::default();
    display.fallback_lg = Some("I'll pick it up".into());
    quick.display_text = MessageField::some(display);
    button.button = Some(wa::template_button::Button::QuickReplyButton(Box::new(
        quick,
    )));
    let mut template = wa::message::template_message::FourRowTemplate::default();
    template.content = MessageField::some(content);
    template.buttons = vec![button];
    let mut message = wa::message::TemplateMessage::default();
    message.format = Some(wa::message::template_message::Format::FourRowTemplate(
        Box::new(template),
    ));
    let mut outer = wa::Message::default();
    outer.template_message = MessageField::some(message);
    let cards = interactive_cards(&outer);
    assert_eq!(cards[0].body.as_deref(), Some("Your order is ready"));
    assert_eq!(
        cards[0].actions[0],
        InteractiveAction::QuickReply {
            id: "picked".into(),
            label: "I'll pick it up".into(),
            params_json: None,
            index: Some(1),
        }
    );
}

#[test]
fn native_flow_parses_actions_tolerates_bad_json_and_unknown_names() {
    fn button(
        name: &str,
        params: &str,
    ) -> wa::message::interactive_message::native_flow_message::NativeFlowButton {
        let mut button =
            wa::message::interactive_message::native_flow_message::NativeFlowButton::default();
        button.name = Some(name.into());
        button.button_params_json = Some(params.into());
        button
    }
    let mut native = wa::message::interactive_message::NativeFlowMessage::default();
    native.message_version = Some(2);
    native.buttons = vec![
        button(
            "quick_reply",
            "{\"display_text\":\"Reorder usual\",\"id\":\"usual-1\"}",
        ),
        button(
            "cta_url",
            "{\"display_text\":\"Open map\",\"url\":\"https://maps.acme-coffee.example/directions\"}",
        ),
        button(
            "cta_url",
            "{\"display_text\":\"Bad link\",\"url\":\"https://user@example.invalid/x\"}",
        ),
        button(
            "cta_call",
            "{\"display_text\":\"Call shop\",\"phone_number\":\"+15550100123\"}",
        ),
        button(
            "cta_copy",
            "{\"display_text\":\"Copy code\",\"copy_code\":\"ACME-1\"}",
        ),
        button(
            "single_select",
            "{\"display_text\":\"Pick time\",\"sections\":[{\"title\":\"Today\",\"rows\":[{\"id\":\"9am\",\"title\":\"9:00\",\"description\":\"Counter\"}]}]}",
        ),
        button("quick_reply", "{not json"),
        button("payment_info", "{\"display_text\":\"Pay now\"}"),
    ];
    let mut interactive = wa::message::InteractiveMessage::default();
    let mut header = wa::message::interactive_message::Header::default();
    header.title = Some("Your usual?".into());
    header.subtitle = Some("One tap to reorder".into());
    interactive.header = MessageField::some(header);
    let mut body = wa::message::interactive_message::Body::default();
    body.text = Some("Choose an action".into());
    interactive.body = MessageField::some(body);
    let mut footer = wa::message::interactive_message::Footer::default();
    footer.text = Some("Acme Coffee".into());
    interactive.footer = MessageField::some(footer);
    interactive.interactive_message = Some(
        wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(Box::new(native)),
    );
    let mut outer = wa::Message::default();
    outer.interactive_message = MessageField::some(interactive);
    let cards = interactive_cards(&outer);
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(
        card.header,
        InteractiveHeader::Text("Your usual?\nOne tap to reorder".into())
    );
    assert_eq!(card.source, InteractiveSource::NativeFlow { version: 2 });
    assert_eq!(
        card.actions[0],
        InteractiveAction::QuickReply {
            id: "usual-1".into(),
            label: "Reorder usual".into(),
            params_json: Some("{\"display_text\":\"Reorder usual\",\"id\":\"usual-1\"}".into()),
            index: None,
        }
    );
    assert_eq!(
        card.actions[1],
        InteractiveAction::OpenUrl {
            label: "Open map".into(),
            url: "https://maps.acme-coffee.example/directions".into(),
        }
    );
    assert_eq!(
        card.actions[2],
        InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }
    );
    assert_eq!(
        card.actions[3],
        InteractiveAction::CallPhone {
            label: "Call shop".into(),
            phone: "+15550100123".into(),
        }
    );
    assert_eq!(
        card.actions[4],
        InteractiveAction::CopyCode {
            label: "Copy code".into(),
            code: "ACME-1".into(),
        }
    );
    let InteractiveAction::SelectFromList { sections, .. } = &card.actions[5] else {
        panic!("expected select from list");
    };
    assert_eq!(sections[0].rows[0].id, "9am");
    assert_eq!(sections[0].rows[0].description.as_deref(), Some("Counter"));
    assert_eq!(
        card.actions[6],
        InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }
    );
    assert_eq!(
        card.actions[7],
        InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }
    );
}

#[test]
fn carousel_message_builds_list_of_cards() {
    fn card(title: &str, reply_id: &str) -> wa::message::InteractiveMessage {
        let mut interactive = wa::message::InteractiveMessage::default();
        let mut header = wa::message::interactive_message::Header::default();
        header.title = Some(title.into());
        interactive.header = MessageField::some(header);
        let mut body = wa::message::interactive_message::Body::default();
        body.text = Some(format!("{title} body"));
        interactive.body = MessageField::some(body);
        let mut native = wa::message::interactive_message::NativeFlowMessage::default();
        let mut button =
            wa::message::interactive_message::native_flow_message::NativeFlowButton::default();
        button.name = Some("quick_reply".into());
        button.button_params_json = Some(format!(
            "{{\"display_text\":\"Pick {title}\",\"id\":\"{reply_id}\"}}"
        ));
        native.buttons = vec![button];
        interactive.interactive_message = Some(
            wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(Box::new(
                native,
            )),
        );
        interactive
    }
    let mut carousel = wa::message::interactive_message::CarouselMessage::default();
    carousel.cards = vec![card("Card A", "a"), card("Card B", "b")];
    let mut outer_interactive = wa::message::InteractiveMessage::default();
    outer_interactive.interactive_message = Some(
        wa::message::interactive_message::InteractiveMessage::CarouselMessage(Box::new(carousel)),
    );
    let mut outer = wa::Message::default();
    outer.interactive_message = MessageField::some(outer_interactive);
    let cards = interactive_cards(&outer);
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].header, InteractiveHeader::Text("Card A".into()));
    assert_eq!(cards[1].body.as_deref(), Some("Card B body"));
    assert_eq!(
        cards[1].source,
        InteractiveSource::NativeFlow { version: 1 }
    );
    assert_eq!(cards[1].actions[0].label(), "Pick Card B");
}

#[test]
fn product_and_order_cards_keep_integer_prices_and_media() {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.file_length = Some(900);
    image.width = Some(300);
    image.height = Some(300);
    image.direct_path = Some("/v/product".into());
    image.jpeg_thumbnail = Some(vec![9, 9]);
    let mut snapshot = wa::message::product_message::ProductSnapshot::default();
    snapshot.product_image = MessageField::some(image);
    snapshot.product_id = Some("sku-1".into());
    snapshot.title = Some("Yirgacheffe 250 g".into());
    snapshot.description = Some("Light roast".into());
    snapshot.currency_code = Some("USD".into());
    snapshot.price_amount1000 = Some(1_890);
    snapshot.sale_price_amount1000 = Some(1_490);
    snapshot.retailer_id = Some("COF-ETH-250".into());
    snapshot.url = Some("https://shop.acme-coffee.example/yirgacheffe".into());
    snapshot.product_image_count = Some(3);
    let mut product = wa::message::ProductMessage::default();
    product.product = MessageField::some(snapshot);
    product.business_owner_jid = Some("15550001234@s.whatsapp.net".into());
    product.body = Some("Freshly roasted".into());
    product.footer = Some("Free pickup".into());
    let mut product_outer = wa::Message::default();
    product_outer.product_message = MessageField::some(product);
    let MessageKind::Product(card) = classify_kind(&product_outer) else {
        panic!("expected product");
    };
    assert_eq!(card.title.as_deref(), Some("Yirgacheffe 250 g"));
    assert_eq!(
        card.price,
        Some(Price {
            amount_1000: 1_890,
            currency: Some("USD".into()),
        })
    );
    assert_eq!(
        card.sale_price,
        Some(Price {
            amount_1000: 1_490,
            currency: Some("USD".into()),
        })
    );
    assert_eq!(card.price.as_ref().unwrap().formatted(), "USD 1.89");
    assert_eq!(
        card.seller_jid.as_deref(),
        Some("15550001234@s.whatsapp.net")
    );
    assert_eq!(card.image_count, Some(3));
    assert_eq!(card.media.as_ref().unwrap().mime_type, "image/jpeg");
    assert_eq!(thumbnail(&product_outer), Some(&[9u8, 9][..]));

    let mut order = wa::message::OrderMessage::default();
    order.order_id = Some("order-1001".into());
    order.order_title = Some("3 items".into());
    order.message = Some("Pickup at 9:15".into());
    order.item_count = Some(3);
    order.total_amount1000 = Some(4_270);
    order.total_currency_code = Some("USD".into());
    order.seller_jid = Some("15550001234@s.whatsapp.net".into());
    order.thumbnail = Some(vec![4, 5]);
    let mut order_outer = wa::Message::default();
    order_outer.order_message = MessageField::some(order);
    let MessageKind::Order(order_card) = classify_kind(&order_outer) else {
        panic!("expected order");
    };
    assert_eq!(order_card.order_id, "order-1001");
    assert_eq!(order_card.item_count, Some(3));
    assert_eq!(order_card.total.as_ref().unwrap().formatted(), "USD 4.27");
    assert_eq!(thumbnail(&order_outer), Some(&[4u8, 5][..]));
    assert_eq!(classify_kind(&order_outer).preview(), "3 items");
}

#[test]
fn received_responses_render_the_chosen_option_text() {
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some("orig-1".into());
    context.participant = Some("15550001234@s.whatsapp.net".into());
    let mut quoted = wa::Message::default();
    let mut quoted_interactive = wa::message::InteractiveMessage::default();
    let mut body = wa::message::interactive_message::Body::default();
    body.text = Some("Choose your drink".into());
    quoted_interactive.body = MessageField::some(body);
    quoted.interactive_message = MessageField::some(quoted_interactive);
    context.quoted_message = MessageField::some(quoted);

    let mut buttons = wa::message::ButtonsResponseMessage::default();
    buttons.selected_button_id = Some("yes-id".into());
    buttons.r#type = Some(wa::message::buttons_response_message::Type::DISPLAY_TEXT);
    buttons.response = Some(
        wa::message::buttons_response_message::Response::SelectedDisplayText("Yes please".into()),
    );
    buttons.context_info = MessageField::some(context.clone());
    let mut buttons_outer = wa::Message::default();
    buttons_outer.buttons_response_message = MessageField::some(buttons);
    assert_eq!(
        classify_kind(&buttons_outer),
        MessageKind::Text("Yes please".into())
    );
    let parsed = quote(&buttons_outer).unwrap();
    assert_eq!(parsed.message_id, "orig-1");
    assert_eq!(
        parsed.participant.as_deref(),
        Some("15550001234@s.whatsapp.net")
    );
    assert_eq!(parsed.remote_jid, None);
    assert_eq!(parsed.preview, "Choose your drink");

    let mut list = wa::message::ListResponseMessage::default();
    list.title = Some("Large oat latte".into());
    list.description = Some("Oat milk".into());
    list.list_type = Some(wa::message::list_response_message::ListType::SINGLE_SELECT);
    let mut reply = wa::message::list_response_message::SingleSelectReply::default();
    reply.selected_row_id = Some("oat-latte".into());
    list.single_select_reply = MessageField::some(reply);
    list.context_info = MessageField::some(context.clone());
    let mut list_outer = wa::Message::default();
    list_outer.list_response_message = MessageField::some(list);
    assert_eq!(
        classify_kind(&list_outer),
        MessageKind::Text("Large oat latte".into())
    );
    let mut list_fallback = wa::message::ListResponseMessage::default();
    let mut fallback_reply = wa::message::list_response_message::SingleSelectReply::default();
    fallback_reply.selected_row_id = Some("oat-latte".into());
    list_fallback.single_select_reply = MessageField::some(fallback_reply);
    let mut list_fallback_outer = wa::Message::default();
    list_fallback_outer.list_response_message = MessageField::some(list_fallback);
    assert_eq!(
        classify_kind(&list_fallback_outer),
        MessageKind::Text("oat-latte".into())
    );

    let mut template = wa::message::TemplateButtonReplyMessage::default();
    template.selected_id = Some("reserve".into());
    template.selected_display_text = Some("Reserve a table".into());
    template.selected_index = Some(1);
    template.context_info = MessageField::some(context.clone());
    let mut template_outer = wa::Message::default();
    template_outer.template_button_reply_message = MessageField::some(template);
    assert_eq!(
        classify_kind(&template_outer),
        MessageKind::Text("Reserve a table".into())
    );

    let mut interactive = wa::message::InteractiveResponseMessage::default();
    let mut reply_body = wa::message::interactive_response_message::Body::default();
    reply_body.text = Some("Large oat flat white".into());
    interactive.body = MessageField::some(reply_body);
    let mut native =
        wa::message::interactive_response_message::NativeFlowResponseMessage::default();
    native.name = Some("usual-1".into());
    native.params_json = Some("{\"id\":\"usual-1\"}".into());
    native.version = Some(3);
    interactive.interactive_response_message = Some(
        wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
            Box::new(native),
        ),
    );
    interactive.context_info = MessageField::some(context);
    let mut interactive_outer = wa::Message::default();
    interactive_outer.interactive_response_message = MessageField::some(interactive);
    assert_eq!(
        classify_kind(&interactive_outer),
        MessageKind::Text("Large oat flat white".into())
    );
}

#[test]
fn native_flow_response_without_body_falls_back_to_params_then_name() {
    let mut interactive = wa::message::InteractiveResponseMessage::default();
    let mut native =
        wa::message::interactive_response_message::NativeFlowResponseMessage::default();
    native.name = Some("pid-1".into());
    native.params_json = Some("{\"display_text\":\"Large latte\"}".into());
    interactive.interactive_response_message = Some(
        wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
            Box::new(native),
        ),
    );
    let mut outer = wa::Message::default();
    outer.interactive_response_message = MessageField::some(interactive);
    assert_eq!(
        classify_kind(&outer),
        MessageKind::Text("Large latte".into())
    );
}

#[test]
fn safe_http_url_and_host_cover_safe_and_unsafe_shapes() {
    assert_eq!(
        safe_http_url("https://menu.acme-coffee.example/autumn?utm_source=whatsapp"),
        Some("https://menu.acme-coffee.example/autumn?utm_source=whatsapp".into())
    );
    assert_eq!(
        url_host("https://menu.acme-coffee.example/autumn"),
        "menu.acme-coffee.example"
    );
    assert_eq!(safe_http_url(" http://example.com "), Some("http://example.com/".into()));
    assert_eq!(url_host("http://example.com"), "example.com");
    assert_eq!(
        safe_http_url("https://example.com:8443/path?x=1#frag"),
        Some("https://example.com:8443/path?x=1#frag".into())
    );
    assert_eq!(url_host("https://example.com:8443/path?x=1#frag"), "example.com:8443");
    assert_eq!(url_host("https://example.com:443/path"), "example.com");
    assert_eq!(
        safe_http_url("https://[2001:db8::1]:8443/path"),
        Some("https://[2001:db8::1]:8443/path".into())
    );
    assert_eq!(url_host("https://[2001:db8::1]:8443/path"), "[2001:db8::1]:8443");
    assert_eq!(url_host("https://[2001:db8::1]/"), "[2001:db8::1]");
    assert_eq!(
        safe_http_url("https://münchen.example/path"),
        Some("https://xn--mnchen-3ya.example/path".into())
    );
    assert_eq!(url_host("https://münchen.example/path"), "xn--mnchen-3ya.example");
    for (raw, expected) in [
        ("http://example.com/ok", Some("http://example.com/ok")),
        (
            "https://shop.acme-coffee.example/yirgacheffe",
            Some("https://shop.acme-coffee.example/yirgacheffe"),
        ),
    ] {
        assert_eq!(safe_http_url(raw).as_deref(), expected, "{raw:?}");
    }
    for bad in [
        "",
        "javascript:alert(1)",
        "ftp://example.com/file",
        "data:text/html,hi",
        "https://",
        "https:///path",
        "https://user@example.com/x",
        "https://user:pass@example.com/x",
        "https://evil.example\\.bank.example/x",
        "https://example.com\\@evil.example/x",
        "https://%65xample.com/x",
        "https://example%2ecom/x",
        "https://ex%61mple.com/x",
        "https://example.com/has space",
        "https://example.com/a\nb",
        "https://.example.com",
        "https://example..com",
        "https://example.com.",
        "https://example.com:99999/",
    ] {
        assert_eq!(safe_http_url(bad), None, "{bad:?} should be rejected");
        assert_eq!(url_host(bad), "", "{bad:?} should have no host");
    }
}

#[test]
fn stored_message_kinds_deserialize_old_rows_and_new_defaults() {
    let old_unavailable: MessageKind = serde_json::from_str("\"Unavailable\"").unwrap();
    assert_eq!(old_unavailable, MessageKind::Unavailable);
    let old_system: MessageKind = serde_json::from_str("{\"System\":\"hi\"}").unwrap();
    assert_eq!(old_system, MessageKind::System("hi".into()));
    let old_text: MessageKind = serde_json::from_str("{\"Text\":\"hello\"}").unwrap();
    assert_eq!(old_text, MessageKind::Text("hello".into()));
    let old_call: MessageKind = serde_json::from_str(
        "{\"Call\":{\"call_id\":null,\"is_video\":false,\"is_group\":false,\"outcome\":\"Missed\",\"duration_secs\":null}}",
    )
    .unwrap();
    assert!(matches!(old_call, MessageKind::Call { .. }));
    let interactive: MessageKind = serde_json::from_str("{\"Interactive\":{}}").unwrap();
    assert_eq!(interactive, MessageKind::Interactive { cards: Vec::new() });
    let product: MessageKind = serde_json::from_str("{\"Product\":{}}").unwrap();
    assert_eq!(product, MessageKind::Product(Default::default()));
    let order: MessageKind = serde_json::from_str("{\"Order\":{}}").unwrap();
    assert_eq!(order, MessageKind::Order(Default::default()));
}
