//! What `publish-mainnet-prices` sends, run against the REAL push oracle (`pythWSns…`,
//! dumped read-only from mainnet) and through it the REAL receiver and Wormhole receiver,
//! with the saved signed Hermes updates. The transactions are the keeper's own
//! (`publication_transactions`), grouped by its own `vaa_groups`. It proves that the
//! command writes the shard-0 accounts Feeds' majors read, that Feeds reads exactly the
//! posted price, and that an update no newer than the stored one changes nothing.

use anchor_lang::prelude::Pubkey;
use anchor_lang::AnchorDeserialize;
use mintbeam_feeds::ObservedPrice;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::{TestEnv, TxReport};
use mintbeam_integration_tests::fake_dex_rpc::chain_account;
use mintbeam_integration_tests::feeds_client::*;
use mintbeam_integration_tests::fixtures::*;
use mintbeam_integration_tests::pyth_receiver::install_pyth_receiver;
use mintbeam_integration_tests::scenario::register_pyth_feed;
use mintbeam_integration_tests::signed_updates::*;
use mintbeam_keeper::config::{Asset, ASSETS};
use mintbeam_keeper::instructions::push_oracle::{price_feed_address, MAJORS_SHARD};
use mintbeam_keeper::instructions::wormhole::encoded_vaa_space;
use mintbeam_keeper::price_publisher::publication_transactions;
use mintbeam_keeper::publish_plan::{vaa_groups, DueMajor, VaaGroup};
use mintbeam_keeper::vaa_rotation::{publication_vaa_addresses, vaa_rotation, vaa_slot, VaaSlot};
use mintbeam_keeper::{parse_hermes_response, split_signed_payload, SignedPayload};
use pyth_solana_receiver_sdk::price_update::{PriceUpdateV2, VerificationLevel};
use pyth_solana_receiver_sdk::PYTH_PUSH_ORACLE_ID;
use solana_keypair::Keypair;
use solana_signer::Signer;

fn oracle_env() -> TestEnv {
    let mut env = TestEnv::new();
    install_pyth_receiver(&mut env);
    env.add_program_file(
        PYTH_PUSH_ORACLE_ID,
        fixture_program_path("pyth_push_oracle"),
    );
    env.set_time(REAL_OPEN + 2);
    env
}

/// The saved Hermes answer of `stem` (`btc_usd`, …) at `publish_time`, split for posting.
fn saved_payload(stem: &str, publish_time: i64) -> SignedPayload {
    let path = workspace_root().join(format!("tests/fixtures/pyth/{stem}_{publish_time}.json"));
    let body = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let response = parse_hermes_response(&body).unwrap();
    split_signed_payload(&response.payload).unwrap()
}

/// `asset` due with no stored update, so the keeper posts whatever Hermes sent.
fn due(asset: Asset) -> DueMajor {
    let feed_id = mintbeam_keeper::FeedId::from_hex(asset.pyth_feed_id)
        .unwrap()
        .0;
    let account = price_feed_address(MAJORS_SHARD, &feed_id);
    DueMajor {
        asset,
        account,
        stored_publish_time: None,
    }
}

fn asset(symbol: &str) -> Asset {
    *ASSETS.iter().find(|asset| asset.symbol == symbol).unwrap()
}

/// The three majors at the saved open, grouped as the keeper groups Hermes's answer.
fn open_groups() -> Vec<VaaGroup> {
    open_groups_of(&["BTC/USD", "SOL/USD", "ETH/USD"])
}

/// The saved open of `symbols` (`BTC/USD`, …), grouped as the keeper groups them.
fn open_groups_of(symbols: &[&str]) -> Vec<VaaGroup> {
    let stem = |symbol: &&str| symbol.to_lowercase().replace('/', "_");
    let payloads: Vec<SignedPayload> = symbols
        .iter()
        .map(|symbol| saved_payload(&stem(symbol), REAL_OPEN))
        .collect();
    let majors: Vec<DueMajor> = symbols.iter().map(|symbol| due(asset(symbol))).collect();
    vaa_groups(&payloads, &majors).unwrap()
}

