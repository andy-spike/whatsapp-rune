use super::*;
use crate::domain::{
    BusinessHoursEntry, BusinessHoursKind, BusinessProfile, InteractiveAction, InteractiveCard,
    InteractiveHeader, InteractiveListRow, InteractiveListSection, InteractiveSource, MediaMeta,
    MediaStatus, OrderCard, OrderDetails, OrderLine, Price, ProductCard, QuickReply,
};
use crate::ui::state::{
    InteractiveModal, OrderDialogPhase, OrderDialogState, QuickReplyEditorPhase, QuickReplyEvent,
    SettingsTab,
};

const ACME: &str = "15550001234@s.whatsapp.net";
pub(super) const ACME_PHOTO: &str = "15550001234@s.whatsapp.net";

fn media_ready() -> MediaMeta {
    MediaMeta {
        mime_type: "image/png".into(),
        size_bytes: None,
        width: Some(1024),
        height: Some(1024),
        local_path: Some(std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/whatsapp-rune.png"
        ))),
        thumbnail_path: None,
        status: MediaStatus::Ready,
        remote_ref: None,
    }
}

fn media_pending() -> MediaMeta {
    MediaMeta {
        mime_type: "image/jpeg".into(),
        size_bytes: Some(48_000),
        width: Some(1200),
        height: Some(800),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    }
}

pub(super) fn acme_chat() -> ChatId {
    ChatId::new(ACME)
}

pub(super) fn set_chat(mut item: MessageItem) -> MessageItem {
    item.chat_id = acme_chat();
    item
}

fn sections() -> Vec<InteractiveListSection> {
    vec![
        InteractiveListSection {
            title: Some("Hot drinks".into()),
            rows: vec![
                InteractiveListRow {
                    id: "flat-white".into(),
                    title: "Flat white".into(),
                    description: Some("Double espresso with silky steamed milk".into()),
                },
                InteractiveListRow {
                    id: "oat-latte".into(),
                    title: "Large oat latte with an extra shot of espresso".into(),
                    description: Some(
                        "Oat milk · 16 oz · served extra hot in your own reusable cup".into(),
                    ),
                },
            ],
        },
        InteractiveListSection {
            title: Some("Cold drinks".into()),
            rows: vec![InteractiveListRow {
                id: "cold-brew".into(),
                title: "Slow-steeped cold brew over ice with a splash of oat milk".into(),
                description: Some("18 hours steeped · 12 oz".into()),
            }],
        },
    ]
}

pub(super) fn quick_reply(id: &str, label: &str) -> InteractiveAction {
    InteractiveAction::QuickReply {
        id: id.into(),
        label: label.into(),
        params_json: None,
        index: None,
    }
}

fn buttons_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-buttons",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 50 * 60,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Text("Order pick-up".into()),
                body: Some(
                    "Tell us when you're coming and we'll have it ready at the counter.".into(),
                ),
                footer: Some("Acme Coffee · 12 Main St".into()),
                actions: vec![
                    quick_reply(
                        "pickup-soon",
                        "I'm on my way now, see you in about ten minutes",
                    ),
                    quick_reply(
                        "pickup-later",
                        "Please keep it warm for a little longer, I'll be there as soon as I can",
                    ),
                    InteractiveAction::Unsupported {
                        label: "Continue on your phone".into(),
                    },
                ],
                source: InteractiveSource::Buttons,
            }],
        },
    }))
}

fn list_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-list",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 45 * 60,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Text("Choose your drink".into()),
                body: Some("Tap below to see the full menu with sizes and milk options.".into()),
                footer: Some("Prices include tax".into()),
                actions: vec![InteractiveAction::SelectFromList {
                    label: "View drink menu".into(),
                    sections: sections(),
                }],
                source: InteractiveSource::List,
            }],
        },
    }))
}

fn template_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-template",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 40 * 60,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Text("Seasonal menu".into()),
                body: Some("Our autumn specials are here for a few weeks.".into()),
                footer: Some("Reply to reserve one".into()),
                actions: vec![
                    quick_reply(
                        "tpl-reserve",
                        "Reserve a table for four people this Friday evening at seven o'clock",
                    ),
                    InteractiveAction::OpenUrl {
                        label:
                            "View the seasonal menu on our website with all allergen information"
                                .into(),
                        url: "https://menu.acme-coffee.example/autumn?utm_source=whatsapp".into(),
                    },
                    InteractiveAction::CallPhone {
                        label: "Call the shop to ask about today's freshly baked pastries".into(),
                        phone: "+15550100123".into(),
                    },
                ],
                source: InteractiveSource::Template,
            }],
        },
    }))
}

