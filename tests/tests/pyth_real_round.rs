//! A full Up/Down round on REAL signed BTC/USD prices for the window
//! 2026-12-06T21:10:00Z to 21:15:00Z: each boundary's Hermes update is posted
//! through the real Pyth receiver, captured by `mintbeam_predict`, and the round
//! resolves the deployed pm-AMM by CPI. Plus the boundary rule on real data.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::PriceObservation;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::TestEnv;
use mintbeam_integration_tests::feeds_client::{observation_address, record_observation_ix};
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::pyth_posting::post_signed_update;
use mintbeam_integration_tests::pyth_receiver::post_update_atomic_ix;
use mintbeam_integration_tests::scenario::*;
use mintbeam_integration_tests::signed_updates::*;
use mintbeam_predict::events::RoundClosed;
use mintbeam_predict::{pm_amm, RoundBoundary, RoundOutcome};
use solana_keypair::Keypair;
use solana_signer::Signer;

const MARKET_ID: u64 = 0x5eed_0101;
/// AMM `winning_side` encoding (pm-AMM `state.rs`): 1 = YES, 2 = NO.
const AMM_NO: u8 = 2;

/// Pyth-backed deployment with the real window's round opened 100 s ahead and funded.
fn opened_real_round() -> Deployment {
    let mut d = Deployment::new_pyth();
    d.env.set_time(REAL_OPEN - 100);
    expect_ok(d.open_round(REAL_OPEN, MARKET_ID), "open_round");
    expect_ok(d.provide_liquidity(MARKET_ID, 100 * USDC), "deposit");
    d
}

/// Post `update` into the keeper's price account and point captures at it.
fn post_for_capture(d: &mut Deployment, update: &SignedUpdate, price_update: &Keypair) {
    post_signed_update(&mut d.env, update, price_update)
        .unwrap_or_else(|f| panic!("posting failed: {:?}\n{:#?}", f.error, f.logs));
    d.price_source = price_update.pubkey();
}

/// 2 s after the boundary: post its real update, then capture it.
fn capture_real(
    d: &mut Deployment,
    boundary: RoundBoundary,
    update: &SignedUpdate,
    price_update: &Keypair,
) {
    d.env.set_time(boundary_time(REAL_OPEN, boundary) + 2);
    post_for_capture(d, update, price_update);
    let report = expect_ok(d.capture(REAL_OPEN, boundary), "capture_observation");
    log_compute("capture_observation(real pyth)", &report);
}

/// The real window's round with both boundaries captured from real signed updates,
/// posted into one reused price account.
fn captured_real_round() -> Deployment {
    let mut d = opened_real_round();
    let price_update = Keypair::new();
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    capture_real(&mut d, RoundBoundary::Open, &open, &price_update);
    let close = saved_update(BTC_USD_FEED_ID, REAL_CLOSE);
    capture_real(&mut d, RoundBoundary::Close, &close, &price_update);
    d
}

#[test]
fn the_round_stores_exactly_the_signed_open_and_close_prices() {
    let round = captured_real_round().round(REAL_OPEN);
    let open = round.open.expect("open captured").price;
    let close = round.close.expect("close captured").price;
    assert_eq!(
        open,
        saved_update(BTC_USD_FEED_ID, REAL_OPEN).expected_price()
    );
    assert_eq!(
        close,
        saved_update(BTC_USD_FEED_ID, REAL_CLOSE).expected_price()
    );
}

#[test]
fn a_round_on_real_btc_prices_resolves_down_through_the_amm() {
    let mut d = captured_real_round();
    let resolve = expect_ok(d.resolve(REAL_OPEN, MARKET_ID), "resolve_round");
    log_compute("resolve_round(real pyth)", &resolve);
    assert!(
        invoked_by_cpi(&resolve, &pm_amm::ID),
        "resolve_market must run as a CPI"
    );
    // 46,458.46 USD at the close < 46,568.25 USD at the open.
    assert_eq!(d.round(REAL_OPEN).outcome, RoundOutcome::Down);
    let market = d.market(MARKET_ID);
    assert!(market.resolved);
    assert_eq!(market.winning_side, AMM_NO);
}

#[test]
fn the_open_update_cannot_settle_the_close_boundary() {
    let mut d = opened_real_round();
    let price_update = Keypair::new();
    capture_real(
        &mut d,
        RoundBoundary::Open,
        &saved_update(BTC_USD_FEED_ID, REAL_OPEN),
        &price_update,
    );
    d.env.set_time(REAL_CLOSE + 2);
    let stale = d.capture(REAL_OPEN, RoundBoundary::Close);
    expect_code(stale, feeds_code(FeedsError::BoundaryOutsideUpdateInterval));
}

