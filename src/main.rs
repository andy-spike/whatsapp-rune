#![forbid(unsafe_code)]

use std::time::Duration;

use rune::{App, AppSpec};
use tracing_subscriber::EnvFilter;
use whatsapp_rune::app;
use whatsapp_rune::desktop::APP_ID;
use whatsapp_rune::ui::{root::handle_global_key, root_view};

fn main() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,whatsapp_rust=warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let headless = rune::is_headless();
    if !headless && !rune::single_instance(APP_ID) {
        return;
    }
    rune::set_app_id(APP_ID);
    if let Err(error) = rune::set_app_icon(include_bytes!("../assets/whatsapp-rune.png")) {
        tracing::warn!(%error, "could not set runtime window icon");
    }

    let spec = AppSpec {
        min_size: Some((760.0, 520.0)),
        scenes: app::demo::SCENES,
        poll: Some(app::poll),
        ..AppSpec::new("WhatsApp", (1280.0, 820.0), app::startup_state, root_view)
    };

    let app = App::new(spec)
        .app_id(APP_ID)
        .keep_running()
        .dev_state(app::save_dev_state, app::restore_dev_state)
        .on_key_capture(handle_global_key)
        .on_ime(app::on_ime_activity)
        .on_focus(app::on_focus)
        .on_visibility(app::on_visibility)
        .on_close(app::on_close)
        .on_quit(app::on_quit);
    let handle = app.handle();
    let mut started = false;
    app.on_ready(move |_window| {
        if !std::mem::replace(&mut started, true) {
            app::start(handle.clone());
        }
    })
    .run();

    if !headless {
        app::join_worker(Duration::from_secs(16));
        rune::release_instance();
    }
}
