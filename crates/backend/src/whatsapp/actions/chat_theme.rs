use super::*;
use whatsapp_rust::{ChatTheme as WireTheme, ChatWallpaper};

pub async fn set_chat_theme(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    theme: Option<crate::domain::ChatTheme>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't change the chat theme. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    match theme {
        None => match client.chat_themes().clear(&address).await {
            Ok(_) => {
                let now_ms = now().saturating_mul(1000);
                if core
                    .checked(core.store.clear_chat_theme(&chat, now_ms))
                    .is_some()
                {
                    core.emit(BackendEvent::ChatThemeUpdated { chat, theme: None });
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not clear chat theme");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't change the chat theme. Try again.",
                        &error.to_string(),
                    ),
                );
            }
        },
        Some(theme) => {
            let wall = if let (Some(light), Some(dark)) = (
                theme.background_light_argb,
                theme.background_dark_argb,
            ) {
                Some(ChatWallpaper::Solid {
                    background_light_argb: light,
                    background_dark_argb: dark,
                    doodle_enabled: theme.doodle_enabled,
                    doodle_light_argb: None,
                    doodle_dark_argb: None,
                })
            } else {
                theme.stock_image_id.clone().map(|stock_image_id| {
                    ChatWallpaper::Stock {
                        stock_image_id,
                        dim_level: None,
                    }
                })
            };
            let wire = WireTheme::new(theme.color_scheme_id.clone(), wall);
            if wire.validate().is_err() {
                core.error(Some(chat), "Choose a theme colour");
                return;
            }
            match client.chat_themes().set(&address, wire).await {
                Ok(_) => {
                    let mut saved = theme;
                    saved.timestamp_ms = now().saturating_mul(1000);
                    if core
                        .checked(core.store.set_chat_theme(&chat, &saved))
                        .is_some()
                    {
                        core.emit(BackendEvent::ChatThemeUpdated {
                            chat,
                            theme: Some(saved),
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "could not set chat theme");
                    core.error(
                        Some(chat),
                        errors::friendly_action_error(
                            "Couldn't change the chat theme. Try again.",
                            &error.to_string(),
                        ),
                    );
                }
            }
        }
    }
}

pub fn convert_wire_theme(
    theme: &whatsapp_rust::wacore::types::chat_theme::ChatTheme,
    timestamp_ms: i64,
) -> crate::domain::ChatTheme {
    use whatsapp_rust::wacore::types::chat_theme::ChatWallpaper as WireWallpaper;
    let mut out = crate::domain::ChatTheme {
        color_scheme_id: theme.color_scheme_id.clone(),
        background_light_argb: None,
        background_dark_argb: None,
        doodle_enabled: false,
        stock_image_id: None,
        timestamp_ms,
    };
    if let Some(wallpaper) = &theme.wallpaper {
        match wallpaper {
            WireWallpaper::Solid {
                background_light_argb,
                background_dark_argb,
                doodle_enabled,
                ..
            } => {
                out.background_light_argb = Some(*background_light_argb);
                out.background_dark_argb = Some(*background_dark_argb);
                out.doodle_enabled = *doodle_enabled;
            }
            WireWallpaper::Stock { stock_image_id, .. } => {
                out.stock_image_id = Some(stock_image_id.clone());
            }
            WireWallpaper::Default { doodle_enabled } => {
                out.doodle_enabled = *doodle_enabled;
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_wire_solid_theme_and_handles_clear_and_disabled() {
        let wire = WireTheme::new(
            Some("Royal-Blue@Tonal".into()),
            Some(ChatWallpaper::Solid {
                background_light_argb: 0xFFE7F1FF,
                background_dark_argb: 0xFF10243A,
                doodle_enabled: true,
                doodle_light_argb: None,
                doodle_dark_argb: None,
            }),
        );
        let converted = convert_wire_theme(&wire, 1234);
        assert_eq!(converted.color_scheme_id.as_deref(), Some("Royal-Blue@Tonal"));
        assert_eq!(converted.background_light_argb, Some(0xFFE7F1FF));
        assert_eq!(converted.background_dark_argb, Some(0xFF10243A));
        assert!(converted.doodle_enabled);
        assert_eq!(converted.timestamp_ms, 1234);
        assert_eq!(converted.display_name(), "Royal Blue");
        assert_eq!(converted.background_argb(true), Some(0xFF10243A));
        assert_eq!(converted.background_argb(false), Some(0xFFE7F1FF));
    }

    #[tokio::test]
    async fn setting_theme_offline_reports_friendly_error() {
        let rig = crate::whatsapp::test_support::Rig::new();
        set_chat_theme(
            rig.core.clone(),
            None,
            ChatId::new("15550001111@s.whatsapp.net"),
            Some(crate::domain::ChatTheme {
                color_scheme_id: Some("Emerald".into()),
                background_light_argb: Some(0xFFE6F6EC),
                background_dark_argb: Some(0xFF0F2A1C),
                doodle_enabled: false,
                stock_image_id: None,
                timestamp_ms: 1,
            }),
        )
        .await;
        let events = rig.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Error { message, .. }
                if message.contains("offline")
        )), "{events:?}");
    }
}
