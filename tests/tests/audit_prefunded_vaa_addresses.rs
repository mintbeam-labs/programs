//! Regression for the finding after the first real publication: anybody could stop
//! `publish-mainnet-prices` for under 0.001 SOL by sending lamports to one of the
//! publisher's two encoded VAA addresses, since any account there counted as a VAA. The
//! keeper's own `publish_groups` runs here, through its sender and reads, against the REAL
//! push oracle, receiver and Wormhole receiver (`SvmRpc`). Each case ends in a landed
//! publication whose price accounts hold exactly what was posted.

use anchor_lang::prelude::Pubkey;
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::push_publication::*;
use mintbeam_integration_tests::signed_updates::*;
use mintbeam_integration_tests::svm_rpc::SvmRpc;
use mintbeam_keeper::chain::fakes::NoWait;
use mintbeam_keeper::chain::sender::TransactionSender;
use mintbeam_keeper::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use mintbeam_keeper::instructions::wormhole::encoded_vaa_space;
use mintbeam_keeper::price_publisher::{publish_groups, PublishContext, PublishOutcome};
use mintbeam_keeper::publish_plan::VaaGroup;
use mintbeam_keeper::vaa_rotation::publication_vaa_addresses;
use pyth_solana_receiver_sdk::price_update::PriceUpdateV2;
use solana_keypair::Keypair;
use solana_signer::Signer;

/// The fewest lamports a plain System transfer can leave at a new address, at LiteSVM's
/// default rent (329,600 at mainnet's rent in December 2026).
const LEAST_TRANSFER: u64 = 890_880;

/// The chain, the publisher (the chain's payer) and its two VAA addresses.
fn publisher_chain() -> (SvmRpc, Keypair, [Pubkey; 2]) {
    let rpc = SvmRpc::new(oracle_env());
    let publisher = rpc.env().payer.insecure_clone();
    let addresses = publication_vaa_addresses(&publisher.pubkey());
    (rpc, publisher, addresses)
}

/// One publication of `groups` by the keeper's own code; it must land whole.
fn publish(rpc: &SvmRpc, publisher: &Keypair, groups: &[VaaGroup]) -> PublishOutcome {
    let sender = TransactionSender::new(rpc, &NoWait, publisher);
    let ctx = PublishContext {
        rpc,
        sender: &sender,
        publisher,
        micro_lamports_per_unit: 0,
    };
    let outcome = publish_groups(&ctx, groups);
    assert_eq!(outcome.error, None, "{outcome:?}");
    outcome
}

/// The mainnet case: BTC/USD and ETH/USD at the saved open.
fn open_publication(rpc: &SvmRpc, publisher: &Keypair) -> PublishOutcome {
    let outcome = publish(rpc, publisher, &open_groups_of(&["BTC/USD", "ETH/USD"]));
    assert_posted(rpc, BTC_USD_FEED_ID, REAL_OPEN);
    assert_posted(rpc, ETH_USD_FEED_ID, REAL_OPEN);
    outcome
}

/// The next window's BTC/USD: the rotation moves to the other address.
fn close_publication(rpc: &SvmRpc, publisher: &Keypair) -> PublishOutcome {
    rpc.env().set_time(REAL_CLOSE + 2);
    let outcome = publish(rpc, publisher, &btc_groups(REAL_CLOSE));
    assert_posted(rpc, BTC_USD_FEED_ID, REAL_CLOSE);
    outcome
}

fn assert_posted(rpc: &SvmRpc, feed_hex: &str, publish_time: i64) {
    let stored: PriceUpdateV2 = rpc.env().read(&shard_account(feed_hex));
    let expected = saved_update(feed_hex, publish_time).expected_price();
    assert_eq!(observed_in(&stored.price_message), expected, "{feed_hex}");
}

/// Owner and lamports at `address`.
fn holding(rpc: &SvmRpc, address: &Pubkey) -> (Pubkey, u64) {
    let account = rpc.env().svm.get_account(address).unwrap_or_default();
    (account.owner, account.lamports)
}