#[test]
fn the_close_update_cannot_record_the_open_boundary() {
    let mut d = Deployment::new_pyth();
    d.env.set_time(REAL_CLOSE + 2);
    post_for_capture(
        &mut d,
        &saved_update(BTC_USD_FEED_ID, REAL_CLOSE),
        &Keypair::new(),
    );
    let ix = record_observation_ix(&d.env.payer.pubkey(), &d.feed, &d.price_source, REAL_OPEN);
    expect_code(
        d.env.send(&[ix], &[]),
        feeds_code(FeedsError::BoundaryOutsideUpdateInterval),
    );
}

#[test]
fn a_genuine_update_of_another_feed_is_refused() {
    let mut d = opened_real_round();
    d.env.set_time(REAL_OPEN + 2);
    post_for_capture(
        &mut d,
        &saved_update(SOL_USD_FEED_ID, REAL_OPEN),
        &Keypair::new(),
    );
    let result = d.capture(REAL_OPEN, RoundBoundary::Open);
    expect_code(result, feeds_code(FeedsError::WrongFeedId));
}

#[test]
fn a_partial_update_from_the_atomic_path_is_refused() {
    let mut d = opened_real_round();
    d.env.set_time(REAL_OPEN + 2);
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let price_update = Keypair::new();
    let ix = post_update_atomic_ix(
        &d.env.payer.pubkey(),
        &price_update.pubkey(),
        &open.vaa,
        &open.merkle_update,
    );
    expect_ok(d.env.send(&[ix], &[&price_update]), "post_update_atomic");
    d.price_source = price_update.pubkey();
    let result = d.capture(REAL_OPEN, RoundBoundary::Open);
    expect_code(result, feeds_code(FeedsError::UnverifiedUpdate));
}

/// Register `text` on Pyth, post its real update at `REAL_OPEN`, record the boundary.
fn record_real_open(
    env: &mut TestEnv,
    text: &str,
    feed_hex: &str,
) -> (PriceObservation, SignedUpdate) {
    let feed: Pubkey = register_pyth_feed(env, text, feed_hex);
    let update = saved_update(feed_hex, REAL_OPEN);
    let price_update = Keypair::new();
    post_signed_update(env, &update, &price_update)
        .unwrap_or_else(|f| panic!("{text}: {:?}", f.error));
    let ix = record_observation_ix(
        &env.payer.pubkey(),
        &feed,
        &price_update.pubkey(),
        REAL_OPEN,
    );
    expect_ok(env.send(&[ix], &[]), "record_observation");
    (env.read(&observation_address(&feed, REAL_OPEN)), update)
}

#[test]
fn real_sol_and_eth_updates_are_recorded_with_their_signed_values() {
    let mut env = TestEnv::new();
    mintbeam_integration_tests::pyth_receiver::install_pyth_receiver(&mut env);
    env.set_time(REAL_OPEN + 2);
    for (text, feed_hex) in [("SOL/USD", SOL_USD_FEED_ID), ("ETH/USD", ETH_USD_FEED_ID)] {
        let (observation, update) = record_real_open(&mut env, text, feed_hex);
        assert_eq!(observation.price, update.expected_price(), "{text}");
        assert_eq!(observation.boundary_ts, REAL_OPEN);
    }
}

#[test]
fn the_real_round_closes_after_retention_and_its_facts_carry_the_signed_prices() {
    let mut d = captured_real_round();
    expect_ok(d.resolve(REAL_OPEN, MARKET_ID), "resolve_round");
    let resolved_at = d.round(REAL_OPEN).resolved_at;
    d.env.set_time(resolved_at + i64::from(RETENTION_SECS));
    let report = expect_ok(d.close_round(REAL_OPEN), "close_round");
    let facts = emitted::<RoundClosed>(&report).remove(0).1;
    let signed_open = saved_update(BTC_USD_FEED_ID, REAL_OPEN).expected_price();
    let signed_close = saved_update(BTC_USD_FEED_ID, REAL_CLOSE).expected_price();
    assert_eq!(facts.open.map(|c| c.price), Some(signed_open));
    assert_eq!(facts.close.map(|c| c.price), Some(signed_close));
    assert_eq!(facts.outcome, RoundOutcome::Down);
    let observations = [REAL_OPEN, REAL_CLOSE].map(|t| observation_address(&d.feed, t));
    assert!(observations.iter().all(|key| d.env.lamports(key) == 0));
}
