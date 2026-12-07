//! Scheduling rules: rounds opened ahead of time, shared boundaries, Void.
//! All prices are FIXTURE data on the mock oracle.

use mintbeam_feeds::errors::FeedsError;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::fixtures::BTC_PRICE_97K;
use mintbeam_integration_tests::scenario::*;
use mintbeam_predict::errors::PredictError;
use mintbeam_predict::{RoundBoundary, RoundOutcome};

const MARKET_ID: u64 = 0x5eed_0002;
const WINDOW: i64 = WINDOW_SECS as i64;
const END: i64 = FIRST_START + WINDOW;
const DEADLINE: i64 = END + VOID_GRACE_SECS as i64;

#[test]
fn ten_future_windows_can_be_opened_and_one_beyond_the_lead_cannot() {
    let mut d = Deployment::new();
    let before = d.env.lamports(&d.market_authority);
    for k in 0..10u64 {
        let start = FIRST_START + k as i64 * WINDOW;
        expect_ok(d.open_round(start, MARKET_ID + k), "open future round");
    }
    let average_rent = (before - d.env.lamports(&d.market_authority)) / 10;
    println!("{{\"metric\":\"amm_rent_lamports_per_round_avg_of_10\",\"value\":{average_rent}}}");
    let too_far = FIRST_START + 12 * WINDOW;
    let result = d.open_round(too_far, MARKET_ID + 12);
    expect_code(result, predict_code(PredictError::RoundTooFarAhead));
}

#[test]
fn a_round_cannot_be_opened_once_its_window_has_started() {
    let mut d = Deployment::new();
    d.env.set_time(FIRST_START);
    let result = d.open_round(FIRST_START, MARKET_ID);
    expect_code(result, predict_code(PredictError::RoundAlreadyStarted));
}

#[test]
fn a_misaligned_start_is_refused() {
    let mut d = Deployment::new();
    let result = d.open_round(FIRST_START + 7, MARKET_ID);
    expect_code(result, predict_code(PredictError::WindowNotAligned));
}

#[test]
fn consecutive_rounds_share_the_boundary_observation() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open round A");
    expect_ok(d.open_round(END, MARKET_ID + 1), "open round B");
    expect_ok(
        d.settle_boundary(FIRST_START, RoundBoundary::Close, BTC_PRICE_97K),
        "A close",
    );
    // A later update replaces the oracle account, but the boundary is already fixed.
    expect_ok(
        d.publish_price(BTC_PRICE_97K + 500, NARROW_CONF, END + 3, END + 1),
        "later",
    );
    let shared = expect_ok(d.capture(END, RoundBoundary::Open), "open of B");
    log_compute("capture_observation(existing observation)", &shared);
    let a_close = d.round(FIRST_START).close.expect("A close captured");
    let b_open = d.round(END).open.expect("B open captured");
    assert_eq!(a_close.observation, b_open.observation);
    assert_eq!(b_open.price.price, BTC_PRICE_97K);
}

/// A round whose open was captured and whose close never was.
fn round_missing_its_close() -> Deployment {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let open = d.settle_boundary(FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    expect_ok(open, "open");
    d
}

#[test]
fn a_missing_close_keeps_the_round_pending_up_to_the_deadline() {
    let mut d = round_missing_its_close();
    d.env.set_time(DEADLINE);
    let early = d.resolve(FIRST_START, MARKET_ID);
    expect_code(early, predict_code(PredictError::ObservationPending));
}

#[test]
fn a_missing_close_voids_the_round_after_the_deadline_and_resolves_no() {
    let mut d = round_missing_its_close();
    d.env.set_time(DEADLINE + 1);
    expect_ok(
        d.publish_price(BTC_PRICE_97K + 1, NARROW_CONF, END + 1, END - 1),
        "late price",
    );
    let late = d.capture(FIRST_START, RoundBoundary::Close);
    expect_code(late, predict_code(PredictError::CaptureDeadlinePassed));
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve as Void");
    assert_eq!(d.round(FIRST_START).outcome, RoundOutcome::Void);
    assert_eq!(
        d.market(MARKET_ID).winning_side,
        2,
        "Void resolves NO on the AMM"
    );
}

#[test]
fn a_late_but_unique_update_is_still_accepted_before_the_deadline() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let (publish, prev) = (FIRST_START + 1, FIRST_START - 1);
    expect_ok(
        d.publish_price(BTC_PRICE_97K, NARROW_CONF, publish, prev),
        "posted early",
    );
    // Written at genesis with a future publish time: refused while the clock is before it.
    let premature = d.capture(FIRST_START, RoundBoundary::Open);
    expect_code(premature, feeds_code(FeedsError::PublishTimeInFuture));
    d.env.set_time(FIRST_START + 200);
    expect_ok(
        d.capture(FIRST_START, RoundBoundary::Open),
        "200 s late, same update",
    );
    let open = d.round(FIRST_START).open.expect("open captured");
    assert_eq!(open.price.publish_time, publish);
}
