use std::path::PathBuf;

use super::*;
use crate::chain::clock::CLOCK_SYSVAR;
use crate::chain::fakes::{FakeSolanaRpc, NoWait};
use crate::chain::{ChainAccount, Simulation};
use crate::cluster_guard::{DEVNET_GENESIS, MAINNET_GENESIS};
use crate::config::FEED_LIMITS;
use crate::feeds_program::test_support::deployed;
use crate::mainnet_majors::tests::{registered, return_bytes};
use mintbeam_feeds::ObservedPrice;

const FORK: &str = "RehearsaLForkGenesisNotMainnet1111111111111";
const NOW: i64 = 1_796_591_430;

fn args(rehearsal: bool, dry_run: bool, max_spend: Option<u64>) -> MajorsArgs {
    MajorsArgs {
        url: if rehearsal {
            "http://127.0.0.1:28899"
        } else {
            "https://rpc.example.com/k3y"
        }
        .into(),
        keypair: PathBuf::from("publisher.json"),
        deployments: PathBuf::from("mainnet.json"),
        dry_run,
        rehearsal,
        max_spend_lamports: max_spend,
        priority_fee_micro_lamports: 1_000,
    }
}

/// A fork with Feeds deployed, a funded publisher, a clock and a price to return.
fn fork(publisher: &Keypair) -> FakeSolanaRpc {
    let rpc = FakeSolanaRpc::default();
    rpc.set_genesis(FORK);
    deployed(&rpc, Some(Pubkey::new_unique()));
    let mut clock = vec![0u8; 40];
    clock[32..].copy_from_slice(&NOW.to_le_bytes());
    rpc.put(
        CLOCK_SYSVAR,
        ChainAccount {
            lamports: 1,
            owner: Pubkey::default(),
            data: clock,
        },
    );
    let funded = ChainAccount {
        lamports: 1_000_000_000,
        owner: Pubkey::default(),
        data: vec![],
    };
    rpc.put(publisher.pubkey(), funded);
    let price = ObservedPrice {
        price: 13_312_345_678,
        conf: 6_500_000,
        expo: -8,
        publish_time: NOW - 2,
        prev_publish_time: NOW - 3,
    };
    let returned = Some(return_bytes(&price));
    rpc.set_simulation(Simulation {
        return_data: returned,
        ..Default::default()
    });
    rpc
}

fn run(
    rpc: &FakeSolanaRpc,
    args: &MajorsArgs,
    key: &Keypair,
    build: bool,
) -> Result<MajorsOutcome, String> {
    register_mainnet_majors(args, rpc, &NoWait, key, build, None)
}

#[test]
fn only_the_mainnet_build_on_mainnet_or_a_local_fork_goes_on() {
    let publisher = Keypair::new();
    let rpc = fork(&publisher);
    let default_build = run(&rpc, &args(true, true, None), &publisher, false).unwrap_err();
    assert!(
        default_build.contains("--features mainnet"),
        "{default_build}"
    );
    rpc.set_genesis(DEVNET_GENESIS);
    let devnet = run(&rpc, &args(false, true, Some(1)), &publisher, true).unwrap_err();
    assert!(
        devnet.contains("(devnet)") && !devnet.contains("k3y"),
        "{devnet}"
    );
    rpc.set_genesis(MAINNET_GENESIS);
    let stranger = run(&rpc, &args(false, true, Some(1)), &publisher, true).unwrap_err();
    assert!(
        stranger.contains("expected the mainnet publisher"),
        "{stranger}"
    );
    assert!(rpc.sent().is_empty());
}

#[test]
fn a_dry_run_prints_the_plan_and_the_cost_and_sends_nothing() {
    let publisher = Keypair::new();
    let rpc = fork(&publisher);
    let outcome = run(&rpc, &args(true, true, None), &publisher, true).unwrap();
    let plan = &outcome.output["plan"];
    assert_eq!(plan["register"], json!(["BTC/USD", "SOL/USD", "ETH/USD"]));
    let each = feed_cost(&rpc, 1_000).unwrap();
    assert_eq!(plan["estimate_lamports"], json!(3 * each));
    assert_eq!(plan["pyth"].as_array().unwrap().len(), 3);
    assert!(outcome.deployment.is_none() && rpc.sent().is_empty());
}

#[test]
fn a_run_registers_the_missing_majors_reads_them_and_describes_the_file() {
    let publisher = Keypair::new();
    let rpc = fork(&publisher);
    rpc.set_fee_payer_cost(2_000_000);
    let outcome = run(&rpc, &args(true, false, Some(9_000_000)), &publisher, true).unwrap();
    assert_eq!(rpc.sent().len(), 3);
    assert_eq!(outcome.output["sent"]["spent_lamports"], 6_000_000);
    let reads = outcome.output["reads"].as_array().unwrap();
    assert!(reads
        .iter()
        .all(|read| read["price"]["decimal"] == "133.12345678"));
    let file = outcome.deployment.unwrap();
    assert_eq!(
        (file["cluster"].as_str(), file["genesis_hash"].as_str()),
        (Some("rehearsal"), Some(FORK))
    );
    assert_eq!(file["publisher"], publisher.pubkey().to_string());
}

#[test]
fn a_second_run_sends_nothing() {
    let publisher = Keypair::new();
    let rpc = fork(&publisher);
    for target in major_targets(&publisher.pubkey()) {
        let account = registered(&target, &publisher.pubkey(), FEED_LIMITS);
        rpc.put(target.feed, account);
    }
    let outcome = run(&rpc, &args(true, false, Some(1)), &publisher, true).unwrap();
    assert_eq!(outcome.output["plan"]["estimate_lamports"], 0);
    assert_eq!(outcome.output["sent"]["transactions"], json!([]));
    assert!(rpc.sent().is_empty());
}

#[test]
fn an_estimate_above_the_ceiling_or_a_file_of_another_cluster_is_refused() {
    let publisher = Keypair::new();
    let rpc = fork(&publisher);
    let above = run(&rpc, &args(true, false, Some(1)), &publisher, true).unwrap_err();
    assert!(above.contains("above --max-spend-lamports 1"), "{above}");
    let other = json!({"genesis_hash": DEVNET_GENESIS});
    let refused = register_mainnet_majors(
        &args(true, true, None),
        &rpc,
        &NoWait,
        &publisher,
        true,
        Some(&other),
    );
    assert!(refused.unwrap_err().contains(DEVNET_GENESIS));
    assert!(rpc.sent().is_empty());
}
