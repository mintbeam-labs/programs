//! `register-dex` and `read-dex` on real mainnet pool snapshots. The registration the
//! command sends is the one LiteSVM executes, and the accounts its `dex_feeds` entry
//! lists are enough for the program's `read_price` to return the price the command shows.
use anchor_lang::{prelude::*, AnchorDeserialize};
use mintbeam_feeds::{pool_source::PoolLayout, ObservedPrice};
use mintbeam_integration_tests::{assertions::expect_ok, dex_fixture::*, fake_dex_rpc::*};
use mintbeam_keeper::{
    chain::{fakes::FakeSolanaRpc, fakes::NoWait, Simulation},
    cluster_guard::{DEVNET_GENESIS, MAINNET_GENESIS},
    config::asset,
    dex_cli::{read_dex, register_dex},
    dex_cli_args::{parse_dex_args, DexCommand, DexReadArgs, DexRegisterArgs},
    dex_deployment::{dex_feeds_of, DexFeedEntry},
    instructions::{dex_feeds::*, feeds::feed_address},
    pool_output::decimal_text,
};
use serde_json::{json, Value};
use solana_signer::Signer;

struct LiveWorld {
    fixture: DexFixture,
    rpc: FakeSolanaRpc,
}

/// Real pools, a verified SOL/USD update and the SOL major, in LiteSVM and in the fake.
fn live_world() -> LiveWorld {
    let fixture = DexFixture::new();
    let rpc = fake_pool_rpc();
    mirror_account(&fixture.env, &rpc, fixture.major);
    mirror_account(&fixture.env, &rpc, fixture.update);
    rpc.set_genesis(DEVNET_GENESIS);
    LiveWorld { fixture, rpc }
}

fn deployment(world: &LiveWorld, genesis: &str) -> Value {
    let sol = asset("SOL/USD").unwrap();
    json!({"cluster": "devnet", "genesis_hash": genesis,
        "keeper": world.fixture.env.payer.pubkey().to_string(),
        "feeds": [{"symbol": sol.symbol, "address": world.fixture.major.to_string(),
            "pyth_feed_id": sol.pyth_feed_id}]})
}

fn register_args(world: &LiveWorld, mint: Pubkey, floor: u64) -> DexRegisterArgs {
    let text = format!(
        "register-dex {mint} --url https://api.devnet.solana.com --keypair unused.json \
         --symbol DEX/USD --floor {floor} --major-price {}",
        world.fixture.update
    );
    let args: Vec<String> = text.split_whitespace().map(String::from).collect();
    match parse_dex_args(&args).unwrap() {
        Some(DexCommand::Register(parsed)) => parsed,
        other => panic!("expected register-dex, got {other:?}"),
    }
}

/// The registration the program accepts, created in the fake once a send lands.
fn expect_landed_registration(world: &mut LiveWorld, layout: PoolLayout) -> Pubkey {
    let (feed, _) = world.fixture.register(layout);
    let account = world.fixture.env.svm.get_account(&feed).unwrap();
    world.rpc.create_on_send(feed, chain_account(account));
    feed
}

fn register(
    world: &LiveWorld,
    file: &Value,
    args: &DexRegisterArgs,
) -> std::result::Result<(Value, Value), String> {
    register_dex(file, args, &world.rpc, &NoWait, &world.fixture.env.payer)
}

#[test]
fn registration_is_sent_once_and_a_rerun_keeps_the_entry() {
    let mut world = live_world();
    let feed = expect_landed_registration(&mut world, PoolLayout::PumpSwap);
    let (file, args) = (
        deployment(&world, DEVNET_GENESIS),
        register_args(&world, SWAP_MINT, 1_000_000_000),
    );
    let (updated, output) = register(&world, &file, &args).unwrap();
    let expected = register_dex_ix(
        &world.fixture.env.payer.pubkey(),
        &world.fixture.accounts(PoolLayout::PumpSwap),
        params(PoolLayout::PumpSwap),
    );
    let sent = world.rpc.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].message.instructions[0].data, expected.data);
    assert!(output["sent"]["signature"].is_string());
    let (again, rerun) = register(&world, &updated, &args).unwrap();
    assert_eq!(
        (world.rpc.sent().len(), rerun["sent"].clone()),
        (1, Value::Null)
    );
    let entries = dex_feeds_of(&again).unwrap();
    assert_eq!(
        (entries.len(), entries[0].address.clone()),
        (1, feed.to_string())
    );
    assert_eq!(
        again["feeds"], file["feeds"],
        "existing fields stay unchanged"
    );
}

