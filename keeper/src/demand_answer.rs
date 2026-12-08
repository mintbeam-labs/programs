//! What one demand answer means for one series. The contract, shared with the web app:
//!
//! ```json
//! {"serverMs": 1796760000000, "series": {"BTC/USD:300": {"wantedUntilMs": 1796760600000}}}
//! ```
//!
//! keyed by the keeper's series label. A series is wanted while the keeper's wall clock is
//! before `wantedUntilMs`. Everything else fails closed: a missing series, a malformed
//! body, a non-2xx answer, an unreachable URL, or an answer whose `serverMs` is more than
//! [`MAX_DEMAND_SKEW_MS`] from the keeper's clock (a stale cache or a wrong clock).

use serde_json::Value;

use crate::hermes_client::FetchError;

/// How far `serverMs` may be from the keeper's clock when the answer arrives. NTP keeps
/// two servers within a second; this leaves room for a short HTTP cache.
pub const MAX_DEMAND_SKEW_MS: i64 = 30_000;
/// The shape quoted in malformed-answer errors.
const DEMAND_SHAPE: &str =
    r#"{"serverMs": <ms>, "series": {"<SYMBOL>:<WINDOW>": {"wantedUntilMs": <ms>}}}"#;
/// Offending values are quoted up to this many characters.
const QUOTE_CHARS: usize = 80;

/// The parts of a well-formed answer that concern one series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemandAnswer {
    pub server_ms: i64,
    /// `None` when the answer does not name the series.
    pub wanted_until_ms: Option<i64>,
}

/// Whether the series is wanted now, and if not, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DemandVerdict {
    Wanted {
        until_ms: i64,
    },
    /// The answer does not name the series.
    NotListed,
    Expired {
        until_ms: i64,
    },
    Unreachable(String),
    HttpStatus(u16),
    Malformed(String),
    Skewed {
        server_ms: i64,
        keeper_ms: i64,
    },
}

impl DemandVerdict {
    /// Example: `DemandVerdict::Wanted { until_ms: 9 }.is_wanted()`.
    pub fn is_wanted(&self) -> bool {
        matches!(self, DemandVerdict::Wanted { .. })
    }

    /// A short stable name for logs; a change of it is what gets logged.
    ///
    /// Example: `DemandVerdict::HttpStatus(503).kind() == "http_status"`.
    pub fn kind(&self) -> &'static str {
        match self {
            DemandVerdict::Wanted { .. } => "wanted",
            DemandVerdict::NotListed => "not_listed",
            DemandVerdict::Expired { .. } => "expired",
            DemandVerdict::Unreachable(_) => "unreachable",
            DemandVerdict::HttpStatus(_) => "http_status",
            DemandVerdict::Malformed(_) => "malformed",
            DemandVerdict::Skewed { .. } => "skewed",
        }
    }

    /// One sentence for the log line.
    ///
    /// Example: `DemandVerdict::NotListed.describe()`.
    pub fn describe(&self) -> String {
        match self {
            DemandVerdict::Wanted { until_ms } => format!("wanted until {until_ms} ms"),
            DemandVerdict::NotListed => "the demand answer does not name this series".into(),
            DemandVerdict::Expired { until_ms } => format!("demand ended at {until_ms} ms"),
            DemandVerdict::Unreachable(reason) => format!("demand URL unreachable: {reason}"),
            DemandVerdict::HttpStatus(code) => format!("demand URL answered HTTP {code}, expected 2xx"),
            DemandVerdict::Malformed(reason) => format!("demand answer malformed: {reason}"),
            DemandVerdict::Skewed { server_ms, keeper_ms } => format!(
                "demand answer stamped serverMs={server_ms}, keeper clock {keeper_ms} ms, expected within {MAX_DEMAND_SKEW_MS} ms"
            ),
        }
    }
}

/// The verdict-to-be of one fetch made at `keeper_ms`: the answer, or why there is none.
///
/// Example: `receive_demand(client.demand_body(), "BTC/USD:300", clock.unix_ms())`.
pub fn receive_demand(
    fetched: Result<String, FetchError>,
    label: &str,
    keeper_ms: i64,
) -> Result<DemandAnswer, DemandVerdict> {
    let body = fetched.map_err(|error| match error {
        FetchError::Status { code, .. } => DemandVerdict::HttpStatus(code),
        FetchError::Transport(reason) => DemandVerdict::Unreachable(reason),
    })?;
    let answer = parse_demand_answer(&body, label).map_err(DemandVerdict::Malformed)?;
    if (answer.server_ms - keeper_ms).abs() > MAX_DEMAND_SKEW_MS {
        let server_ms = answer.server_ms;
        return Err(DemandVerdict::Skewed {
            server_ms,
            keeper_ms,
        });
    }
    Ok(answer)
}

/// What a received answer means at `now_ms`.
///
/// Example: `demand_verdict_at(&received, clock.unix_ms()).is_wanted()`.
pub fn demand_verdict_at(
    received: &Result<DemandAnswer, DemandVerdict>,
    now_ms: i64,
) -> DemandVerdict {
    let answer = match received {
        Ok(answer) => answer,
        Err(verdict) => return verdict.clone(),
    };
    match answer.wanted_until_ms {
        None => DemandVerdict::NotListed,
        Some(until_ms) if now_ms < until_ms => DemandVerdict::Wanted { until_ms },
        Some(until_ms) => DemandVerdict::Expired { until_ms },
    }
}

