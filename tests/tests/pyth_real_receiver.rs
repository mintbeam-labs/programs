//! REAL signed Pyth updates (saved from Hermes) through the REAL Pyth receiver and
//! Wormhole receiver binaries, dumped read-only from mainnet-beta, with the real
//! receiver config, treasury and guardian set accounts. Nothing here is hand-built.

use anchor_lang::prelude::Pubkey;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::{TestEnv, TxFailure, TxReport, PACKET_DATA_SIZE};
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::pyth_posting::*;
use mintbeam_integration_tests::pyth_receiver::*;
use mintbeam_integration_tests::signed_updates::*;
use pyth_solana_receiver_sdk::price_update::{PriceUpdateV2, VerificationLevel};
use solana_keypair::Keypair;
use solana_signer::Signer;

/// LiteSVM's default fee, as on mainnet: 5,000 lamports per signature.
const LAMPORTS_PER_SIGNATURE: u64 = 5_000;
/// A byte inside `r` of the VAA's first guardian signature.
const FIRST_SIGNATURE_R_BYTE: usize = VAA_SIGNATURES_OFFSET + 6;

fn receiver_env() -> TestEnv {
    let mut env = TestEnv::new();
    install_pyth_receiver(&mut env);
    env.set_time(REAL_OPEN + 2);
    env
}

fn verify_only(env: &mut TestEnv, update: &SignedUpdate) -> Result<TxReport, TxFailure> {
    verify_vaa(env, &update.vaa).map(|(_, report)| report)
}

fn post_or_panic(
    env: &mut TestEnv,
    update: &SignedUpdate,
    price_update: &Keypair,
) -> PostingReceipt {
    post_signed_update(env, update, price_update)
        .unwrap_or_else(|f| panic!("posting failed: {:?}\n{:#?}", f.error, f.logs))
}

/// A receiver chain with the real BTC open already posted into a fresh account.
fn env_with_posted_open() -> (TestEnv, Keypair, PostingReceipt) {
    let mut env = receiver_env();
    let price_update = Keypair::new();
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let receipt = post_or_panic(&mut env, &open, &price_update);
    (env, price_update, receipt)
}

#[test]
fn the_signed_btc_open_is_posted_in_two_transactions() {
    let (_, _, receipt) = env_with_posted_open();
    let [verify, post] = receipt.transactions.as_slice() else {
        panic!(
            "expected 2 transactions, got {}",
            receipt.transactions.len()
        )
    };
    log_transaction("tx1 create+init+write+verify_encoded_vaa_v1", verify);
    log_transaction("tx2 post_update+close_encoded_vaa", post);
    assert!(verify.wire_bytes <= PACKET_DATA_SIZE && post.wire_bytes <= PACKET_DATA_SIZE);
}

#[test]
fn the_posted_btc_open_is_full_and_carries_the_signed_values() {
    let (env, price_update, _) = env_with_posted_open();
    let stored: PriceUpdateV2 = env.read(&price_update.pubkey());
    assert_eq!(stored.verification_level, VerificationLevel::Full);
    assert_eq!(stored.price_message.feed_id, feed_id(BTC_USD_FEED_ID));
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    assert_eq!(observed_in(&stored.price_message), open.expected_price());
    assert_eq!(stored.write_authority, env.payer.pubkey());
}

#[test]
fn wormhole_takes_three_of_five_guardian_signatures_as_quorum_and_refuses_two() {
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    assert_eq!(open.signature_count(), 3, "Hermes VAAs carry 3 signatures");
    expect_ok(verify_only(&mut receiver_env(), &open), "verify 3 of 5");
    let two = open.with_signatures_kept(2);
    expect_code(verify_only(&mut receiver_env(), &two), WORMHOLE_NO_QUORUM);
}

#[test]
fn both_guardian_subsets_hermes_served_verify() {
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let close = saved_update(BTC_USD_FEED_ID, REAL_CLOSE);
    assert_eq!(
        (open.guardian_indexes(), close.guardian_indexes()),
        (vec![1, 2, 3], vec![0, 1, 2])
    );
    expect_ok(
        verify_only(&mut receiver_env(), &open),
        "verify guardians 1,2,3",
    );
    expect_ok(
        verify_only(&mut receiver_env(), &close),
        "verify guardians 0,1,2",
    );
}

