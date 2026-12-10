//! The RELEASE build of `mintbeam_feeds` (`target/deploy`, built without the
//! test-only `mock-oracle` feature) cannot accept mock prices, and still reads real
//! signed Pyth updates. Every other test runs the mock-enabled test build.

use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::{PriceObservation, PriceSource, PriceSourceKind};
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::TestEnv;
use mintbeam_integration_tests::feeds_client::*;
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::pyth_posting::post_signed_update;
use mintbeam_integration_tests::pyth_receiver::install_pyth_receiver;
use mintbeam_integration_tests::scenario::register_pyth_feed;
use mintbeam_integration_tests::signed_updates::*;
use solana_keypair::Keypair;
use solana_signer::Signer;

/// A chain whose feeds program is the release binary (the mainnet one with `mainnet`).
fn release_env() -> TestEnv {
    let mut env = TestEnv::new();
    env.add_program_file(mintbeam_feeds::ID, release_feeds_path());
    env
}

/// A mock price account exists; only registering a feed on it is in question.
fn initialize_mock_account(env: &mut TestEnv, id: [u8; 32]) {
    let ix = initialize_mock_feed_ix(&env.payer.pubkey(), id, PYTH_EXPONENT);
    expect_ok(env.send(&[ix], &[]), "initialize mock account");
}

#[test]
fn the_release_build_refuses_to_register_a_mock_feed() {
    let mut env = release_env();
    let id = feed_id(BTC_USD_FEED_ID);
    initialize_mock_account(&mut env, id);
    let source = PriceSource {
        kind: PriceSourceKind::MockOracle,
        feed_id: id,
    };
    let register = register_feed_ix(
        &env.payer.pubkey(),
        symbol("BTC/USD"),
        source,
        FIRST_FEED_LIMITS,
    );
    let disabled = feeds_code(FeedsError::SourceKindDisabled);
    let failure = expect_code(env.send(&[register], &[]), disabled);
    let explained = logs_contain(&failure, "compiled out of this build");
    assert!(explained, "{:#?}", failure.logs);
}

#[test]
fn the_release_build_records_a_real_signed_pyth_update() {
    let mut env = release_env();
    install_pyth_receiver(&mut env);
    env.set_time(REAL_OPEN + 2);
    let feed = register_pyth_feed(&mut env, "BTC/USD", BTC_USD_FEED_ID);
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let price_update = Keypair::new();
    post_signed_update(&mut env, &open, &price_update).unwrap_or_else(|f| panic!("{:?}", f.error));
    let ix = record_observation_ix(
        &env.payer.pubkey(),
        &feed,
        &price_update.pubkey(),
        REAL_OPEN,
    );
    log_compute(
        "record_observation(release, real pyth)",
        &expect_ok(env.send(&[ix], &[]), "record"),
    );
    let observation: PriceObservation = env.read(&observation_address(&feed, REAL_OPEN));
    assert_eq!(observation.price, open.expected_price());
}
