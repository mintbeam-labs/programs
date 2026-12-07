//! The keeper's read side against real Hermes responses saved in
//! `tests/fixtures/pyth` (fetched 2026-12-06). No network: a named fake client
//! serves the files.

use std::collections::HashMap;
use std::path::PathBuf;

use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::FeedLimits;
use mintbeam_keeper::{fetch_boundary_update, FeedId, FetchError, HermesClient, Refusal};

const OPEN: i64 = 1_796_591_400;
const CLOSE: i64 = 1_796_591_700;
const LIMITS: FeedLimits = FeedLimits {
    max_price_age_secs: 60,
    max_boundary_lag_secs: 5,
    max_confidence_bps: 50,
};
const BTC: &str = "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43";
const SOL: &str = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
const ETH: &str = "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace";

/// Named fake: answers `update_at(feed, time)` with a saved response body.
struct SavedResponseClient {
    bodies: HashMap<(FeedId, i64), String>,
}

impl SavedResponseClient {
    /// The four saved responses, each under the request that produced it.
    fn real() -> Self {
        let entries = [
            (BTC, OPEN, "btc_usd"),
            (BTC, CLOSE, "btc_usd"),
            (SOL, OPEN, "sol_usd"),
            (ETH, OPEN, "eth_usd"),
        ];
        let bodies = entries
            .into_iter()
            .map(|(feed, time, name)| ((id(feed), time), body(name, time)))
            .collect();
        SavedResponseClient { bodies }
    }

    /// Serve `body` for the request (feed, time), replacing what was there.
    fn serving(mut self, feed: &str, time: i64, body: String) -> Self {
        self.bodies.insert((id(feed), time), body);
        self
    }
}

impl HermesClient for SavedResponseClient {
    fn update_at(&self, feed: &FeedId, publish_time: i64) -> Result<String, FetchError> {
        let url = format!("fixture://{}/{publish_time}", feed.to_hex());
        self.bodies
            .get(&(*feed, publish_time))
            .cloned()
            .ok_or(FetchError::Status { code: 404, url })
    }
}

fn id(hex: &str) -> FeedId {
    FeedId::from_hex(hex).expect("fixture feed id")
}

fn body(name: &str, time: i64) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../tests/fixtures/pyth/{name}_{time}.json"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_real_btc_open_is_accepted_with_the_signed_values() {
    let update = fetch_boundary_update(
        &SavedResponseClient::real(),
        &id(BTC),
        OPEN,
        &LIMITS,
        OPEN + 2,
    )
    .unwrap();
    assert_eq!(update.observed.price, 4_656_824_955_344);
    assert_eq!(update.observed.conf, 2_255_044_656);
    assert_eq!(update.observed.expo, -8);
    assert_eq!(
        (
            update.observed.publish_time,
            update.observed.prev_publish_time
        ),
        (OPEN, OPEN - 1)
    );
    assert_eq!((update.payload.len(), update.signed.vaa.len()), (631, 292));
}

#[test]
fn the_real_btc_close_and_the_sol_and_eth_opens_are_accepted() {
    let client = SavedResponseClient::real();
    for (feed, boundary) in [(BTC, CLOSE), (SOL, OPEN), (ETH, OPEN)] {
        let update = fetch_boundary_update(&client, &id(feed), boundary, &LIMITS, boundary + 2);
        let update = update.unwrap_or_else(|refusal| panic!("{feed} at {boundary}: {refusal:?}"));
        assert_eq!(update.observed.publish_time, boundary);
    }
}

#[test]
fn an_update_for_another_boundary_is_refused_by_the_program_rule() {
    let client = SavedResponseClient::real().serving(BTC, CLOSE, body("btc_usd", OPEN));
    let refusal = fetch_boundary_update(&client, &id(BTC), CLOSE, &LIMITS, CLOSE + 2).unwrap_err();
    let Refusal::BoundaryRule {
        error, observed, ..
    } = refusal
    else {
        panic!("{refusal:?}")
    };
    assert_eq!(
        error as u32,
        FeedsError::BoundaryOutsideUpdateInterval as u32
    );
    assert_eq!(observed.publish_time, OPEN);
}

#[test]
fn an_update_for_another_feed_is_refused_as_missing() {
    let client = SavedResponseClient::real().serving(BTC, OPEN, body("sol_usd", OPEN));
    let refusal = fetch_boundary_update(&client, &id(BTC), OPEN, &LIMITS, OPEN + 2).unwrap_err();
    assert!(
        matches!(refusal, Refusal::FeedMissing { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_missing_update_reports_the_status() {
    let refusal = fetch_boundary_update(
        &SavedResponseClient::real(),
        &id(BTC),
        OPEN + 60,
        &LIMITS,
        OPEN,
    )
    .unwrap_err();
    assert!(
        matches!(
            refusal,
            Refusal::Fetch(FetchError::Status { code: 404, .. })
        ),
        "{refusal:?}"
    );
}

#[test]
fn a_tampered_parse_is_caught_against_the_signed_message() {
    let tampered = body("btc_usd", OPEN).replace("\"4656824955344\"", "\"4756824955344\"");
    let client = SavedResponseClient::real().serving(BTC, OPEN, tampered);
    let refusal = fetch_boundary_update(&client, &id(BTC), OPEN, &LIMITS, OPEN + 2).unwrap_err();
    assert!(
        matches!(
            refusal,
            Refusal::ParseDisagreesWithSignature { field: "price", .. }
        ),
        "{refusal:?}"
    );
}
