//! Manual check of the real Hermes client (not run by the tests): fetch one
//! boundary update, apply the program's boundary rule, print the result as JSON.
//! The key comes from `PYTH_API_KEY` and is never printed.
//!
//! Usage: `fetch_boundary <feed id hex> <boundary unix time> [payload output file]`

use std::time::{SystemTime, UNIX_EPOCH};

use mintbeam_feeds::FeedLimits;
use mintbeam_keeper::hermes_client::HERMES_PUBLIC_BASE;
use mintbeam_keeper::{fetch_boundary_update, ApiKey, BoundaryUpdate, FeedId, HttpHermesClient};

/// The first feed's limits (60 s age, 5 s boundary lag, 50 bps confidence).
const FIRST_FEED_LIMITS: FeedLimits = FeedLimits {
    max_price_age_secs: 60,
    max_boundary_lag_secs: 5,
    max_confidence_bps: 50,
};

fn main() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [feed, boundary, rest @ ..] = arguments.as_slice() else {
        return Err(
            "usage: fetch_boundary <feed id hex> <boundary unix time> [payload file]".into(),
        );
    };
    let feed = FeedId::from_hex(feed)?;
    let boundary: i64 = boundary
        .parse()
        .map_err(|_| format!("boundary {boundary:?}, expected unix seconds"))?;
    let key = std::env::var("PYTH_API_KEY").map_err(|_| "PYTH_API_KEY is not set".to_string())?;
    let client = HttpHermesClient::new(HERMES_PUBLIC_BASE, ApiKey::new(key));
    let update = fetch_boundary_update(&client, &feed, boundary, &FIRST_FEED_LIMITS, unix_now())
        .map_err(|refusal| format!("refused: {refusal:?}"))?;
    if let Some(path) = rest.first() {
        std::fs::write(path, &update.payload).map_err(|e| format!("{path}: {e}"))?;
    }
    println!("{}", summary_json(&update));
    Ok(())
}

fn unix_now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970");
    elapsed.as_secs() as i64
}

fn summary_json(update: &BoundaryUpdate) -> String {
    let price = &update.observed;
    format!(
        "{{\"boundary\":{},\"price\":{},\"conf\":{},\"expo\":{},\"publish_time\":{},\"prev_publish_time\":{},\"payload_bytes\":{},\"vaa_bytes\":{},\"slot\":{}}}",
        update.boundary, price.price, price.conf, price.expo, price.publish_time,
        price.prev_publish_time, update.payload.len(), update.signed.vaa.len(), update.slot
    )
}
