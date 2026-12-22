use super::*;
use crate::domain::{format_amount_1000, safe_http_url, url_host};
use crate::ui::state::{InteractiveEvent, InteractiveModal, OrderDialogPhase};
use rune_kit::Spinner;

fn field_label(t: &WhatsAppTheme, label: &str, value: &str) -> El {
    col()
        .w_full()
        .gap(2.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(
            text(value.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap_anywhere()
                .selectable(true)
                .w_full(),
        )
}

fn dialog_footer(t: &WhatsAppTheme, key: &str, label: &str) -> El {
    row().w_full().justify_end().child(
        Button::new(label)
            .variant(ButtonVariant::Ghost)
            .on_press(close_interactive)
            .build(&t.kit)
            .key(key),
    )
}

fn close_interactive(s: &mut AppUiState) {
    s.close_interactive_modal();
}

fn list_picker_overlay(
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
    picker: &crate::ui::state::ListPickerState,
) {
    let mut body = col().w_full().gap(10.0);
    for (section_index, section) in picker.sections.iter().enumerate() {
        if let Some(title) = section
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            body = body.child(
                text(title.to_owned())
                    .font(typo::SECTION)
                    .color(t.text_secondary)
                    .w_full(),
            );
        }
        for (row_index, row_data) in section.rows.iter().enumerate() {
            let row_id = row_data.id.clone();
            let mut row_el = row()
                .key(format!("list-row/{section_index}/{row_index}"))
                .w_full()
                .gap(8.0)
                .px(10.0)
                .py(9.0)
                .radius(8.0)
                .fill(t.text.alpha(if t.dark { 0.05 } else { 0.035 }))
                .border(1.0, t.separator)
                .role("button")
                .label(row_data.title.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.interactive_step(InteractiveEvent::PickRow {
                        row_id: row_id.clone(),
                    });
                })
                .child(
                    col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
                        text(row_data.title.clone())
                            .font(typo::BODY_STRONG)
                            .color(t.text)
                            .wrap()
                            .w_full(),
                    ),
                );
            if let Some(description) = row_data
                .description
                .as_deref()
                .filter(|description| !description.trim().is_empty())
            {
                row_el = row_el.child(
                    col().grow(1.0).shrink().min_w(0.0).child(
                        text(description.to_owned())
                            .font(typo::CAPTION)
                            .color(t.text_secondary)
                            .wrap()
                            .w_full(),
                    ),
                );
            }
            row_el = row_el.child(icon(&glyphs::CHEVRON_RIGHT, 14.0).color(t.text_secondary));
            body = body.child(row_el);
        }
    }
    Dialog::new("interactive-list-dialog", &picker.label)
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(dialog_footer(t, "interactive-list-close", "Close"))
        .on_close(close_interactive)
        .build(&t.kit, layer);
}

fn product_overlay(
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
    state: &crate::ui::state::ProductDialogState,
) {
    let product = &state.product;
    let mut body = col().w_full().gap(10.0);
    if let Some(title) = product
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        body = body.child(
            text(title.to_owned())
                .font(typo::HEADING)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    }
    let prices = match (&product.sale_price, &product.price) {
        (Some(sale), Some(original)) if sale != original => {
            Some((sale.formatted(), Some(original.formatted())))
        }
        (Some(sale), _) => Some((sale.formatted(), None)),
        (None, Some(price)) => Some((price.formatted(), None)),
        (None, None) => None,
    };
    if let Some((current, original)) = prices {
        let mut price_row = row()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(text(current).font(typo::HEADING).color(t.accent));
        if let Some(original) = original {
            price_row = price_row.child(
                text(format!("was {original}"))
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        }
        body = body.child(price_row);
    }
    if let Some(description) = product
        .description
        .as_deref()
        .filter(|description| !description.trim().is_empty())
    {
        body = body.child(
            text(description.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap_anywhere()
                .w_full(),
        );
    }
    let seller = state.sender_name.trim();
    if !seller.is_empty() {
        body = body.child(field_label(t, "Seller", &phone_display(seller)));
    }
    if let Some(retailer) = product
        .retailer_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        body = body.child(field_label(t, "SKU", retailer));
    }
    if let Some(catalog) = product
        .catalog_title
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        body = body.child(field_label(t, "Catalog", catalog));
    }
    if let Some(url) = product.url.as_deref().and_then(safe_http_url) {
        let host = url_host(&url);
        let label = if host.is_empty() {
            url.clone()
        } else {
            format!("Open {host}")
        };
        let target = url.clone();
        body = body.child(
            row()
                .key("product-url")
                .w_full()
                .gap(8.0)
                .center_y()
                .px(10.0)
                .py(8.0)
                .radius(8.0)
                .fill(t.accent.alpha(if t.dark { 0.10 } else { 0.06 }))
                .border(1.0, t.accent.alpha(0.4))
                .role("link")
                .label(label.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .on_press(move |_s: &mut AppUiState| open_link(&target))
                .child(icon(&crate::ui::media::OPEN_EXTERNAL_ICON, 15.0).color(t.accent))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(label)
                                .font(typo::CAPTION_STRONG)
                                .color(t.link)
                                .truncate()
                                .w_full(),
                        )
                        .child(
                            text(url)
                                .font(typo::META)
                                .color(t.text_secondary)
                                .truncate()
                                .w_full(),
                        ),
                ),
        );
    }
    if let Some(body_text) = product
        .body
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        body = body.child(
            text(body_text.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap_anywhere()
                .w_full(),
        );
    }
    if let Some(footer) = product
        .footer
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        body = body.child(
            text(footer.to_owned())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    Dialog::new("product-details-dialog", "Product details")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(dialog_footer(t, "product-details-close", "Close"))
        .on_close(close_interactive)
        .build(&t.kit, layer);
}