#[test]
fn atomic_posting_stores_the_same_three_signatures_as_partial() {
    let mut env = receiver_env();
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let price_update = Keypair::new();
    let ix = post_update_atomic_ix(
        &env.payer.pubkey(),
        &price_update.pubkey(),
        &open.vaa,
        &open.merkle_update,
    );
    let report = expect_ok(env.send(&[ix], &[&price_update]), "post_update_atomic");
    log_transaction("post_update_atomic", &report);
    assert!(report.wire_bytes <= PACKET_DATA_SIZE);
    let stored: PriceUpdateV2 = env.read(&price_update.pubkey());
    assert_eq!(
        stored.verification_level,
        VerificationLevel::Partial { num_signatures: 3 }
    );
}

#[test]
fn a_flipped_signature_byte_fails_wormhole_verification() {
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let forged = open.with_flipped_vaa_byte(FIRST_SIGNATURE_R_BYTE);
    expect_code(
        verify_only(&mut receiver_env(), &forged),
        WORMHOLE_INVALID_SIGNATURE,
    );
}

#[test]
fn a_flipped_byte_in_the_signed_body_fails_wormhole_verification() {
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let tampered = open.with_flipped_vaa_byte(open.vaa.len() - 1);
    expect_code(
        verify_only(&mut receiver_env(), &tampered),
        WORMHOLE_INVALID_GUARDIAN_KEY_RECOVERY,
    );
}

#[test]
fn a_flipped_price_message_byte_fails_the_merkle_proof() {
    let mut env = receiver_env();
    let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);
    let (encoded_vaa, _) = verify_vaa(&mut env, &open.vaa).expect("genuine VAA verifies");
    let tampered = open.with_flipped_message_byte(40);
    let result = post_from_verified_vaa(&mut env, &encoded_vaa, &Keypair::new(), &tampered);
    expect_code(result, RECEIVER_INVALID_PRICE_UPDATE);
}

#[test]
fn the_first_posting_holds_the_price_account_rent_and_returns_the_vaa_rent() {
    let (env, price_update, receipt) = env_with_posted_open();
    let rent = env
        .svm
        .minimum_balance_for_rent_exemption(PriceUpdateV2::LEN);
    assert_eq!(env.lamports(&price_update.pubkey()), rent);
    assert_eq!(
        env.lamports(&receipt.encoded_vaa),
        0,
        "encoded VAA closed in tx2"
    );
}

#[test]
fn a_later_boundary_reuses_the_price_account_and_costs_only_fees() {
    let (mut env, price_update, _) = env_with_posted_open();
    env.set_time(REAL_CLOSE + 2);
    let payer_before = env.lamports(&env.payer.pubkey());
    let close = saved_update(BTC_USD_FEED_ID, REAL_CLOSE);
    post_or_panic(&mut env, &close, &price_update);
    let spent = payer_before - env.lamports(&env.payer.pubkey());
    assert_eq!(
        spent,
        4 * LAMPORTS_PER_SIGNATURE,
        "2 transactions x 2 signatures, no rent"
    );
    let stored: PriceUpdateV2 = env.read(&price_update.pubkey());
    assert_eq!(stored.price_message.publish_time, REAL_CLOSE);
}

#[test]
fn reclaim_rent_returns_the_price_account_rent_to_the_keeper() {
    let (mut env, price_update, _) = env_with_posted_open();
    let payer: Pubkey = env.payer.pubkey();
    let (before, rent) = (env.lamports(&payer), env.lamports(&price_update.pubkey()));
    let reclaim = reclaim_rent_ix(&payer, &price_update.pubkey());
    let report = expect_ok(env.send(&[reclaim], &[]), "reclaim_rent");
    log_transaction("reclaim_rent", &report);
    assert_eq!(env.lamports(&price_update.pubkey()), 0);
    assert_eq!(env.lamports(&payer), before + rent - LAMPORTS_PER_SIGNATURE);
}
