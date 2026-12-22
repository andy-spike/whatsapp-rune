use super::*;
use crate::domain::{
    BusinessHoursEntry, BusinessHoursKind, BusinessProfile, MessageKind, OrderDetails, OrderLine,
    Price,
};
use whatsapp_rust::{BusinessHourMode, BusinessProfile as WireBusinessProfile, DayOfWeek};

fn convert_price(price: whatsapp_rust::Price) -> Price {
    Price {
        amount_1000: price.amount_1000,
        currency: price.currency.filter(|code| !code.trim().is_empty()),
    }
}

fn day_name(day: &DayOfWeek) -> String {
    match day {
        DayOfWeek::Sunday => "Sunday",
        DayOfWeek::Monday => "Monday",
        DayOfWeek::Tuesday => "Tuesday",
        DayOfWeek::Wednesday => "Wednesday",
        DayOfWeek::Thursday => "Thursday",
        DayOfWeek::Friday => "Friday",
        DayOfWeek::Saturday => "Saturday",
        DayOfWeek::Other(value) => value.as_str(),
    }
    .to_owned()
}

fn hour_kind(config: &whatsapp_rust::BusinessHoursConfig) -> BusinessHoursKind {
    match &config.mode {
        BusinessHourMode::Open24H => BusinessHoursKind::Open24Hours,
        BusinessHourMode::AppointmentOnly => BusinessHoursKind::AppointmentOnly,
        BusinessHourMode::SpecificHours => match (config.open_time, config.close_time) {
            (Some(open_minutes), Some(close_minutes)) => BusinessHoursKind::Specific {
                open_minutes,
                close_minutes,
            },
            _ => BusinessHoursKind::Other("Hours not set".to_owned()),
        },
        BusinessHourMode::Other(value) => BusinessHoursKind::Other(value.as_str().to_owned()),
    }
}

pub(super) fn convert_business_profile(profile: &WireBusinessProfile) -> BusinessProfile {
    let hours = profile
        .business_hours
        .business_config
        .as_ref()
        .map(|configs| {
            configs
                .iter()
                .map(|config| BusinessHoursEntry {
                    day: day_name(&config.day_of_week),
                    kind: hour_kind(config),
                })
                .collect()
        })
        .unwrap_or_default();
    BusinessProfile {
        description: profile.description.trim().to_owned(),
        email: profile
            .email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .map(str::to_owned),
        website: profile
            .website
            .iter()
            .map(|site| site.trim().to_owned())
            .filter(|site| !site.is_empty())
            .collect(),
        categories: profile
            .categories
            .iter()
            .map(|category| category.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect(),
        address: profile
            .address
            .as_deref()
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .map(str::to_owned),
        hours,
        timezone: profile
            .business_hours
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|timezone| !timezone.is_empty())
            .map(str::to_owned),
    }
}

pub async fn fetch_business_profile(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let Some(client) = client else {
        core.emit(BackendEvent::BusinessProfileLoaded {
            user,
            profile: None,
        });
        return;
    };
    let Ok(address) = jid_of(user.as_str()) else {
        core.emit(BackendEvent::BusinessProfileLoaded {
            user,
            profile: None,
        });
        return;
    };
    match client.get_business_profile(&address).await {
        Ok(profile) => {
            let profile = profile
                .as_ref()
                .map(convert_business_profile)
                .filter(|profile| !profile.is_empty());
            core.emit(BackendEvent::BusinessProfileLoaded { user, profile });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load business profile");
            core.emit(BackendEvent::BusinessProfileLoaded {
                user,
                profile: None,
            });
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't load business info. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub(super) fn convert_order(order: whatsapp_rust::Order) -> OrderDetails {
    let products = order
        .products
        .into_iter()
        .map(|product| {
            let variant = product
                .variant_properties
                .iter()
                .map(|property| {
                    [property.name.as_deref(), property.value.as_deref()]
                        .into_iter()
                        .flatten()
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(": ")
                })
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            OrderLine {
                name: product
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Item")
                    .to_owned(),
                quantity: product
                    .quantity
                    .and_then(|quantity| u32::try_from(quantity).ok())
                    .unwrap_or(1)
                    .max(1),
                price: product.price.map(convert_price),
                variant: (!variant.is_empty()).then_some(variant),
            }
        })
        .collect();
    let (subtotal, total, currency) = match order.price_details {
        Some(details) => (
            details.subtotal.map(convert_price),
            details.total.map(convert_price),
            details.currency.filter(|code| !code.trim().is_empty()),
        ),
        None => (None, None, None),
    };
    OrderDetails {
        products,
        subtotal,
        total,
        currency,
        created_at: order.creation_timestamp,
    }
}

pub async fn load_order_details(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let fail = |core: &Core, message: String| {
        core.emit(BackendEvent::OrderDetailsLoaded {
            chat: chat.clone(),
            message_id: message_id.clone(),
            result: Err(message),
        });
    };
    let Some(message) = core.get_message(&chat, &message_id) else {
        fail(&core, "That order is no longer available".to_owned());
        return;
    };
    if !matches!(message.kind, MessageKind::Order(_)) {
        fail(&core, "That message is not an order".to_owned());
        return;
    }
    let Some(raw) = raw_message(&core, &chat, &message_id) else {
        fail(&core, "This order's details aren't available".to_owned());
        return;
    };
    let Some(order_message) = raw.get_base_message().order_message.as_option() else {
        fail(&core, "This order's details aren't available".to_owned());
        return;
    };
    let order_id = order_message
        .order_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let token = order_message
        .token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    let seller = order_message
        .seller_jid
        .as_deref()
        .map(str::trim)
        .filter(|jid| !jid.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| chat.0.clone());
    let (Some(order_id), Some(token)) = (order_id, token) else {
        fail(&core, "This order's details aren't available".to_owned());
        return;
    };
    let Some(client) = client else {
        fail(
            &core,
            errors::friendly_action_error("Couldn't load the order. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let seller_jid = match jid_of(&seller) {
        Ok(jid) => jid,
        Err(_) => {
            fail(&core, "This order's details aren't available".to_owned());
            return;
        }
    };
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        client.business().get_order(&seller_jid, &order_id, &token),
    )
    .await;
    let result = match result {
        Ok(Ok(order)) => Ok(convert_order(order)),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not load order details");
            Err(errors::friendly_action_error(
                "Couldn't load the order. Try again.",
                &error.to_string(),
            ))
        }
        Err(_) => {
            tracing::warn!("loading order details timed out");
            Err("This is taking too long. Check your connection and try again.".to_owned())
        }
    };
    core.emit(BackendEvent::OrderDetailsLoaded {
        chat,
        message_id,
        result,
    });
}