fn format_hours_price(amount_1000: i64, currency: Option<&str>) -> String {
    format_amount_1000(amount_1000, currency)
}

fn order_overlay(
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
    state: &crate::ui::state::OrderDialogState,
) {
    let mut body = col().w_full().gap(10.0);
    if let Some(title) = state
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        body = body.child(
            text(title.to_owned())
                .font(typo::HEADING)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    }
    if !state.order_id.trim().is_empty() {
        body = body.child(field_label(t, "Order", &state.order_id));
    }
    match &state.phase {
        OrderDialogPhase::Loading => {
            body = body.child(
                row()
                    .w_full()
                    .center()
                    .py(18.0)
                    .gap(8.0)
                    .center_y()
                    .child(Spinner::new().size(18.0).build(&t.kit))
                    .child(
                        text("Loading order…")
                            .font(typo::CAPTION)
                            .color(t.text_secondary),
                    ),
            );
        }
        OrderDialogPhase::Failed(error) => {
            body = body.child(
                col()
                    .w_full()
                    .gap(8.0)
                    .px(10.0)
                    .py(10.0)
                    .radius(8.0)
                    .fill(t.danger.alpha(if t.dark { 0.12 } else { 0.08 }))
                    .child(
                        text(error.clone())
                            .font(typo::BODY)
                            .color(t.text)
                            .wrap()
                            .w_full(),
                    ),
            );
        }
        OrderDialogPhase::Loaded(details) => {
            if let Some(created) = details.created_at {
                body = body.child(
                    text(format!(
                        "Placed {}",
                        crate::ui::format::format_date_divider(created, now_ts())
                    ))
                    .font(typo::META)
                    .color(t.text_secondary),
                );
            }
            for line in &details.products {
                let mut row_el = row()
                    .w_full()
                    .gap(10.0)
                    .items_end()
                    .px(8.0)
                    .py(7.0)
                    .radius(8.0)
                    .fill(t.text.alpha(if t.dark { 0.05 } else { 0.035 }))
                    .child(
                        col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
                            text(line.name.clone())
                                .font(typo::BODY_STRONG)
                                .color(t.text)
                                .wrap()
                                .w_full(),
                        ),
                    )
                    .child(
                        text(format!("×{}", line.quantity))
                            .font(typo::CAPTION_STRONG)
                            .color(t.text_secondary),
                    );
                if let Some(price) = &line.price {
                    row_el = row_el.child(
                        text(format_hours_price(
                            price.amount_1000,
                            price.currency.as_deref(),
                        ))
                        .font(typo::CAPTION_STRONG)
                        .color(t.text),
                    );
                }
                if let Some(variant) = line
                    .variant
                    .as_deref()
                    .filter(|variant| !variant.trim().is_empty())
                {
                    body = body.child(
                        col().w_full().gap(2.0).child(row_el).child(
                            text(variant.to_owned())
                                .font(typo::META)
                                .color(t.text_secondary)
                                .wrap()
                                .w_full()
                                .pl(10.0),
                        ),
                    );
                } else {
                    body = body.child(row_el);
                }
            }
            if let Some(subtotal) = &details.subtotal {
                body = body.child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(text("Subtotal").font(typo::CAPTION).color(t.text_secondary))
                        .child(
                            text(format_hours_price(
                                subtotal.amount_1000,
                                subtotal.currency.as_deref(),
                            ))
                            .font(typo::CAPTION_STRONG)
                            .color(t.text),
                        ),
                );
            }
            if let Some(total) = &details.total {
                body = body.child(
                    row()
                        .w_full()
                        .justify_between()
                        .pt(4.0)
                        .child(text("Total").font(typo::BODY_STRONG).color(t.text))
                        .child(
                            text(format_hours_price(
                                total.amount_1000,
                                total.currency.as_deref(),
                            ))
                            .font(typo::BODY_STRONG)
                            .color(t.accent),
                        ),
                );
            }
            if details.products.is_empty() && details.total.is_none() {
                body = body.child(
                    text("No details for this order")
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                );
            }
        }
    }
    let mut footer = row().w_full().justify_end().gap(8.0);
    if matches!(state.phase, OrderDialogPhase::Failed(_)) {
        footer = footer.child(
            Button::new("Try again")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppUiState| s.retry_order())
                .build(&t.kit)
                .key("order-details-retry"),
        );
    }
    footer = footer.child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(close_interactive)
            .build(&t.kit)
            .key("order-details-close"),
    );
    Dialog::new("order-details-dialog", "Order details")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_interactive)
        .build(&t.kit, layer);
}

pub(super) fn interactive_overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    match &s.interactive.modal {
        InteractiveModal::Closed => {}
        InteractiveModal::ListPick(picker) => list_picker_overlay(t, layer, picker),
        InteractiveModal::Product(product) => product_overlay(t, layer, product),
        InteractiveModal::Order(order) => order_overlay(t, layer, order),
    }
}
