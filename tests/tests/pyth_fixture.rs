//! The Pyth pull adapter against hand-built `PriceUpdateV2` accounts.
//!
//! FIXTURE DATA: these accounts are written straight into the in-process chain
//! with the Pyth receiver as owner. They carry no Wormhole or Pyth signatures; they
//! reach edge cases real data cannot (partial verification, exact lag limits).
//! Real signed updates through the real receiver: `pyth_real_receiver.rs`.

use anchor_lang::prelude::Pubkey;
use anchor_lang::AnchorDeserialize;
use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::ObservedPrice;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::TestEnv;
use mintbeam_integration_tests::feeds_client::*;
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::scenario::register_pyth_feed;
use pyth_solana_receiver_sdk::price_update::VerificationLevel;
use solana_signer::Signer;

const BOUNDARY: i64 = 1_796_567_100;

/// A BTC/USD feed config that reads from the Pyth receiver.
fn pyth_btc_feed(env: &mut TestEnv) -> Pubkey {
    register_pyth_feed(env, "BTC/USD", BTC_USD_FEED_ID)
}

/// FIXTURE price around the boundary: published 1 s after it, previous 1 s before.
fn fixture_price(price: i64, conf: u64) -> ObservedPrice {
    ObservedPrice {
        price,
        conf,
        expo: PYTH_EXPONENT,
        publish_time: BOUNDARY + 1,
        prev_publish_time: BOUNDARY - 1,
    }
}

/// Write a fixture update account and return its address.
fn post_fixture(
    env: &mut TestEnv,
    feed_hex: &str,
    price: &ObservedPrice,
    level: VerificationLevel,
) -> Pubkey {
    let address = Pubkey::new_unique();
    let account = pyth_fixture_account(feed_id(feed_hex), price, level);
    env.svm
        .set_account(address, account)
        .expect("write fixture account");
    address
}

#[test]
fn read_price_returns_the_fixture_quote_as_return_data() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let price = fixture_price(BTC_PRICE_97K, 2_000_000_000);
    let update = post_fixture(&mut env, BTC_USD_FEED_ID, &price, VerificationLevel::Full);
    env.set_time(BOUNDARY + 3);
    let report = expect_ok(
        env.send(&[read_price_ix(&feed, &update)], &[]),
        "read_price",
    );
    log_compute("read_price (pyth fixture)", &report);
    let returned =
        ObservedPrice::try_from_slice(&report.return_data).expect("ObservedPrice return data");
    assert_eq!(returned, price);
}

#[test]
fn record_observation_accepts_a_full_update_straddling_the_boundary() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let price = fixture_price(BTC_PRICE_97K, 2_000_000_000);
    let update = post_fixture(&mut env, BTC_USD_FEED_ID, &price, VerificationLevel::Full);
    env.set_time(BOUNDARY + 3);
    let payer = env.payer.pubkey();
    let report = expect_ok(
        env.send(
            &[record_observation_ix(&payer, &feed, &update, BOUNDARY)],
            &[],
        ),
        "record",
    );
    log_compute("record_observation (pyth fixture, direct)", &report);
    let stored: mintbeam_feeds::PriceObservation = env.read(&observation_address(&feed, BOUNDARY));
    assert_eq!(stored.price, price);
    assert_eq!(stored.boundary_ts, BOUNDARY);
}

#[test]
fn a_partially_verified_update_is_refused() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let partial = VerificationLevel::Partial { num_signatures: 5 };
    let update = post_fixture(
        &mut env,
        BTC_USD_FEED_ID,
        &fixture_price(BTC_PRICE_97K, 1),
        partial,
    );
    env.set_time(BOUNDARY + 3);
    expect_code(
        env.send(&[read_price_ix(&feed, &update)], &[]),
        feeds_code(FeedsError::UnverifiedUpdate),
    );
}

#[test]
fn an_account_not_owned_by_the_pyth_receiver_is_refused() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let mut account = pyth_fixture_account(
        feed_id(BTC_USD_FEED_ID),
        &fixture_price(BTC_PRICE_97K, 1),
        VerificationLevel::Full,
    );
    account.owner = Pubkey::new_unique();
    let impostor = Pubkey::new_unique();
    env.svm
        .set_account(impostor, account)
        .expect("write impostor account");
    env.set_time(BOUNDARY + 3);
    expect_code(
        env.send(&[read_price_ix(&feed, &impostor)], &[]),
        feeds_code(FeedsError::WrongSourceOwner),
    );
}

#[test]
fn an_update_for_another_feed_id_is_refused() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let update = post_fixture(
        &mut env,
        ETH_USD_FEED_ID,
        &fixture_price(350_000_000_000, 1),
        VerificationLevel::Full,
    );
    env.set_time(BOUNDARY + 3);
    expect_code(
        env.send(&[read_price_ix(&feed, &update)], &[]),
        feeds_code(FeedsError::WrongFeedId),
    );
}

#[test]
fn a_stale_update_is_refused_for_reads() {
    let mut env = TestEnv::new();
    let feed = pyth_btc_feed(&mut env);
    let update = post_fixture(
        &mut env,
        BTC_USD_FEED_ID,
        &fixture_price(BTC_PRICE_97K, 1),
        VerificationLevel::Full,
    );
    env.set_time(BOUNDARY + 1 + i64::from(FIRST_FEED_LIMITS.max_price_age_secs) + 1);
    let failure = expect_code(
        env.send(&[read_price_ix(&feed, &update)], &[]),
        feeds_code(FeedsError::StalePrice),
    );
    assert!(logs_contain(&failure, "age=61s"), "{:#?}", failure.logs);
}