fn registered_entry(
    world: &mut LiveWorld,
    layout: PoolLayout,
    mint: Pubkey,
) -> (Value, DexFeedEntry) {
    expect_landed_registration(world, layout);
    let file = deployment(world, DEVNET_GENESIS);
    let (updated, _) = register(world, &file, &register_args(world, mint, 1_000_000_000)).unwrap();
    let entry = dex_feeds_of(&updated).unwrap().remove(0);
    (updated, entry)
}

/// Run `read_price` in LiteSVM with nothing but the entry's accounts.
fn read_in_runtime(world: &mut LiveWorld, entry: &DexFeedEntry) -> (Vec<u8>, u64) {
    let keys = entry.read_keys().unwrap();
    let ix = read_dex_ix(&keys.feed, &keys.accounts, &keys.major_price);
    let listed: Vec<String> = ix
        .accounts
        .iter()
        .map(|meta| meta.pubkey.to_string())
        .collect();
    assert_eq!(
        listed, entry.read_accounts,
        "read_accounts is the instruction's order"
    );
    let report = expect_ok(world.fixture.env.send(&[ix], &[]), "entry read");
    (report.return_data, report.compute_units)
}

#[test]
fn each_layout_entry_alone_reads_the_price_the_command_prints() {
    for (layout, mint) in [
        (PoolLayout::PumpCurve, CURVE_MINT),
        (PoolLayout::PumpSwap, SWAP_MINT),
        (PoolLayout::RaydiumCpmm, CPMM_MINT),
    ] {
        let mut world = live_world();
        let (file, entry) = registered_entry(&mut world, layout, mint);
        let (returned, compute_units) = read_in_runtime(&mut world, &entry);
        let observed = ObservedPrice::try_from_slice(&returned).unwrap();
        let end = returned.iter().rposition(|byte| *byte != 0).unwrap() + 1;
        world.rpc.set_simulation(Simulation {
            slot: 7,
            compute_units,
            return_data: Some(returned[..end].to_vec()),
            ..Default::default()
        });
        let args = DexReadArgs {
            url: "https://api.devnet.solana.com".into(),
            deployments: "deployments/devnet.json".into(),
            feed: "DEX/USD".into(),
        };
        let output = read_dex(&file, &args, &world.rpc).unwrap();
        assert_eq!(
            output["usd_price"],
            decimal_text(observed.price, observed.expo)
        );
        assert_eq!(
            (output["compute_units"].as_u64(), output["layout"].clone()),
            (Some(compute_units), json!(entry.layout))
        );
        let simulated = world.rpc.simulated();
        assert!(simulated[0]
            .signatures
            .iter()
            .all(|signature| signature.as_ref() == [0; 64]));
        assert_eq!(world.rpc.sent().len(), 1, "the read sends nothing");
    }
}

#[test]
fn mainnet_is_refused_before_anything_is_sent() {
    let world = live_world();
    world.rpc.set_genesis(MAINNET_GENESIS);
    let file = deployment(&world, MAINNET_GENESIS);
    let error = register(&world, &file, &register_args(&world, SWAP_MINT, 1)).unwrap_err();
    assert!(error.contains("never writes to mainnet"), "{error}");
    assert!(world.rpc.sent().is_empty());
}

#[test]
fn a_deployments_file_of_another_cluster_is_refused() {
    let world = live_world();
    let file = deployment(&world, "11111111111111111111111111111111");
    let error = register(&world, &file, &register_args(&world, SWAP_MINT, 1)).unwrap_err();
    assert!(error.contains("expected the same cluster"), "{error}");
    assert!(world.rpc.sent().is_empty());
}

#[test]
fn a_symbol_already_pricing_another_token_is_refused() {
    let mut world = live_world();
    let (feed, _) = world.fixture.register(PoolLayout::PumpCurve);
    mirror_account(&world.fixture.env, &world.rpc, feed);
    let file = deployment(&world, DEVNET_GENESIS);
    let error = register(&world, &file, &register_args(&world, SWAP_MINT, 1)).unwrap_err();
    assert!(
        error.contains("already prices token") && error.contains(&CURVE_MINT.to_string()),
        "{error}"
    );
    assert!(world.rpc.sent().is_empty());
    assert_eq!(
        feed,
        feed_address(
            &world.fixture.env.payer.pubkey(),
            &params(PoolLayout::PumpCurve).symbol
        )
    );
}

#[test]
fn a_floor_above_the_real_liquidity_sends_nothing() {
    let world = live_world();
    let file = deployment(&world, DEVNET_GENESIS);
    let error = register(&world, &file, &register_args(&world, SWAP_MINT, u64::MAX)).unwrap_err();
    assert!(error.contains("expected liquidity >= floor"), "{error}");
    assert!(world.rpc.sent().is_empty());
}
