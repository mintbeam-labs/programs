use super::*;
use crate::chain::clock::CLOCK_SYSVAR;
use crate::chain::fakes::{fixture_price_update, FakeSolanaRpc, NoWait};
use crate::chain::{ChainAccount, Simulation};
use crate::config::ASSETS;
use crate::demand_client::ScriptedDemand;
use crate::hermes_client::FixtureHermes;
use crate::publish_args::PublishArgs;
use crate::spend_ledger::MemoryLedgerStore;
use crate::wall_clock::SteppedWallClock;
use anchor_lang::prelude::Pubkey;

/// The saved updates' publish time, and the cluster clock ten seconds later.
const SAVED: i64 = 1_796_591_400;
const NOW: i64 = SAVED + 10;
const WALL_MS: i64 = NOW * 1_000;

fn args(max_spend: u64) -> PublishArgs {
    PublishArgs {
        url: "http://127.0.0.1:28999".into(),
        keypair: "k".into(),
        max_spend_lamports_per_day: max_spend,
        spend_ledger: None,
        every_secs: 45,
        balance_floor_lamports: 10_000_000,
        priority_fee_micro_lamports: 1_000,
        demand_url: None,
        deployments: "d".into(),
        hermes_url: None,
        rehearsal: true,
        once: true,
    }
}

/// Hermes's answer for the three majors: the three saved bodies merged into one.
fn saved_batch() -> String {
    let bodies = [
        include_str!("../../tests/fixtures/pyth/btc_usd_1796591400.json"),
        include_str!("../../tests/fixtures/pyth/sol_usd_1796591400.json"),
        include_str!("../../tests/fixtures/pyth/eth_usd_1796591400.json"),
    ];
    let parsed: Vec<Value> = bodies
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    let data: Vec<Value> = parsed
        .iter()
        .map(|body| body["binary"]["data"][0].clone())
        .collect();
    let entries: Vec<Value> = parsed
        .iter()
        .map(|body| body["parsed"][0].clone())
        .collect();
    json!({"binary": {"encoding": "hex", "data": data}, "parsed": entries}).to_string()
}

/// A cluster at `NOW` whose three shard accounts were published at `stored`, and a
/// publisher holding `balance`.
fn cluster(stored: i64, publisher: &Keypair, balance: u64) -> FakeSolanaRpc {
    let rpc = FakeSolanaRpc::default();
    let mut clock = vec![0u8; 40];
    clock[32..40].copy_from_slice(&NOW.to_le_bytes());
    rpc.put(
        CLOCK_SYSVAR,
        ChainAccount {
            lamports: 1,
            owner: Pubkey::default(),
            data: clock,
        },
    );
    for asset in ASSETS {
        let feed_id = FeedId::from_hex(asset.pyth_feed_id).unwrap().0;
        rpc.put(
            price_feed_address(MAJORS_SHARD, &feed_id),
            fixture_price_update(feed_id, 7, stored),
        );
    }
    rpc.put(
        publisher.pubkey(),
        ChainAccount {
            lamports: balance,
            owner: Pubkey::default(),
            data: vec![],
        },
    );
    rpc.set_simulation(Simulation {
        compute_units: 60_000,
        ..Default::default()
    });
    rpc.set_fee_payer_cost(5_000);
    rpc
}

/// Runs one tick against `rpc` with the saved Hermes batch and an empty ledger.
fn one_tick(
    rpc: &FakeSolanaRpc,
    publisher: &Keypair,
    args: &PublishArgs,
    demand: Option<&DemandPoller>,
) -> (Result<Value, String>, u64) {
    let sender = TransactionSender::new(rpc, &NoWait, publisher);
    let hermes = FixtureHermes::default().with_latest(&saved_batch());
    let store = MemoryLedgerStore::default();
    let ledger = SpendLedger::load(&store).unwrap();
    let wall = SteppedWallClock::at(WALL_MS);
    let deps = TickDeps {
        rpc,
        sender: &sender,
        publisher,
        hermes: &hermes,
        demand,
        ledger: &ledger,
        wall: &wall,
    };
    let line = tick(&deps, args);
    (line, ledger.spent_in_day(WALL_MS))
}

#[test]
fn stale_accounts_get_one_publication_with_its_cost_recorded() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let (line, spent) = one_tick(&rpc, &publisher, &args(10_000_000), None);
    let line = line.unwrap();
    assert_eq!(line["event"], "published", "{line}");
    let symbols: Vec<&str> = line["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| post["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(symbols, ["BTC/USD", "SOL/USD", "ETH/USD"]);
    let transactions = line["transactions"].as_array().unwrap().len() as u64;
    assert_eq!(
        (line["fee_lamports"].as_u64(), spent),
        (Some(5_000 * transactions), 5_000 * transactions)
    );
    assert_eq!(line["priority_fee_micro_lamports"], 1_000);
    assert_eq!(line["rent_moved_lamports"], 0, "the fake moves no rent");
    assert_eq!(rpc.sent().len() as u64, transactions);
}

#[test]
fn a_publication_without_strangers_or_failures_names_neither() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let line = one_tick(&rpc, &publisher, &args(10_000_000), None)
        .0
        .unwrap();
    assert_eq!(line["foreign_vaa_accounts"], json!([]));
    assert_eq!(line["failed_transaction"], Value::Null);
}

#[test]
fn the_fee_of_a_transaction_that_landed_and_failed_is_recorded() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    rpc.fail_next_landing("custom program error: 0x1772");
    let (line, spent) = one_tick(&rpc, &publisher, &args(10_000_000), None);
    let line = line.unwrap();
    assert_eq!(line["event"], "failed", "{line}");
    assert!(line["error"].as_str().unwrap().contains("0x1772"), "{line}");
    assert_eq!(line["failed_transaction"]["fee"], 5_000);
    assert_eq!(line["transactions"], json!([]));
    assert_eq!(
        (line["fee_lamports"].as_u64(), spent),
        (Some(5_000), 5_000),
        "the ceiling counts it"
    );
}

