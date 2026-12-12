// shared HTTP client and plain GitHub reads

use std::sync::OnceLock;
use std::time::Duration;

use crate::download::{parse_url, redirect_allowed, READ_HOSTS};
use crate::{Error, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest wait for the next piece of a response, its headers included. Not a limit on
/// the whole transfer, which a slow connection may need longer for.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// User agent of every request.
pub const USER_AGENT: &str = concat!("OpenTaiko-Hub/", env!("CARGO_PKG_VERSION"));

/// One client for every request, so connections are reused instead of a new TLS
/// handshake per file.
pub fn client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let builder = reqwest::Client::builder();
    // the tests talk to a server on this machine, which a machine proxy would not reach
    #[cfg(test)]
    let builder = builder.no_proxy();
    let client = builder
        .user_agent(USER_AGENT)
        // dead connections time out; the attempt is retried
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        // redirects follow the download rules (download.rs)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            // a stopped redirect comes back as the 3xx response, refused by the caller
            if attempt.previous().len() >= 10 || !redirect_allowed(attempt.url()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| format!("Could not start the download client: {e}"))?;
    Ok(CLIENT.get_or_init(|| client))
}

/// GETs `url` from one of the read hosts (api.github.com, raw.githubusercontent.com,
/// opentaiko.github.io) and returns the body.
pub async fn get_bytes(url: &str) -> Result<Vec<u8>> {
    let parsed = parse_url(url, &READ_HOSTS)?;
    let response = client()?
        .get(parsed)
        .send()
        .await
        .map_err(|e| Error::from(format!("Request to {url} failed: {e}")))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(format!("Request to {url} was sent elsewhere, which is refused").into());
    }
    if !status.is_success() {
        return Err(Error::Http {
            status: status.as_u16(),
            message: format!("HTTP error status: {}", status.as_u16()),
        });
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| Error::from(format!("Request to {url} failed: {e}")))?;
    Ok(body.to_vec())
}

/// Hosts [`exists`] may ask.
const PROBE_HOSTS: [&str; 1] = ["opentaiko.neocities.org"];

/// Whether `url` (on opentaiko.neocities.org) answers a HEAD request with success.
pub async fn exists(url: &str) -> Result<bool> {
    let parsed = parse_url(url, &PROBE_HOSTS)?;
    let response = client()?
        .head(parsed)
        .send()
        .await
        .map_err(|e| Error::from(format!("Request to {url} failed: {e}")))?;
    Ok(response.status().is_success())
}

/// `get_bytes`, as UTF-8 text (invalid bytes replaced).
pub async fn get_text(url: &str) -> Result<String> {
    Ok(String::from_utf8_lossy(&get_bytes(url).await?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_read_hosts_are_asked() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for url in [
            "https://example.com/x.json",
            "http://api.github.com/repos/x/y",
            "file:///etc/passwd",
        ] {
            let refused = runtime.block_on(get_bytes(url)).unwrap_err();
            assert!(
                refused.to_string().starts_with("Refusing") || refused.to_string().starts_with("Invalid"),
                "{refused}"
            );
        }
    }

    #[test]
    fn only_the_secret_site_is_probed() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for url in [
            "https://api.github.com/x",
            "http://opentaiko.neocities.org/a.zip",
            "https://example.com/a.zip",
        ] {
            let refused = runtime.block_on(exists(url)).unwrap_err();
            assert!(refused.to_string().starts_with("Refusing"), "{refused}");
        }
    }

    #[test]
    fn the_user_agent_names_the_hub_and_its_version() {
        assert_eq!(USER_AGENT, format!("OpenTaiko-Hub/{}", crate::paths::VERSION));
    }
}
