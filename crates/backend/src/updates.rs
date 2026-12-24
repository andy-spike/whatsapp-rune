use std::time::Duration;

use semver::Version;
use whatsapp_rust_ureq_http_client::UreqHttpClient;

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePolicy {
    Never,
    Check {
        repository: &'static str,
        version: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    NotStarted,
    TurnedOff,
    Failed,
    UpToDate,
    Newer(String),
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("could not reach the release page: {0}")]
    Request(#[from] ureq::Error),
    #[error("could not read a version number: {0}")]
    Version(#[from] semver::Error),
}

impl UpdateCheck {
    pub fn next_delay(&self) -> Duration {
        match self {
            Self::NotStarted => FIRST_CHECK_DELAY,
            Self::TurnedOff | Self::Failed => RETRY_INTERVAL,
            Self::UpToDate | Self::Newer(_) => CHECK_INTERVAL,
        }
    }
}

fn compare(current: &str, release_url: &str) -> Result<UpdateCheck, UpdateError> {
    let Some((_, tag)) = release_url.rsplit_once("/releases/tag/") else {
        return Ok(UpdateCheck::UpToDate);
    };
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag))?;
    if latest > Version::parse(current)? {
        Ok(UpdateCheck::Newer(latest.to_string()))
    } else {
        Ok(UpdateCheck::UpToDate)
    }
}

pub fn check(repository: &str, current: &str) -> Result<UpdateCheck, UpdateError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(UreqHttpClient::tls_config_builder().build())
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .user_agent("whatsapp-rune")
        .build()
        .into();
    let response = agent.get(format!("{repository}/releases/latest")).call()?;
    let release_url = response
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    compare(current, release_url)
}

#[cfg(test)]
mod tests;