fn native_flow_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-flow",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 35 * 60,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Text("Your usual?".into()),
                body: Some(
                    "One tap to reorder your favourite drink, or pick a different pickup window."
                        .into(),
                ),
                footer: Some("Acme Coffee loyalty".into()),
                actions: vec![
                    InteractiveAction::QuickReply {
                        id: "usual-1".into(),
                        label: "Large oat flat white, no sugar, extra hot, in a reusable cup"
                            .into(),
                        params_json: Some("{\"id\":\"usual-1\"}".into()),
                        index: None,
                    },
                    InteractiveAction::OpenUrl {
                        label: "Open the café map and walking directions to the flagship store"
                            .into(),
                        url: "https://maps.acme-coffee.example/directions?from=here".into(),
                    },
                    InteractiveAction::CallPhone {
                        label: "Call the barista about a missing item in my order".into(),
                        phone: "+15550100123".into(),
                    },
                    InteractiveAction::CopyCode {
                        label: "Copy the pickup code for the locker at the side entrance".into(),
                        code: "ACME-4291-PICKUP".into(),
                    },
                    InteractiveAction::SelectFromList {
                        label: "Choose a pickup time window for today".into(),
                        sections: vec![InteractiveListSection {
                            title: Some("Today".into()),
                            rows: vec![
                                InteractiveListRow {
                                    id: "slot-1".into(),
                                    title: "Morning · 8:00 to 10:00".into(),
                                    description: Some("Counter pickup".into()),
                                },
                                InteractiveListRow {
                                    id: "slot-2".into(),
                                    title: "Afternoon · 14:00 to 16:00".into(),
                                    description: Some("Counter pickup".into()),
                                },
                            ],
                        }],
                    },
                    InteractiveAction::Unsupported {
                        label: "Continue on your phone".into(),
                    },
                ],
                source: InteractiveSource::NativeFlow { version: 3 },
            }],
        },
    }))
}

fn media_header_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-media",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 30 * 60,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Image {
                    media: media_pending(),
                },
                body: Some("Our autumn special: maple pecan latte with cold foam.".into()),
                footer: Some("Available while supplies last".into()),
                actions: vec![quick_reply(
                    "media-order",
                    "Looks delicious, I'll take two of the maple pecan lattes to go",
                )],
                source: InteractiveSource::NativeFlow { version: 1 },
            }],
        },
    }))
}

fn carousel_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-carousel",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 25 * 60,
        kind: MessageKind::Interactive {
            cards: vec![
                InteractiveCard {
                    header: InteractiveHeader::Text("Breakfast bundle".into()),
                    body: Some("Butter croissant and a flat white".into()),
                    footer: Some("$12.50".into()),
                    actions: vec![quick_reply(
                        "carousel-1",
                        "Add the breakfast bundle to my order for pickup today",
                    )],
                    source: InteractiveSource::Carousel,
                },
                InteractiveCard {
                    header: InteractiveHeader::Image {
                        media: media_ready(),
                    },
                    body: Some("Pastry box of four, baker's choice".into()),
                    footer: Some("$9.00".into()),
                    actions: vec![quick_reply(
                        "carousel-2",
                        "Add the pastry box of four to my order as well",
                    )],
                    source: InteractiveSource::Carousel,
                },
            ],
        },
    }))
}

fn product_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-product",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 20 * 60,
        kind: MessageKind::Product(Box::new(ProductCard {
            product_id: Some("ethiopia-yirgacheffe-250g".into()),
            title: Some(
                "Single-origin Ethiopian Yirgacheffe — light roast, 250 g whole bean".into(),
            ),
            description: Some(
                "Floral and citrus notes, roasted in small batches every Tuesday morning.".into(),
            ),
            price: Some(Price {
                amount_1000: 1_890,
                currency: Some("USD".into()),
            }),
            sale_price: Some(Price {
                amount_1000: 1_490,
                currency: Some("USD".into()),
            }),
            retailer_id: Some("COF-ETH-250".into()),
            url: Some("https://shop.acme-coffee.example/yirgacheffe".into()),
            seller_jid: Some(ACME.into()),
            media: Some(media_ready()),
            body: Some("Freshly roasted this week".into()),
            footer: Some("Free pickup at the counter".into()),
            image_count: Some(3),
            catalog_title: Some("Acme Coffee Roastery".into()),
        })),
    }))
}