/// Parse an answer body for the series `label`; entries of other series are not read.
///
/// Example: `parse_demand_answer(&body, "BTC/USD:300")?.wanted_until_ms`.
pub fn parse_demand_answer(body: &str, label: &str) -> Result<DemandAnswer, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| {
        format!(
            "body '{}' is not JSON ({e}), expected {DEMAND_SHAPE}",
            quote(body)
        )
    })?;
    let server_ms = whole_ms(&root["serverMs"], "serverMs")?;
    let Some(series) = root["series"].as_object() else {
        let found = quote(&root["series"].to_string());
        return Err(format!("series is '{found}', expected {DEMAND_SHAPE}"));
    };
    let wanted_until_ms = match series.get(label) {
        None => None,
        Some(entry) => Some(whole_ms(&entry["wantedUntilMs"], label)?),
    };
    Ok(DemandAnswer {
        server_ms,
        wanted_until_ms,
    })
}

/// A whole number of milliseconds, or an error quoting what `field` held.
fn whole_ms(value: &Value, field: &str) -> Result<i64, String> {
    value.as_i64().ok_or_else(|| {
        let found = quote(&value.to_string());
        format!("{field} holds '{found}', expected whole milliseconds as in {DEMAND_SHAPE}")
    })
}

fn quote(text: &str) -> String {
    text.chars().take(QUOTE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABEL: &str = "BTC/USD:300";
    const NOW: i64 = 1_796_760_000_000;

    fn body(until_ms: i64) -> String {
        format!(
            r#"{{"serverMs": {NOW}, "series": {{"{LABEL}": {{"wantedUntilMs": {until_ms}}}}}}}"#
        )
    }

    #[test]
    fn the_contract_example_parses() {
        let answer = parse_demand_answer(&body(NOW + 600_000), LABEL).unwrap();
        let expected = DemandAnswer {
            server_ms: NOW,
            wanted_until_ms: Some(NOW + 600_000),
        };
        assert_eq!(answer, expected);
    }

    #[test]
    fn a_series_is_wanted_only_before_its_deadline() {
        let received = receive_demand(Ok(body(NOW + 60_000)), LABEL, NOW);
        assert!(demand_verdict_at(&received, NOW + 59_999).is_wanted());
        let at_deadline = demand_verdict_at(&received, NOW + 60_000);
        let expected = DemandVerdict::Expired {
            until_ms: NOW + 60_000,
        };
        assert_eq!(at_deadline, expected);
    }

    #[test]
    fn a_missing_series_is_not_wanted_and_other_series_are_not_read() {
        let text = format!(r#"{{"serverMs": {NOW}, "series": {{"ETH/USD:300": "junk"}}}}"#);
        let received = receive_demand(Ok(text), LABEL, NOW);
        assert_eq!(demand_verdict_at(&received, NOW), DemandVerdict::NotListed);
    }

    #[test]
    fn malformed_bodies_fail_closed_and_quote_the_offending_value() {
        let cases = [
            ("<html>busy</html>", "body '<html>busy</html>' is not JSON"),
            (r#"{"series": {}}"#, "serverMs holds 'null'"),
            (r#"{"serverMs": 1.5, "series": {}}"#, "serverMs holds '1.5'"),
            (r#"{"serverMs": 1, "series": []}"#, "series is '[]'"),
            (
                r#"{"serverMs": 1, "series": {"BTC/USD:300": {"wantedUntilMs": "soon"}}}"#,
                "BTC/USD:300 holds '\"soon\"'",
            ),
        ];
        for (text, reason) in cases {
            let received = receive_demand(Ok(text.into()), LABEL, 1);
            let Err(DemandVerdict::Malformed(found)) = &received else {
                panic!("{text}: expected malformed, got {received:?}");
            };
            assert!(found.contains(reason), "{found}");
            assert!(!demand_verdict_at(&received, 0).is_wanted());
        }
    }

    #[test]
    fn http_and_transport_failures_fail_closed() {
        let status = FetchError::Status {
            code: 502,
            url: "https://site.example".into(),
        };
        let received = receive_demand(Err(status), LABEL, NOW);
        assert_eq!(received, Err(DemandVerdict::HttpStatus(502)));
        let refused = FetchError::Transport("refused".into());
        let received = receive_demand(Err(refused), LABEL, NOW);
        assert_eq!(demand_verdict_at(&received, NOW).kind(), "unreachable");
    }

    #[test]
    fn an_answer_stamped_far_from_the_keeper_clock_fails_closed() {
        let late = NOW + MAX_DEMAND_SKEW_MS + 1;
        let received = receive_demand(Ok(body(NOW + 600_000)), LABEL, late);
        let skewed = DemandVerdict::Skewed {
            server_ms: NOW,
            keeper_ms: late,
        };
        assert_eq!(received, Err(skewed));
        let close = receive_demand(Ok(body(NOW + 600_000)), LABEL, NOW + MAX_DEMAND_SKEW_MS);
        assert!(close.is_ok());
    }

    #[test]
    fn verdicts_describe_themselves_with_their_numbers() {
        assert_eq!(DemandVerdict::HttpStatus(503).kind(), "http_status");
        assert!(DemandVerdict::HttpStatus(503).describe().contains("503"));
        let skewed = DemandVerdict::Skewed {
            server_ms: 1,
            keeper_ms: 40_002,
        };
        assert!(skewed.describe().contains("serverMs=1") && skewed.describe().contains("40002"));
    }
}