#[test]
fn another_programs_account_at_a_vaa_address_is_named_in_the_line() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let address = crate::vaa_rotation::publication_vaa_addresses(&publisher.pubkey())[0];
    let owner = Pubkey::new_unique();
    let foreign = ChainAccount {
        lamports: 890_880,
        owner,
        data: vec![],
    };
    rpc.put(address, foreign);
    let line = one_tick(&rpc, &publisher, &args(10_000_000), None)
        .0
        .unwrap();
    assert_eq!(
        line["event"], "published",
        "the other address took the VAA: {line}"
    );
    let named = json!([{"address": address.to_string(), "owner": owner.to_string()}]);
    assert_eq!(line["foreign_vaa_accounts"], named);
}

#[test]
fn an_update_no_newer_than_the_accounts_is_not_posted() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED, &publisher, 1_000_000_000);
    let (line, _) = one_tick(&rpc, &publisher, &args(10_000_000), None);
    assert_eq!(line.unwrap()["event"], "nothing_newer");
    assert!(rpc.sent().is_empty());
}

#[test]
fn the_daily_cap_holds_before_anything_is_fetched_or_sent() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let bound = publication_bound(3, 1_000);
    let (line, _) = one_tick(&rpc, &publisher, &args(bound - 1), None);
    let line = line.unwrap();
    assert_eq!(
        (line["event"].as_str(), line["bound_lamports"].as_u64()),
        (Some("capped"), Some(bound))
    );
    assert!(rpc.sent().is_empty() && rpc.simulated().is_empty());
}

#[test]
fn the_balance_floor_stops_the_command() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 9_999_999);
    let (line, _) = one_tick(&rpc, &publisher, &args(10_000_000), None);
    let error = line.unwrap_err();
    assert!(
        error.contains("9999999") && error.contains("floor 10000000"),
        "{error}"
    );
    assert!(rpc.sent().is_empty());
}

#[test]
fn no_demand_means_no_publication() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let body = format!(
        r#"{{"serverMs": {WALL_MS}, "series": {{"BTC/USD:300": {{"wantedUntilMs": {}}}}}}}"#,
        WALL_MS + 60_000
    );
    let client = ScriptedDemand::default().then_body(&body);
    let wall = SteppedWallClock::at(WALL_MS);
    let poller = DemandPoller::new(&client, &wall, FEEDS_DEMAND_LABEL);
    let (line, _) = one_tick(&rpc, &publisher, &args(10_000_000), Some(&poller));
    let line = line.unwrap();
    assert_eq!(
        (line["event"].as_str(), line["demand"].as_str()),
        (Some("idle"), Some("not_listed"))
    );
    assert!(rpc.sent().is_empty());
}

#[test]
fn a_hermes_failure_skips_the_tick() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let sender = TransactionSender::new(&rpc, &NoWait, &publisher);
    let hermes = FixtureHermes::default();
    let store = MemoryLedgerStore::default();
    let ledger = SpendLedger::load(&store).unwrap();
    let wall = SteppedWallClock::at(WALL_MS);
    let deps = TickDeps {
        rpc: &rpc,
        sender: &sender,
        publisher: &publisher,
        hermes: &hermes,
        demand: None,
        ledger: &ledger,
        wall: &wall,
    };
    let line = tick(&deps, &args(10_000_000)).unwrap();
    assert_eq!(line["event"], "skipped");
    assert!(line["detail"].as_str().unwrap().contains("404"), "{line}");
}

#[test]
fn the_cost_bound_covers_every_transaction_a_publication_may_send() {
    assert_eq!(publication_bound(3, 1_000), 7 * (5_000 + 1_400));
    assert_eq!(publication_bound(2, 0), 5 * 5_000);
}

/// Runs the publisher loop against `rpc` with the saved Hermes batch; returns its lines.
fn run_loop(
    rpc: &FakeSolanaRpc,
    publisher: &Keypair,
    args: &PublishArgs,
) -> (Result<(), String>, Vec<Value>) {
    let sender = TransactionSender::new(rpc, &NoWait, publisher);
    let hermes = FixtureHermes::default().with_latest(&saved_batch());
    let store = MemoryLedgerStore::default();
    let ledger = SpendLedger::load(&store).unwrap();
    let wall = SteppedWallClock::at(WALL_MS);
    let deps = TickDeps {
        rpc,
        sender: &sender,
        publisher,
        hermes: &hermes,
        demand: None,
        ledger: &ledger,
        wall: &wall,
    };
    let mut lines = Vec::new();
    let result = crate::publish_cli::run_publisher(&deps, args, &NoWait, &mut |line| {
        lines.push(line.clone())
    });
    (result, lines)
}

#[test]
fn once_prints_one_publication_with_its_duration() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 1_000_000_000);
    let (result, lines) = run_loop(&rpc, &publisher, &args(10_000_000));
    assert_eq!(result, Ok(()));
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0]["event"].as_str(), lines[0]["tick_ms"].as_i64()),
        (Some("published"), Some(0))
    );
}

#[test]
fn the_balance_floor_ends_the_loop() {
    let publisher = Keypair::new();
    let rpc = cluster(SAVED - 600, &publisher, 9_999_999);
    let looping = PublishArgs {
        once: false,
        ..args(10_000_000)
    };
    let (result, lines) = run_loop(&rpc, &publisher, &looping);
    assert!(result.unwrap_err().contains("floor"));
    assert!(lines.is_empty() && rpc.sent().is_empty());
}
