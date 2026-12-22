use super::interactive::{media_download_button, media_ready_path, open_header_image};
use super::*;
use crate::domain::{MessageKind, Price, ProductCard, UserId};
use rune::SurfaceFit;

fn product_media(
    msg: &MessageItem,
    card: &ProductCard,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    width: f32,
) -> Option<El> {
    let media = card.media.as_ref()?;
    let ready = media_ready_path(s, media);
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|path| crate::ui::media::load_image_scaled(s, path, width, scale));
    let height = 150.0;
    let mut tile = el()
        .key(format!("product-media/{}", msg.id))
        .w_full()
        .h(height)
        .radius(8.0)
        .clip_rounded(8.0)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    match &image {
        Some(img) if ready.is_none() => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fill)
                    .blur(14.0)
                    .scale(1.1),
            );
        }
        Some(img) => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fill),
            );
        }
        None => {
            tile = tile.child(
                icon(&crate::ui::format::IMAGE_ICON, 34.0).color(t.text_secondary.alpha(0.55)),
            );
        }
    }
    if ready.is_none() {
        tile = tile.child(
            el().absolute(0.0, 0.0).w_full().h_full().center().child(
                el().px(10.0)
                    .py(6.0)
                    .radius(8.0)
                    .fill(rune::Color::BLACK.alpha(0.55))
                    .child(media_download_button(msg, t, media)),
            ),
        );
    } else if let Some(path) = ready {
        tile = tile
            .role("button")
            .label("View product photo")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .on_press(open_header_image(msg, path, media, scale, width));
    }
    Some(tile)
}

fn price_row(price: Option<&Price>, sale_price: Option<&Price>, t: &WhatsAppTheme) -> Option<El> {
    match (sale_price, price) {
        (Some(sale), Some(original)) if sale != original => Some(
            row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
                .child(text(sale.formatted()).font(typo::UI_STRONG).color(t.accent))
                .child(
                    text(format!("was {}", original.formatted()))
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                ),
        ),
        (Some(sale), _) => Some(text(sale.formatted()).font(typo::UI_STRONG).color(t.accent)),
        (None, Some(price)) => Some(text(price.formatted()).font(typo::UI_STRONG).color(t.text)),
        _ => None,
    }
}

fn seller_name(s: &AppUiState, seller_jid: Option<&str>, fallback: &str) -> Option<String> {
    let jid = seller_jid.map(str::trim).filter(|jid| !jid.is_empty())?;
    let user = UserId::new(jid);
    if let Some(contact) = s.contacts.items.get(&user) {
        return Some(phone_display(&contact.display_name()));
    }
    if let Some(chat) = s.chat_by_str(jid) {
        return Some(phone_display(&chat.title));
    }
    Some(phone_display(fallback))
}

pub fn product_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Product(card) = &msg.kind else {
        return el();
    };
    let scale = 2.0;
    let card_w = max_w.clamp(180.0, 330.0);
    let seller = seller_name(s, card.seller_jid.as_deref(), &msg.sender_name)
        .filter(|name| !name.trim().is_empty());
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let sender_name = msg.sender_name.clone();
    let product = (**card).clone();
    let mut details = col().w_full().gap(4.0);
    if let Some(title) = card
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        details = details.child(
            text(title.to_owned())
                .font(typo::UI_STRONG)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    } else {
        details = details.child(text("Product").font(typo::UI_STRONG).color(t.text));
    }
    if let Some(prices) = price_row(card.price.as_ref(), card.sale_price.as_ref(), t) {
        details = details.child(prices);
    }
    if let Some(seller) = seller.clone() {
        details = details.child(
            text(format!("Sold by {seller}"))
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    if let Some(description) = card
        .description
        .as_deref()
        .filter(|description| !description.trim().is_empty())
    {
        details = details.child(
            text(description.to_owned())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full()
                .max_lines(3),
        );
    }
    let mut root = col().key(format!("product/{}", msg.id)).w(card_w).gap(8.0);
    if let Some(media) = product_media(msg, card, s, t, scale, card_w) {
        root = root.child(media);
    }
    root.child(
        details
            .role("button")
            .label("View product details")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                s.open_product_dialog(
                    chat.clone(),
                    message_id.clone(),
                    sender_name.clone(),
                    product.clone(),
                );
            }),
    )
    .child(
        row()
            .w_full()
            .center_y()
            .gap(4.0)
            .child(
                text("View details")
                    .font(typo::CAPTION_STRONG)
                    .color(t.accent),
            )
            .child(icon(&glyphs::CHEVRON_RIGHT, 12.0).color(t.accent)),
    )
}

pub fn order_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Order(card) = &msg.kind else {
        return el();
    };
    let card_w = max_w.clamp(180.0, 330.0);
    let scale = 2.0;
    let thumbnail = card
        .thumbnail_path
        .as_ref()
        .filter(|path| crate::ui::widgets::path_is_file_cached(path))
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, 44.0, scale))
        .filter(|image| image.size().is_some());
    let title = card
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "Order".to_owned());
    let seller = seller_name(s, card.seller_jid.as_deref(), &msg.sender_name)
        .filter(|name| !name.trim().is_empty());
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let order_id = card.order_id.clone();
    let order_title = card.title.clone();
    let mut summary = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
        text(title)
            .font(typo::UI_STRONG)
            .color(t.text)
            .wrap()
            .w_full(),
    );
    let mut meta_parts: Vec<String> = Vec::new();
    if let Some(count) = card.item_count {
        meta_parts.push(if count == 1 {
            "1 item".to_owned()
        } else {
            format!("{count} items")
        });
    }
    if let Some(total) = &card.total {
        meta_parts.push(total.formatted());
    }
    if !meta_parts.is_empty() {
        summary = summary.child(
            text(meta_parts.join(" · "))
                .font(typo::CAPTION_STRONG)
                .color(t.text)
                .wrap(),
        );
    }
    if let Some(message) = card
        .message
        .as_deref()
        .filter(|message| !message.trim().is_empty())
    {
        summary = summary.child(
            text(message.to_owned())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .max_lines(2),
        );
    }
    if let Some(seller) = seller {
        summary = summary.child(
            text(format!("Sold by {seller}"))
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    let mut icon_tile = el()
        .size(44.0, 44.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.05 }));
    if let Some(image) = thumbnail {
        icon_tile = icon_tile.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else {
        icon_tile = icon_tile.child(icon(&glyphs::FILE_TEXT, 22.0).color(t.text_secondary));
    }
    col()
        .key(format!("order/{}", msg.id))
        .w(card_w)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .role("button")
                .label("View order details")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.open_order_dialog(
                        chat.clone(),
                        message_id.clone(),
                        order_id.clone(),
                        order_title.clone(),
                    );
                })
                .child(icon_tile)
                .child(summary),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(4.0)
                .child(
                    text("View order")
                        .font(typo::CAPTION_STRONG)
                        .color(t.accent),
                )
                .child(icon(&glyphs::CHEVRON_RIGHT, 12.0).color(t.accent)),
        )
}
