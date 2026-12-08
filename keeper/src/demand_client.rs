//! Our thin interface over the web app's demand endpoint, and its one real implementation.
//!
//! The optional bearer token travels only in the `Authorization` header. It is never
//! formatted into URLs, errors or `Debug`, and errors name only the endpoint's scheme and
//! host ([`endpoint_label`]), since a URL may carry credentials in its path or query.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use crate::chain::http_rpc::{describe_http_error, endpoint_label};
use crate::hermes_client::FetchError;

/// The answer is a few hundred bytes; anything past this is not one.
pub const DEMAND_BODY_LIMIT: u64 = 64 * 1024;
/// A demand poll must not hold up the round loop for long.
pub const DEMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// Environment variable holding the bearer token, if the endpoint wants one.
pub const DEMAND_TOKEN_VAR: &str = "MINTBEAM_DEMAND_TOKEN";

/// Where demand answers come from. Tests implement it with [`ScriptedDemand`].
pub trait DemandClient {
    /// Raw body of one GET of the demand URL; a non-2xx answer is an error.
    ///
    /// Example: `let body = client.demand_body()?;`
    fn demand_body(&self) -> Result<String, FetchError>;
}

/// A bearer token whose value never appears in `Debug` output.
#[derive(Clone)]
pub struct DemandToken(String);

impl DemandToken {
    /// The token in `value`, or `None` when it is unset or blank.
    ///
    /// Example: `DemandToken::from_env_value(std::env::var(DEMAND_TOKEN_VAR).ok())`.
    pub fn from_env_value(value: Option<String>) -> Option<Self> {
        value
            .filter(|token| !token.trim().is_empty())
            .map(DemandToken)
    }

    fn bearer_header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for DemandToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DemandToken(<redacted>)")
    }
}

/// Blocking HTTP(S) client for the demand URL. Redirects are not followed: the token
/// must not travel to a host nobody configured.
pub struct HttpDemandClient {
    url: String,
    token: Option<DemandToken>,
    agent: ureq::Agent,
}

impl HttpDemandClient {
    /// Example: `HttpDemandClient::new("https://site.example/api/keeper/demand", token)`.
    pub fn new(url: &str, token: Option<DemandToken>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(DEMAND_TIMEOUT))
            .max_redirects(0)
            .build()
            .into();
        HttpDemandClient {
            url: url.to_string(),
            token,
            agent,
        }
    }
}

impl DemandClient for HttpDemandClient {
    fn demand_body(&self) -> Result<String, FetchError> {
        let mut request = self.agent.get(&self.url);
        if let Some(token) = &self.token {
            request = request.header("Authorization", token.bearer_header());
        }
        let mut response = request
            .call()
            .map_err(|error| demand_fetch_error(&self.url, &error))?;
        if !response.status().is_success() {
            let code = response.status().as_u16();
            let url = endpoint_label(&self.url);
            return Err(FetchError::Status { code, url });
        }
        let body = response.body_mut().with_config().limit(DEMAND_BODY_LIMIT);
        body.read_to_string().map_err(|e| {
            let reason = describe_http_error(&self.url, &e);
            FetchError::Transport(format!("{reason}; body over {DEMAND_BODY_LIMIT} bytes?"))
        })
    }
}

/// A failed demand request as a [`FetchError`] that names only the endpoint's host.
///
/// Example: `demand_fetch_error(url, &ureq::Error::StatusCode(503))` is a 503 status.
pub fn demand_fetch_error(url: &str, error: &ureq::Error) -> FetchError {
    match error {
        ureq::Error::StatusCode(code) => FetchError::Status {
            code: *code,
            url: endpoint_label(url),
        },
        other => FetchError::Transport(describe_http_error(url, other)),
    }
}

/// Answers from a script, one per request, then "unreachable" once the script runs out.
/// A named fake for tests: no network.
#[derive(Default)]
pub struct ScriptedDemand {
    answers: RefCell<VecDeque<Result<String, FetchError>>>,
    pub requests: Cell<usize>,
}

impl ScriptedDemand {
    /// Example: `ScriptedDemand::default().then_body(r#"{"serverMs":1,"series":{}}"#)`.
    pub fn then_body(self, body: &str) -> Self {
        self.answers.borrow_mut().push_back(Ok(body.to_string()));
        self
    }

    /// Example: `ScriptedDemand::default().then_error(FetchError::Transport("refused".into()))`.
    pub fn then_error(self, error: FetchError) -> Self {
        self.answers.borrow_mut().push_back(Err(error));
        self
    }
}

impl DemandClient for ScriptedDemand {
    fn demand_body(&self) -> Result<String, FetchError> {
        self.requests.set(self.requests.get() + 1);
        let next = self.answers.borrow_mut().pop_front();
        next.unwrap_or_else(|| Err(FetchError::Transport("script ended".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripted_client_answers_in_order_then_is_unreachable() {
        let client = ScriptedDemand::default()
            .then_body("{}")
            .then_error(FetchError::Status {
                code: 503,
                url: "fake".into(),
            });
        assert_eq!(client.demand_body(), Ok("{}".to_string()));
        assert!(matches!(
            client.demand_body(),
            Err(FetchError::Status { code: 503, .. })
        ));
        assert!(matches!(
            client.demand_body(),
            Err(FetchError::Transport(_))
        ));
        assert_eq!(client.requests.get(), 3);
    }

    #[test]
    fn a_blank_or_missing_token_is_no_token() {
        assert!(DemandToken::from_env_value(None).is_none());
        assert!(DemandToken::from_env_value(Some("  ".into())).is_none());
        let token = DemandToken::from_env_value(Some("s3cret".into())).unwrap();
        assert_eq!(token.bearer_header(), "Bearer s3cret");
    }

    #[test]
    fn the_token_never_shows_in_debug_output() {
        let token = DemandToken::from_env_value(Some("s3cret".into())).unwrap();
        let client = HttpDemandClient::new("https://site.example/demand", Some(token));
        let shown = format!("{:?}", client.token);
        assert_eq!(shown, "Some(DemandToken(<redacted>))");
    }

    #[test]
    fn request_failures_name_only_the_host() {
        let url = "https://site.example/demand?key=SECRET";
        let status = demand_fetch_error(url, &ureq::Error::StatusCode(503));
        let expected = FetchError::Status {
            code: 503,
            url: "https://site.example".into(),
        };
        assert_eq!(status, expected);
        let FetchError::Transport(reason) =
            demand_fetch_error(url, &ureq::Error::BadUri(url.into()))
        else {
            panic!("expected a transport error");
        };
        assert!(reason.starts_with("https://site.example "), "{reason}");
        assert!(!reason.contains("SECRET"), "{reason}");
    }
}
