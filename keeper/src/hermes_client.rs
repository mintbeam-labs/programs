//! Our thin interface over Hermes, and its one real implementation.
//!
//! The API key travels only in the `Authorization` header of requests to the
//! configured Hermes base URL. It is never formatted into URLs, errors or `Debug`.

use std::fmt;
use std::time::Duration;

use crate::feed_id::FeedId;

/// Hermes's public endpoint (`pyth.dourolabs.app/hermes` serves the same API).
pub const HERMES_PUBLIC_BASE: &str = "https://hermes.pyth.network";

/// Where signed updates come from. Tests implement it with saved fixtures.
pub trait HermesClient {
    /// Raw JSON body of `/v2/updates/price/<publish_time>` for one feed.
    ///
    /// Example: `let body = client.update_at(&btc, 1_796_591_400)?;`
    fn update_at(&self, feed: &FeedId, publish_time: i64) -> Result<String, FetchError>;
}

/// Why a fetch failed. URLs here never contain the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// Hermes answered with a non-2xx status (401: bad key, 404: no update, 429: rate limit).
    Status { code: u16, url: String },
    /// The request did not complete (DNS, TLS, timeout, unreadable body).
    Transport(String),
}

/// A Hermes API key whose value never appears in `Debug` output.
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    /// Wrap a key read from the environment by the caller.
    ///
    /// Example: `ApiKey::new(std::env::var("PYTH_API_KEY")?)`.
    pub fn new(secret: String) -> Self {
        ApiKey(secret)
    }

    fn bearer_header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ApiKey(<redacted>)")
    }
}

/// Blocking HTTPS client for Hermes with bearer authentication.
pub struct HttpHermesClient {
    base_url: String,
    api_key: ApiKey,
    agent: ureq::Agent,
}

impl HttpHermesClient {
    /// Example: `HttpHermesClient::new(HERMES_PUBLIC_BASE, ApiKey::new(key))`.
    pub fn new(base_url: &str, api_key: ApiKey) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        HttpHermesClient {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            agent,
        }
    }
}

impl HermesClient for HttpHermesClient {
    fn update_at(&self, feed: &FeedId, publish_time: i64) -> Result<String, FetchError> {
        let url = update_url(&self.base_url, feed, publish_time);
        let request = self
            .agent
            .get(&url)
            .header("Authorization", self.api_key.bearer_header());
        match request.call() {
            Ok(mut response) => response
                .body_mut()
                .read_to_string()
                .map_err(|e| FetchError::Transport(format!("reading body of {url}: {e}"))),
            Err(ureq::Error::StatusCode(code)) => Err(FetchError::Status { code, url }),
            Err(e) => Err(FetchError::Transport(format!("{url}: {e}"))),
        }
    }
}

/// URL of the signed update at `publish_time` for one feed, hex-encoded and parsed.
///
/// Example: `update_url(HERMES_PUBLIC_BASE, &btc, 1_796_591_400)`.
pub fn update_url(base_url: &str, feed: &FeedId, publish_time: i64) -> String {
    format!(
        "{base_url}/v2/updates/price/{publish_time}?ids%5B%5D={}&encoding=hex&parsed=true",
        feed.to_hex()
    )
}

/// Serves saved Hermes bodies by publish time and answers 404 for any other time.
/// A named fake for tests: no network.
#[derive(Default)]
pub struct FixtureHermes {
    bodies: std::collections::HashMap<i64, String>,
    pub requests: std::cell::Cell<usize>,
}

impl FixtureHermes {
    /// Example: `FixtureHermes::default().with(1_796_591_400, body)`.
    pub fn with(mut self, publish_time: i64, body: &str) -> Self {
        self.bodies.insert(publish_time, body.to_string());
        self
    }
}

impl HermesClient for FixtureHermes {
    fn update_at(&self, feed: &FeedId, publish_time: i64) -> Result<String, FetchError> {
        self.requests.set(self.requests.get() + 1);
        let url = update_url("fixture:", feed, publish_time);
        self.bodies
            .get(&publish_time)
            .cloned()
            .ok_or(FetchError::Status { code: 404, url })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixture_client_serves_saved_bodies_and_404s_the_rest() {
        let client = FixtureHermes::default().with(10, "{}");
        assert_eq!(client.update_at(&FeedId([0; 32]), 10), Ok("{}".to_string()));
        let missing = client.update_at(&FeedId([0; 32]), 11).unwrap_err();
        assert!(matches!(missing, FetchError::Status { code: 404, .. }));
        assert_eq!(client.requests.get(), 2);
    }

    #[test]
    fn the_update_url_names_time_feed_and_encoding() {
        let url = update_url("https://h.example", &FeedId([0xab; 32]), 1_796_591_400);
        assert!(url.starts_with("https://h.example/v2/updates/price/1796591400?ids%5B%5D=abab"));
        assert!(url.ends_with("&encoding=hex&parsed=true"));
    }

    #[test]
    fn the_key_never_shows_in_debug_output() {
        let client = HttpHermesClient::new("https://h.example/", ApiKey::new("s3cret".into()));
        assert_eq!(format!("{:?}", client.api_key), "ApiKey(<redacted>)");
        assert_eq!(client.base_url, "https://h.example");
    }

    #[test]
    fn the_bearer_header_carries_the_key() {
        assert_eq!(ApiKey::new("k".into()).bearer_header(), "Bearer k");
    }
}
