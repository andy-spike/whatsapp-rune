//! Proves every declared dependency compiles, links together and does its basic job.
//! No network and no desktop services are touched.

use whatsapp_rune::domain::AppSettings;
use whatsapp_rune::theme::WhatsAppTheme;

#[test]
fn rune_kit_and_notify_and_file_dialog() {
    let theme = WhatsAppTheme::new(true);
    let _button = rune_kit::Button::new("Send")
        .variant(rune_kit::ButtonVariant::Neutral)
        .build(&theme.kit);
    let _notification = rune_notify::Notification::new("chat-1", "Ada").body("Hi");
    let _identity = rune_notify::Identity::new("whatsapp-rune", "WhatsApp");
    // Only exists with rune's `native-file-dialog` feature.
    let _options = rune::FileDialogOptions::default();
}

#[test]
fn qr_time_emoji_links_open_serde_and_tracing() {
    let qr = qrcode::QrCode::new("2@pairing-payload").unwrap();
    assert_eq!(qr.to_colors().len(), qr.width() * qr.width());

    let ts = jiff::Timestamp::from_second(0).unwrap();
    assert_eq!(ts.to_string(), "1970-01-01T00:00:00Z");

    assert_eq!(emojis::get_by_shortcode("rocket").unwrap().as_str(), "🚀");

    let links: Vec<_> = linkify::LinkFinder::new()
        .links("see https://example.com/a now")
        .map(|l| l.as_str())
        .collect();
    assert_eq!(links, ["https://example.com/a"]);

    assert!(!open::commands("https://example.com").is_empty());

    let settings: AppSettings = serde_json::from_str(r#"{"auto_download_images":false}"#).unwrap();
    assert!(!settings.auto_download_images && settings.notifications_enabled);

    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
        .with_test_writer()
        .finish();
    tracing::subscriber::with_default(subscriber, || tracing::info!("ok"));
}

#[tokio::test]
async fn whatsapp_rust_builds_a_client_over_its_sqlite_store() {
    use whatsapp_rust::prelude::*;
    use whatsapp_rust::wacore_binary::JidExt;

    let dir = std::env::temp_dir().join(format!("whatsapp-rune-smoke-{}", std::process::id()));
    tokio::fs::create_dir_all(&dir).await.unwrap();
    let path = dir.join("session.db");

    let store = SqliteStore::open(path.to_str().unwrap()).await.unwrap();
    let bot = Bot::builder().with_backend(store).build().await.unwrap();
    assert!(!bot.client().is_logged_in());

    let message = wa::Message::text("hola");
    assert_eq!(message.text_content(), Some("hola"));
    let jid: whatsapp_rust::Jid = "15551234567@s.whatsapp.net".parse().unwrap();
    assert!(!jid.is_group());

    drop(bot);
    tokio::fs::remove_dir_all(&dir).await.unwrap();
}