fn btc_groups(publish_time: i64) -> Vec<VaaGroup> {
    vaa_groups(
        &[saved_payload("btc_usd", publish_time)],
        &[due(asset("BTC/USD"))],
    )
    .unwrap()
}

/// Sends every group's transactions as the keeper would, paid by the env's payer.
fn publish(env: &mut TestEnv, groups: &[VaaGroup]) -> Vec<TxReport> {
    let mut reports = Vec::new();
    for group in groups {
        let payer = env.payer.pubkey();
        let slots = publication_vaa_addresses(&payer)
            .map(|vaa| vaa_slot(env.svm.get_account(&vaa).map(chain_account).as_ref()));
        assert_ne!(
            slots,
            [VaaSlot::Vaa, VaaSlot::Vaa],
            "a publication leaves one VAA, never two"
        );
        let accounts = vaa_rotation(payer, slots).unwrap().accounts;
        let rent = env
            .svm
            .minimum_balance_for_rent_exemption(encoded_vaa_space(group.vaa.len()));
        let transactions = publication_transactions(&accounts, group, rent).unwrap();
        for instructions in &transactions {
            reports.push(expect_ok(
                env.send(instructions, &[]),
                "publication transaction",
            ));
        }
    }
    reports
}

fn shard_account(feed_hex: &str) -> Pubkey {
    price_feed_address(MAJORS_SHARD, &feed_id(feed_hex))
}

fn read_through_feeds(env: &mut TestEnv, text: &str, feed_hex: &str) -> ObservedPrice {
    let feed = register_pyth_feed(env, text, feed_hex);
    let report = expect_ok(
        env.send(&[read_price_ix(&feed, &shard_account(feed_hex))], &[]),
        "read_price",
    );
    ObservedPrice::try_from_slice(&report.return_data).unwrap()
}

const MAJORS: [(&str, &str); 3] = [
    ("BTC/USD", BTC_USD_FEED_ID),
    ("SOL/USD", SOL_USD_FEED_ID),
    ("ETH/USD", ETH_USD_FEED_ID),
];

#[test]
fn one_verified_vaa_carries_the_three_majors_into_their_shard_accounts() {
    let groups = open_groups();
    assert_eq!(
        (groups.len(), groups[0].posts.len()),
        (1, 3),
        "the three saved updates share one VAA body"
    );
    let mut env = oracle_env();
    let reports = publish(&mut env, &groups);
    for (index, report) in reports.iter().enumerate() {
        log_compute(&format!("publication tx{}", index + 1), report);
    }
    for (_, feed_hex) in MAJORS {
        let address = shard_account(feed_hex);
        let stored: PriceUpdateV2 = env.read(&address);
        assert_eq!(stored.verification_level, VerificationLevel::Full);
        assert_eq!(
            stored.write_authority, address,
            "the push oracle's PDA writes its own account"
        );
        assert_eq!(
            observed_in(&stored.price_message),
            saved_update(feed_hex, REAL_OPEN).expected_price()
        );
    }
}

#[test]
fn feeds_reads_exactly_the_published_price_of_each_major() {
    let mut env = oracle_env();
    publish(&mut env, &open_groups());
    for (text, feed_hex) in MAJORS {
        let read = read_through_feeds(&mut env, text, feed_hex);
        assert_eq!(
            read,
            saved_update(feed_hex, REAL_OPEN).expected_price(),
            "{text}"
        );
    }
}

#[test]
fn a_newer_update_overwrites_and_an_older_one_lands_without_writing() {
    let mut env = oracle_env();
    publish(&mut env, &btc_groups(REAL_OPEN));
    env.set_time(REAL_CLOSE + 2);
    let before = env.lamports(&env.payer.pubkey());
    let reports = publish(&mut env, &btc_groups(REAL_CLOSE));
    let spent = before - env.lamports(&env.payer.pubkey());
    println!(
        "{{\"metric\":\"publication_lamports\",\"posts\":1,\"transactions\":{},\"value\":{spent}}}",
        reports.len()
    );
    let address = shard_account(BTC_USD_FEED_ID);
    assert_eq!(
        env.read::<PriceUpdateV2>(&address)
            .price_message
            .publish_time,
        REAL_CLOSE
    );
    publish(&mut env, &btc_groups(REAL_OPEN));
    let stored: PriceUpdateV2 = env.read(&address);
    assert_eq!(
        observed_in(&stored.price_message),
        saved_update(BTC_USD_FEED_ID, REAL_CLOSE).expected_price()
    );
}

