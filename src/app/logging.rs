use std::io;
use std::panic;
use std::sync::Mutex;

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};
use whatsapp_rune_backend::diagnostics::RedactedLog;

use crate::desktop::{AppPaths, support};

const CONSOLE_FILTER: &str = "info,whatsapp_rust=warn";
const FILE_FILTER: &str =
    "off,whatsapp_rune=info,whatsapp_rune_backend=info,whatsapp_rune_domain=info";

fn open_log_file() -> io::Result<RedactedLog> {
    let paths = AppPaths::resolve()?;
    paths.ensure_dirs()?;
    RedactedLog::open(&paths.log_file())
}

fn record_crashes() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let location = info
            .location()
            .map_or_else(|| "unknown".to_owned(), ToString::to_string);
        tracing::error!(
            %location,
            thread = thread.name().unwrap_or("unnamed"),
            "the app crashed"
        );
        previous(info);
    }));
}

pub fn init_console() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(CONSOLE_FILTER));
    let _ = fmt().with_env_filter(filter).try_init();
}

pub fn init() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(CONSOLE_FILTER));
    let console = fmt::layer().with_filter(filter);
    let (file, failure) = match open_log_file() {
        Ok(log) => (
            Some(
                fmt::layer()
                    .with_ansi(false)
                    .with_writer(Mutex::new(log))
                    .with_filter(EnvFilter::new(FILE_FILTER)),
            ),
            None,
        ),
        Err(error) => (None, Some(error)),
    };
    let _ = tracing_subscriber::registry()
        .with(console)
        .with(file)
        .try_init();
    if let Some(error) = failure {
        tracing::warn!(%error, "could not open the log file");
    }
    record_crashes();
    tracing::info!(version = support::VERSION, "started");
}