/// Rent of the BTC/USD and ETH/USD shard accounts, which the first publication on a fresh
/// chain creates (on mainnet they exist).
fn shard_rents(rpc: &SvmRpc) -> i128 {
    let rent = |feed_hex: &str| i128::from(rpc.env().lamports(&shard_account(feed_hex)));
    rent(BTC_USD_FEED_ID) + rent(ETH_USD_FEED_ID)
}

fn vaa_rent(rpc: &SvmRpc) -> u64 {
    rpc.env()
        .svm
        .minimum_balance_for_rent_exemption(encoded_vaa_space(292))
}

#[test]
fn a_prefunded_first_address_is_taken_over() {
    let (rpc, publisher, [a, b]) = publisher_chain();
    rpc.env().fund(&a, LEAST_TRANSFER);
    let first = open_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &a), (WORMHOLE_RECEIVER_ID, vaa_rent(&rpc)));
    let topped_up = i128::from(vaa_rent(&rpc) - LEAST_TRANSFER);
    assert_eq!(
        first.rent_moved(),
        topped_up + shard_rents(&rpc),
        "only the missing rent"
    );
    close_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &b).0, WORMHOLE_RECEIVER_ID);
    assert_eq!(holding(&rpc, &a).1, 0, "closed by the rotation");
}

#[test]
fn a_prefunded_second_address_is_taken_over_when_the_rotation_reaches_it() {
    let (rpc, publisher, [a, b]) = publisher_chain();
    rpc.env().fund(&b, LEAST_TRANSFER);
    open_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &a).0, WORMHOLE_RECEIVER_ID);
    let second = close_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &b), (WORMHOLE_RECEIVER_ID, vaa_rent(&rpc)));
    assert_eq!(
        second.landed.len(),
        2,
        "no lone close: A was closed beside B's take-over"
    );
}

#[test]
fn both_prefunded_addresses_are_taken_over_in_turn() {
    let (rpc, publisher, [a, b]) = publisher_chain();
    rpc.env().fund(&a, LEAST_TRANSFER);
    rpc.env().fund(&b, LEAST_TRANSFER);
    let first = open_publication(&rpc, &publisher);
    let second = close_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &b), (WORMHOLE_RECEIVER_ID, vaa_rent(&rpc)));
    assert_eq!(holding(&rpc, &a).1, 0);
    let (rent, stranger) = (i128::from(vaa_rent(&rpc)), i128::from(LEAST_TRANSFER));
    assert_eq!(first.rent_moved(), rent - stranger + shard_rents(&rpc));
    assert_eq!(
        second.rent_moved(),
        -stranger,
        "B's top-up, less A's whole rent back"
    );
}

#[test]
fn an_address_funded_above_the_rent_is_taken_without_a_top_up_and_swept_at_the_close() {
    let (rpc, publisher, [a, _]) = publisher_chain();
    let above = 5_000_000;
    rpc.env().fund(&a, above);
    let first = open_publication(&rpc, &publisher);
    assert_eq!(holding(&rpc, &a), (WORMHOLE_RECEIVER_ID, above));
    assert_eq!(first.rent_moved(), shard_rents(&rpc), "no VAA rent");
    let second = close_publication(&rpc, &publisher);
    let moved = i128::from(vaa_rent(&rpc)) - i128::from(above);
    assert_eq!(
        second.rent_moved(),
        moved,
        "a negative rent move, not an error"
    );
    assert!(moved < 0);
}

#[test]
fn another_programs_account_at_an_address_is_reported_and_left_alone() {
    let (rpc, publisher, [a, b]) = publisher_chain();
    let foreign = solana_account::Account {
        lamports: LEAST_TRANSFER,
        owner: mintbeam_feeds::ID,
        ..Default::default()
    };
    rpc.env().svm.set_account(a, foreign.clone()).unwrap();
    let first = open_publication(&rpc, &publisher);
    assert_eq!(first.foreign_vaa_accounts, vec![(a, mintbeam_feeds::ID)]);
    assert_eq!(holding(&rpc, &b).0, WORMHOLE_RECEIVER_ID);
    let second = close_publication(&rpc, &publisher);
    assert_eq!(
        second.landed.len(),
        3,
        "its own VAA closed alone, then written again"
    );
    assert_eq!(rpc.env().svm.get_account(&a), Some(foreign));
}
