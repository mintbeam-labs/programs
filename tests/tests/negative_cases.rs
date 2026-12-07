//! Rejections: early resolution, prices outside the boundary rule, wrong
//! authorities and wrong feed accounts. All prices are FIXTURE data.

use anchor_lang::error::ErrorCode as AnchorErrorCode;
use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::{PriceSource, PriceSourceKind};
use mintbeam_integration_tests::amm_client::direct_resolve_ix;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::{TxFailure, TxReport};
use mintbeam_integration_tests::feeds_client::register_feed_ix;
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::predict_client::*;
use mintbeam_integration_tests::scenario::*;
use mintbeam_predict::errors::PredictError;
use mintbeam_predict::pm_amm::types::Side;
use mintbeam_predict::RoundBoundary;
use solana_signer::Signer;

const MARKET_ID: u64 = 0x5eed_0003;
const END: i64 = FIRST_START + WINDOW_SECS as i64;

/// A deployment with an open round and its opening observation captured.
fn round_with_open_captured() -> Deployment {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    expect_ok(
        d.settle_boundary(FIRST_START, RoundBoundary::Open, BTC_PRICE_97K),
        "open",
    );
    d
}

/// Open the round, publish one FIXTURE update and try to capture the open with it.
fn capture_open_with(
    price: i64,
    conf: u64,
    publish: i64,
    prev: i64,
) -> Result<TxReport, TxFailure> {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    d.env.set_time(publish.max(FIRST_START) + 1);
    expect_ok(d.publish_price(price, conf, publish, prev), "fixture price");
    d.capture(FIRST_START, RoundBoundary::Open)
}

#[test]
fn resolving_before_the_end_is_refused() {
    let mut d = round_with_open_captured();
    d.env.set_time(END - 1);
    let result = d.resolve(FIRST_START, MARKET_ID);
    expect_code(result, predict_code(PredictError::RoundNotEnded));
}

#[test]
fn a_price_published_too_long_after_the_boundary_is_refused_with_the_offending_lag() {
    let result = capture_open_with(BTC_PRICE_97K, NARROW_CONF, FIRST_START + 6, FIRST_START - 1);
    let failure = expect_code(result, feeds_code(FeedsError::BoundaryLagTooLarge));
    let expected_log = "publish_time - boundary = 6s, expected <= 5s";
    assert!(logs_contain(&failure, expected_log), "{:#?}", failure.logs);
}

#[test]
fn a_price_published_before_the_boundary_is_refused() {
    let result = capture_open_with(BTC_PRICE_97K, NARROW_CONF, FIRST_START - 1, FIRST_START - 3);
    expect_code(
        result,
        feeds_code(FeedsError::BoundaryOutsideUpdateInterval),
    );
}

#[test]
fn a_price_wider_than_half_a_percent_counts_as_missing() {
    let wide = BTC_PRICE_97K.unsigned_abs() / 1_000 * 6; // 0.6% of the price
    let result = capture_open_with(BTC_PRICE_97K, wide, FIRST_START + 1, FIRST_START - 1);
    expect_code(result, feeds_code(FeedsError::ConfidenceTooWide));
}

#[test]
fn a_boundary_cannot_be_captured_twice() {
    let mut d = round_with_open_captured();
    let result = d.capture(FIRST_START, RoundBoundary::Open);
    expect_code(
        result,
        predict_code(PredictError::ObservationAlreadyCaptured),
    );
}

#[test]
fn nobody_but_the_series_pda_can_resolve_the_amm_market() {
    let mut d = round_with_open_captured();
    d.env.set_time(END + 1);
    let market = amm_market_addresses(MARKET_ID).market;
    let outsider = d.env.funded_keypair();
    let keeper = d.keeper.insecure_clone();
    for signer in [&outsider, &keeper] {
        let ix = direct_resolve_ix(&signer.pubkey(), &market, Side::Yes);
        expect_code(d.env.send(&[ix], &[signer]), AMM_UNAUTHORIZED);
    }
    assert!(!d.market(MARKET_ID).resolved);
}

#[test]
fn only_the_series_keeper_can_open_rounds() {
    let mut d = Deployment::new();
    let intruder = d.env.funded_keypair();
    let keys = OpenRoundKeys {
        keeper: intruder.pubkey(),
        ..d.open_keys()
    };
    let ix = open_round_ix(&keys, FIRST_START, MARKET_ID);
    let result = d.env.send(&[ix], &[&intruder]);
    expect_code(result, predict_code(PredictError::NotSeriesKeeper));
}

#[test]
fn resolve_with_an_impostor_authority_account_is_refused() {
    let mut d = round_with_open_captured();
    d.env.set_time(END + 1);
    let round = round_address(&d.series, FIRST_START);
    let market = amm_market_addresses(MARKET_ID).market;
    let ix = resolve_round_ix(&d.series, &round, &Pubkey::new_unique(), &market);
    expect_code(
        d.env.send(&[ix], &[]),
        anchor_code(AnchorErrorCode::ConstraintSeeds),
    );
}

#[test]
fn resolve_with_another_rounds_market_is_refused() {
    let mut d = round_with_open_captured();
    expect_ok(d.open_round(END + 300, MARKET_ID + 1), "second round");
    d.env.set_time(END + 1);
    let round = round_address(&d.series, FIRST_START);
    let other_market = amm_market_addresses(MARKET_ID + 1).market;
    let ix = resolve_round_ix(&d.series, &round, &d.market_authority, &other_market);
    expect_code(
        d.env.send(&[ix], &[]),
        predict_code(PredictError::WrongAmmMarket),
    );
}

#[test]
fn capturing_with_another_feed_config_is_refused() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let (sol_feed, sol_mock) = register_mock_feed(&mut d.env, "SOL/USD", SOL_USD_FEED_ID);
    d.env.set_time(FIRST_START + 2);
    let keys = CaptureKeys {
        feed: sol_feed,
        price_source: sol_mock,
        ..d.capture_keys(FIRST_START)
    };
    let ix = capture_ix(&keys, RoundBoundary::Open, FIRST_START);
    expect_code(
        d.env.send(&[ix], &[]),
        predict_code(PredictError::WrongFeed),
    );
}

#[test]
fn capturing_from_another_assets_oracle_account_is_refused() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let (_, eth_mock) = register_mock_feed(&mut d.env, "ETH/USD", ETH_USD_FEED_ID);
    d.env.set_time(FIRST_START + 2);
    let keys = CaptureKeys {
        price_source: eth_mock,
        ..d.capture_keys(FIRST_START)
    };
    let ix = capture_ix(&keys, RoundBoundary::Open, FIRST_START);
    expect_code(d.env.send(&[ix], &[]), feeds_code(FeedsError::WrongFeedId));
}

#[test]
fn resolving_twice_is_refused() {
    let mut d = round_with_open_captured();
    expect_ok(
        d.settle_boundary(FIRST_START, RoundBoundary::Close, BTC_PRICE_97K),
        "close",
    );
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "first resolve");
    let again = d.resolve(FIRST_START, MARKET_ID);
    expect_code(again, predict_code(PredictError::RoundAlreadySettled));
}

#[test]
fn registering_the_reserved_dex_source_is_refused() {
    let mut d = Deployment::new();
    let source = PriceSource {
        kind: PriceSourceKind::DexPoolSpot,
        feed_id: [1; 32],
    };
    let ix = register_feed_ix(
        &d.env.payer.pubkey(),
        symbol("XYZ/SOL"),
        source,
        FIRST_FEED_LIMITS,
    );
    let result = d.env.send(&[ix], &[]);
    expect_code(result, feeds_code(FeedsError::SourceKindNotImplemented));
}