/// Moves the stored update at `address` back by `secs`, as an account ages on mainnet
/// between two publications (the saved updates are all of one window). The bytes are
/// rewritten in place: a Full update serializes one byte short of `PriceUpdateV2::LEN`, and
/// the receiver refuses an account of another size (Anchor 2019, `ConstraintSpace`).
fn age(env: &mut TestEnv, address: &Pubkey, secs: i64) {
    use anchor_lang::AccountSerialize;
    let mut account = env.svm.get_account(address).unwrap();
    let mut stored: PriceUpdateV2 = env.read(address);
    stored.price_message.publish_time -= secs;
    let mut aged = Vec::new();
    stored.try_serialize(&mut aged).unwrap();
    account.data[..aged.len()].copy_from_slice(&aged);
    env.svm.set_account(*address, account).unwrap();
}

/// A publication of `symbols` over their existing, aged accounts: what one tick pays on
/// mainnet, where the accounts exist. Returns the transactions and the lamports spent.
fn measured_refresh(symbols: &[&str]) -> (Vec<TxReport>, u64) {
    let mut env = oracle_env();
    publish(&mut env, &open_groups());
    for symbol in symbols {
        age(&mut env, &due(asset(symbol)).account, 600);
    }
    let before = env.lamports(&env.payer.pubkey());
    let reports = publish(&mut env, &open_groups_of(symbols));
    let spent = before - env.lamports(&env.payer.pubkey());
    let units: Vec<u64> = reports.iter().map(|report| report.compute_units).collect();
    let bytes: Vec<usize> = reports.iter().map(|report| report.wire_bytes).collect();
    println!(
        "{{\"metric\":\"publication_lamports\",\"posts\":{:?},\"compute_units\":{units:?},\"wire_bytes\":{bytes:?},\"value\":{spent}}}",
        symbols
    );
    for symbol in symbols {
        let stored: PriceUpdateV2 = env.read(&due(asset(symbol)).account);
        assert_eq!(stored.price_message.publish_time, REAL_OPEN, "{symbol}");
    }
    (reports, spent)
}

#[test]
fn publications_alternate_two_vaa_accounts_and_keep_one_rent_locked() {
    let mut env = oracle_env();
    let payer = env.payer.pubkey();
    let [a, b] = publication_vaa_addresses(&payer);
    let rent = env
        .svm
        .minimum_balance_for_rent_exemption(encoded_vaa_space(292));
    let start = env.lamports(&payer);
    let first = publish(&mut env, &btc_groups(REAL_OPEN)).len() as u64;
    assert_eq!((env.lamports(&a), env.lamports(&b)), (rent, 0));
    env.set_time(REAL_CLOSE + 2);
    let second = publish(&mut env, &btc_groups(REAL_CLOSE)).len() as u64;
    assert_eq!(
        (env.lamports(&a), env.lamports(&b)),
        (0, rent),
        "A closed while B was created"
    );
    let shard_rent = env.lamports(&shard_account(BTC_USD_FEED_ID));
    let spent = start - env.lamports(&payer);
    assert_eq!(spent, 5_000 * (first + second) + rent + shard_rent);
    println!("{{\"metric\":\"encoded_vaa_rent_locked\",\"value\":{rent}}}");
}

#[test]
fn refreshing_btc_and_eth_takes_two_single_signature_transactions() {
    let (reports, spent) = measured_refresh(&["BTC/USD", "ETH/USD"]);
    assert_eq!(reports.len(), 2);
    assert_eq!(
        spent, 10_000,
        "two signatures; the closed VAA's rent paid the new one"
    );
}

#[test]
fn refreshing_the_three_majors_takes_three_single_signature_transactions() {
    let (reports, spent) = measured_refresh(&["BTC/USD", "SOL/USD", "ETH/USD"]);
    assert_eq!(reports.len(), 3);
    assert_eq!(spent, 15_000);
}
