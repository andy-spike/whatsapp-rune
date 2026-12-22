use super::*;
use crate::domain::{BusinessHoursKind, BusinessProfile, UserId, safe_http_url, url_host};
use crate::ui::format::open_link;
use crate::ui::typo;

fn minutes_label(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn hours_label(kind: &BusinessHoursKind) -> String {
    match kind {
        BusinessHoursKind::Open24Hours => "Open 24 hours".to_owned(),
        BusinessHoursKind::Specific {
            open_minutes,
            close_minutes,
        } => format!(
            "{} – {}",
            minutes_label(*open_minutes),
            minutes_label(*close_minutes)
        ),
        BusinessHoursKind::AppointmentOnly => "By appointment".to_owned(),
        BusinessHoursKind::Other(value) => value.clone(),
    }
}

fn business_body(t: &WhatsAppTheme, profile: &BusinessProfile, key_suffix: &str) -> Vec<El> {
    let mut rows = Vec::new();
    if !profile.categories.is_empty() {
        rows.push(
            text(profile.categories.join(" · "))
                .font(LABEL)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    if !profile.description.trim().is_empty() {
        rows.push(
            text(profile.description.clone())
                .font(BODY)
                .color(t.text)
                .wrap_anywhere()
                .w_full()
                .selectable(true)
                .selection_color(t.selection),
        );
    }
    if let Some(address) = profile.address.as_deref().filter(|a| !a.trim().is_empty()) {
        rows.push(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(icon(&crate::ui::rich_cards::LOCATION_ICON, 15.0).color(t.text_secondary))
                .child(
                    text(address.to_owned())
                        .font(typo::CAPTION)
                        .color(t.text)
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    if !profile.hours.is_empty() {
        let mut hours = col().w_full().gap(3.0);
        if let Some(zone) = profile
            .timezone
            .as_deref()
            .filter(|zone| !zone.trim().is_empty())
        {
            hours = hours.child(text(zone.to_owned()).font(META).color(t.text_secondary));
        }
        for (index, entry) in profile.hours.iter().enumerate() {
            hours = hours.child(
                row()
                    .key(format!("business-hours/{key_suffix}/{index}"))
                    .w_full()
                    .gap(8.0)
                    .child(
                        text(entry.day.clone())
                            .font(typo::CAPTION_STRONG)
                            .color(t.text)
                            .w(86.0),
                    )
                    .child(
                        text(hours_label(&entry.kind))
                            .font(typo::CAPTION)
                            .color(t.text_secondary)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .wrap(),
                    ),
            );
        }
        rows.push(hours);
    }
    if let Some(email) = profile
        .email
        .as_deref()
        .filter(|email| !email.trim().is_empty())
    {
        rows.push(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(icon(&glyphs::INFO, 15.0).color(t.text_secondary))
                .child(
                    text(email.to_owned())
                        .font(typo::CAPTION)
                        .color(t.text)
                        .selectable(true)
                        .selection_color(t.selection)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    for (index, website) in profile.website.iter().enumerate() {
        if let Some(url) = safe_http_url(website) {
            let host = url_host(&url);
            let label = if host.is_empty() { url.clone() } else { host };
            let target = url.clone();
            rows.push(
                row()
                    .key(format!("business-site/{key_suffix}/{index}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .role("link")
                    .label(format!("Open {label}"))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(t.tok.hover)
                    .on_press(move |_s: &mut AppUiState| open_link(&target))
                    .child(icon(&crate::ui::media::OPEN_EXTERNAL_ICON, 15.0).color(t.link))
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
        } else {
            rows.push(
                text(website.clone())
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
            );
        }
    }
    rows
}

pub(super) fn business_profile(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> Option<El> {
    let user = UserId::new(chat_id.0.clone());
    let profile = s.interactive.business_profile(&user)?;
    if profile.is_empty() {
        return None;
    }
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        format!("{profile:?}").hash(h);
    });
    Some(rune::memo("info-business", version, || {
        let mut card = section(t, "info-business").gap(8.0).child(
            row().w_full().center_y().child(
                text("Business account")
                    .font(LABEL)
                    .color(t.text_secondary)
                    .grow(1.0),
            ),
        );
        for row_el in business_body(t, profile, chat_id.as_str()) {
            card = card.child(row_el);
        }
        card
    }))
}
