#![forbid(unsafe_code)]

use std::time::Duration;

use rune::{App, AppSpec};
use tracing_subscriber::EnvFilter;
use whatsapp_rune::app;
use whatsapp_rune::desktop::APP_ID;
use whatsapp_rune::ui::{AppUiState, root::handle_global_key, root_view};

fn main() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,whatsapp_rust=warn"));
    // Already initialised (e.g. by a test harness) is fine.
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let headless = rune::is_headless();
    // A second launch hands over to the running app (which comes to the front) and exits.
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
        ..AppSpec::new("WhatsApp", (1280.0, 820.0), AppUiState::default, root_view)
    };

    let app = App::new(spec)
        .app_id(APP_ID)
        .keep_running()
        .on_key_capture(handle_global_key)
        .on_focus(app::on_focus)
        .on_visibility(app::on_visibility)
        .on_close(app::on_close)
        .on_quit(app::on_quit);
    let handle = app.handle();
    let mut started = false;
    app.on_ready(move |_window| {
        // Runs after the first frame; headless `--snap` runs skip it, so they never connect.
        if !std::mem::replace(&mut started, true) {
            app::start(handle.clone());
        }
    })
    .run();

    if !headless {
        app::join_worker(Duration::from_secs(3));
        rune::release_instance();
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};
    use whatsapp_rune::app::demo;
    use whatsapp_rune::ui::{AppUiState, root_view};

    #[test]
    fn selecting_a_chat_clears_unread_and_opens_it() {
        let mut s = AppUiState::default();
        demo::chat_dark(&mut s);
        s.active_chat = None;
        let mut rt = Runtime::new(s, root_view, (1280.0, 820.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.update(|s, _| {
            s.select_chat(whatsapp_rune::domain::ChatId::new(demo::ADA));
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.active_chat.as_ref().map(|c| c.as_str()),
            Some(demo::ADA)
        );
        assert!(rt.state.chats.iter().all(|c| c.id.as_str() != demo::ADA || c.unread_count == 0));
    }
}