fn order_message() -> MessageItem {
    set_chat(msg(Msg {
        id: "ia-order",
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago: 15 * 60,
        kind: MessageKind::Order(OrderCard {
            order_id: "order-1001".into(),
            title: Some("3 items from Acme Coffee".into()),
            message: Some("Pickup at 9:15 at the side entrance".into()),
            item_count: Some(3),
            total: Some(Price {
                amount_1000: 4_270,
                currency: Some("USD".into()),
            }),
            seller_jid: Some(ACME.into()),
            thumbnail_path: None,
        }),
    }))
}

fn response_message() -> MessageItem {
    let mut item = set_chat(msg(Msg {
        id: "ia-response",
        from: ME,
        name: "You",
        ago: 10 * 60,
        kind: text("Large oat latte with an extra shot of espresso"),
    }));
    item.outgoing = true;
    item.receipt = ReceiptState::Read;
    item.reply_to = Some(QuotedMessage {
        message_id: MessageId::new("ia-list"),
        sender_name: "Acme Coffee".into(),
        preview: "Choose your drink".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    item
}

fn acme_messages() -> Vec<MessageItem> {
    vec![
        buttons_message(),
        list_message(),
        template_message(),
        native_flow_message(),
        media_header_message(),
        carousel_message(),
        product_message(),
        order_message(),
        response_message(),
    ]
}

fn setup_acme(s: &mut AppUiState) {
    let mut summary = chat(
        ACME,
        ChatKind::Direct,
        "Acme Coffee",
        "Large oat latte with an extra shot of espresso",
        10 * 60,
    );
    summary.last_sender = Some("You".into());
    summary.last_message_outgoing = true;
    summary.last_receipt = Some(ReceiptState::Read);
    if !s
        .chat_list
        .chats
        .iter()
        .any(|existing| existing.id == acme_chat())
    {
        s.chat_list.chats.push(summary);
    }
    s.sort_chats();
    s.contacts.items.insert(
        UserId::new(ACME),
        ContactInfo {
            id: UserId::new(ACME),
            name: Some("Acme Coffee".into()),
            push_name: Some("Acme Coffee".into()),
            phone: Some("15550001234".into()),
            about: Some("Small batch roastery and espresso bar".into()),
            avatar_path: None,
            username: None,
        },
    );
    s.contacts
        .contact_directory
        .retain(|c| c.id != UserId::new(ACME));
    s.contacts.contact_directory.push(ContactInfo {
        id: UserId::new(ACME),
        name: Some("Acme Coffee".into()),
        push_name: Some("Acme Coffee".into()),
        phone: Some("15550001234".into()),
        about: Some("Small batch roastery and espresso bar".into()),
        avatar_path: None,
        username: None,
    });
    sort_contacts_demo(&mut s.contacts.contact_directory);
    s.groups.group_info.remove(&acme_chat());
}

fn sort_contacts_demo(contacts: &mut [ContactInfo]) {
    contacts.sort_by_cached_key(|c| {
        let name = c.display_name();
        (name.starts_with('+'), name.to_lowercase(), c.id.clone())
    });
}

pub(super) fn show_messages(s: &mut AppUiState, messages: Vec<MessageItem>) {
    workspace(s);
    s.settings.theme = ThemePreference::Dark;
    setup_acme(s);
    let chat = acme_chat();
    s.chat.messages.insert(chat.clone(), messages);
    s.chat.has_more.insert(chat.clone(), false);
    s.chat.history_loaded.insert(chat.clone());
    let _ = s.chat.active_chat.step(ActiveChatEvent::Open(chat));
    s.request_scroll_bottom();
    s.composer.composer_draft = rune::TextEdit::new("");
}

fn business_profile_demo() -> BusinessProfile {
    BusinessProfile {
        description:
            "Small batch roastery and espresso bar on Main St. Order ahead for counter pickup."
                .into(),
        email: Some("hello@acme-coffee.example".into()),
        website: vec![
            "https://acme-coffee.example".into(),
            "https://shop.acme-coffee.example/autumn".into(),
        ],
        categories: vec!["Coffee shop".into(), "Bakery".into()],
        address: Some("12 Main Street, Springfield".into()),
        hours: vec![
            BusinessHoursEntry {
                day: "Monday".into(),
                kind: BusinessHoursKind::Specific {
                    open_minutes: 7 * 60,
                    close_minutes: 18 * 60,
                },
            },
            BusinessHoursEntry {
                day: "Tuesday".into(),
                kind: BusinessHoursKind::Specific {
                    open_minutes: 7 * 60,
                    close_minutes: 18 * 60,
                },
            },
            BusinessHoursEntry {
                day: "Wednesday".into(),
                kind: BusinessHoursKind::Specific {
                    open_minutes: 7 * 60,
                    close_minutes: 18 * 60,
                },
            },
            BusinessHoursEntry {
                day: "Thursday".into(),
                kind: BusinessHoursKind::Specific {
                    open_minutes: 7 * 60,
                    close_minutes: 18 * 60,
                },
            },
            BusinessHoursEntry {
                day: "Friday".into(),
                kind: BusinessHoursKind::Specific {
                    open_minutes: 7 * 60,
                    close_minutes: 20 * 60,
                },
            },
            BusinessHoursEntry {
                day: "Saturday".into(),
                kind: BusinessHoursKind::Open24Hours,
            },
            BusinessHoursEntry {
                day: "Sunday".into(),
                kind: BusinessHoursKind::AppointmentOnly,
            },
        ],
        timezone: Some("America/New_York".into()),
    }
}

pub fn interactive(s: &mut AppUiState) {
    show_messages(s, acme_messages());
}

pub fn interactive_light(s: &mut AppUiState) {
    interactive(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn interactive_cards1(s: &mut AppUiState) {
    show_messages(s, vec![buttons_message(), list_message()]);
}

pub fn interactive_cards1_light(s: &mut AppUiState) {
    interactive_cards1(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn interactive_cards2(s: &mut AppUiState) {
    show_messages(s, vec![template_message(), native_flow_message()]);
}

pub fn interactive_cards2_light(s: &mut AppUiState) {
    interactive_cards2(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn interactive_cards3(s: &mut AppUiState) {
    show_messages(
        s,
        vec![
            media_header_message(),
            carousel_message(),
            product_message(),
            order_message(),
            response_message(),
        ],
    );
}

pub fn interactive_cards3_light(s: &mut AppUiState) {
    interactive_cards3(s);
    s.settings.theme = ThemePreference::Light;
}

fn open_demo_info(s: &mut AppUiState) {
    show_messages(s, vec![product_message(), order_message()]);
    s.interactive
        .business_profiles
        .insert(UserId::new(ACME), Some(business_profile_demo()));
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
}

pub fn interactive_info(s: &mut AppUiState) {
    open_demo_info(s);
}

pub fn interactive_info_light(s: &mut AppUiState) {
    open_demo_info(s);
    s.settings.theme = ThemePreference::Light;
}

fn open_demo_list_dialog(s: &mut AppUiState) {
    show_messages(s, vec![buttons_message(), list_message()]);
    s.open_list_picker(
        acme_chat(),
        MessageId::new("ia-list"),
        0,
        0,
        "View drink menu".into(),
        sections(),
    );
}

pub fn interactive_list_dialog(s: &mut AppUiState) {
    open_demo_list_dialog(s);
}

pub fn interactive_list_dialog_light(s: &mut AppUiState) {
    open_demo_list_dialog(s);
    s.settings.theme = ThemePreference::Light;
}

fn demo_product() -> ProductCard {
    let MessageKind::Product(card) = product_message().kind else {
        unreachable!();
    };
    *card
}

fn open_demo_product_dialog(s: &mut AppUiState) {
    show_messages(s, vec![product_message()]);
    s.open_product_dialog(
        acme_chat(),
        MessageId::new("ia-product"),
        "Acme Coffee".into(),
        demo_product(),
    );
}

pub fn interactive_product_dialog(s: &mut AppUiState) {
    open_demo_product_dialog(s);
}

pub fn interactive_product_dialog_light(s: &mut AppUiState) {
    open_demo_product_dialog(s);
    s.settings.theme = ThemePreference::Light;
}

fn open_demo_order_dialog(s: &mut AppUiState) {
    show_messages(s, vec![order_message()]);
    s.open_order_dialog(
        acme_chat(),
        MessageId::new("ia-order"),
        "order-1001".into(),
        Some("3 items from Acme Coffee".into()),
    );
    s.interactive.modal = InteractiveModal::Order(OrderDialogState {
        chat: acme_chat(),
        message_id: MessageId::new("ia-order"),
        order_id: "order-1001".into(),
        title: Some("3 items from Acme Coffee".into()),
        phase: OrderDialogPhase::Loaded(OrderDetails {
            products: vec![
                OrderLine {
                    name: "Single-origin Ethiopian Yirgacheffe — 250 g whole bean".into(),
                    quantity: 1,
                    price: Some(Price {
                        amount_1000: 1_490,
                        currency: Some("USD".into()),
                    }),
                    variant: Some("Grind: Whole bean".into()),
                },
                OrderLine {
                    name: "Large oat flat white".into(),
                    quantity: 2,
                    price: Some(Price {
                        amount_1000: 1_390,
                        currency: Some("USD".into()),
                    }),
                    variant: Some("Size: Large · Milk: Oat · Extra shot".into()),
                },
            ],
            subtotal: Some(Price {
                amount_1000: 4_270,
                currency: Some("USD".into()),
            }),
            total: Some(Price {
                amount_1000: 4_270,
                currency: Some("USD".into()),
            }),
            currency: Some("USD".into()),
            created_at: Some(now_ts() - 15 * 60),
        }),
    });
}

pub fn interactive_order_dialog(s: &mut AppUiState) {
    open_demo_order_dialog(s);
}

pub fn interactive_order_dialog_light(s: &mut AppUiState) {
    open_demo_order_dialog(s);
    s.settings.theme = ThemePreference::Light;
}

fn demo_quick_replies() -> Vec<QuickReply> {
    vec![
        QuickReply {
            id: "qr-1".into(),
            shortcut: "greet".into(),
            message: "Hi! Thanks for reaching out. How can we help you today?".into(),
            keywords: vec!["hello".into()],
            count: 3,
        },
        QuickReply {
            id: "qr-2".into(),
            shortcut: "hours".into(),
            message: "We're open every day from 7:00 to 18:00, and until 20:00 on Fridays.".into(),
            keywords: vec!["open".into()],
            count: 1,
        },
        QuickReply {
            id: "qr-3".into(),
            shortcut: "pickup".into(),
            message: "Your order will be ready for counter pickup in about ten minutes.".into(),
            keywords: Vec::new(),
            count: 0,
        },
    ]
}

fn open_demo_quick_replies(s: &mut AppUiState) {
    show_messages(s, vec![order_message()]);
    s.quick_replies.items = demo_quick_replies();
    s.composer.composer_draft = rune::TextEdit::new("/");
    s.composer.composer_draft.focused = true;
    s.composer.composer_draft.set_selection(1, 1);
    s.sync_quick_reply_picker();
}

pub fn interactive_quick_replies(s: &mut AppUiState) {
    open_demo_quick_replies(s);
}

pub fn interactive_quick_replies_light(s: &mut AppUiState) {
    open_demo_quick_replies(s);
    s.settings.theme = ThemePreference::Light;
}

fn open_demo_settings_quick_replies(s: &mut AppUiState) {
    show_messages(s, vec![order_message()]);
    s.quick_replies.items = demo_quick_replies();
    s.settings_ui.settings_tab = SettingsTab::QuickReplies;
    let _ = s.settings_step(SettingsEvent::Open);
}

pub fn interactive_settings_quick_replies(s: &mut AppUiState) {
    open_demo_settings_quick_replies(s);
}

pub fn interactive_settings_quick_replies_light(s: &mut AppUiState) {
    open_demo_settings_quick_replies(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn interactive_settings_quick_replies_edit(s: &mut AppUiState) {
    open_demo_settings_quick_replies(s);
    s.quick_replies_step(QuickReplyEvent::StartEdit("qr-1".into()));
    if let QuickReplyEditorPhase::Editing { message, .. } = &mut s.quick_replies.editor {
        message.focused = true;
    }
}

pub fn interactive_settings_quick_replies_edit_light(s: &mut AppUiState) {
    interactive_settings_quick_replies_edit(s);
    s.settings.theme = ThemePreference::Light;
}
