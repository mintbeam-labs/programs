//! AUDIT GUARD CHECK (branch audit/feeds-mainnet): sending lamports to a feed PDA before
//! it exists must not block its registration. Anchor 1.2.2 initializes a pre-funded
//! account with the System `CreateAccountAllowPrefund` instruction (SIMD-0312, active on
//! mainnet-beta since epoch 979 and on devnet since epoch 1052), so this holds only while
//! that runtime feature is active. Runs the RELEASE feeds binary.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::FeedConfig;
use mintbeam_integration_tests::env::TestEnv;
use mintbeam_integration_tests::feeds_client::feed_address;
use mintbeam_integration_tests::fixtures::{deployed_program_path, symbol, BTC_USD_FEED_ID};
use mintbeam_integration_tests::scenario::register_pyth_feed;
use solana_signer::Signer;

#[test]
fn a_feed_pda_that_already_holds_lamports_still_registers() {
    let mut env: TestEnv = TestEnv::new();
    env.add_program_file(mintbeam_feeds::ID, deployed_program_path("mintbeam_feeds"));
    let squatted: Pubkey = feed_address(&env.payer.pubkey(), &symbol("BTC/USD"));
    let rent_exempt_empty: u64 = env.svm.minimum_balance_for_rent_exemption(0);
    env.fund(&squatted, rent_exempt_empty);
    let registered: Pubkey = register_pyth_feed(&mut env, "BTC/USD", BTC_USD_FEED_ID);
    let feed: FeedConfig = env.read(&registered);
    assert_eq!(registered, squatted);
    assert_eq!(feed.authority, env.payer.pubkey());
}
