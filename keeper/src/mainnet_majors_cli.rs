//! `register-mainnet-majors` end to end: every check before anything is sent (build,
//! cluster, publisher, deployed program and its authority, Pyth accounts, plan, cost,
//! ceiling, balance), then the missing registrations, then a simulated `read_price` of each
//! major, then `deployments/mainnet.json`. One JSON object on stdout describes the run.

use std::path::Path;

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::chain::clock::SysvarClock;
use crate::chain::http_rpc::endpoint_label;
use crate::chain::priced_sender::PricedTransaction;
use crate::chain::sender::TransactionSender;
use crate::chain::{ChainClock, SolanaRpc, Waiter};
use crate::deployment_file::{check_deployment_genesis, read_deployment, write_deployment};
use crate::feeds_program::feeds_upgrade_authority;
use crate::mainnet_deployment::{mainnet_deployment_json, MainnetRecord};
use crate::mainnet_guard::*;
use crate::mainnet_majors::*;
use crate::mainnet_majors_args::MajorsArgs;
use crate::major_price_state::{major_price_state, price_state_json};

/// What was checked before planning: the cluster, the program and who controls it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedTarget {
    pub cluster: MajorsCluster,
    pub genesis_hash: String,
    pub upgrade_authority: Option<Pubkey>,
}

/// The run's output and, unless it was a dry run, the deployments file to write.
#[derive(Clone, Debug, PartialEq)]
pub struct MajorsOutcome {
    pub output: Value,
    pub deployment: Option<Value>,
}

/// Check, plan, register what is missing, read every major; `previous` is the current file.
///
/// Example: `register_mainnet_majors(&args, &rpc, &ThreadWaiter, &publisher, true, None)?.output`.
pub fn register_mainnet_majors(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    publisher: &Keypair,
    mainnet_build: bool,
    previous: Option<&Value>,
) -> Result<MajorsOutcome, String> {
    let checked = check_target(args, rpc, &publisher.pubkey(), mainnet_build)?;
    if let Some(content) = previous {
        check_deployment_genesis(content, &checked.genesis_hash, &args.deployments)?;
    }
    let targets = major_targets(&publisher.pubkey());
    let plan = plan_json(args, rpc, &publisher.pubkey(), &targets)?;
    let output = header_json(args, &checked, &publisher.pubkey(), plan);
    if args.dry_run {
        return Ok(MajorsOutcome {
            output,
            deployment: None,
        });
    }
    let output = executed(args, rpc, waiter, publisher, &targets, output)?;
    let record = MainnetRecord {
        cluster: checked.cluster,
        genesis_hash: checked.genesis_hash,
        publisher: publisher.pubkey(),
        upgrade_authority: checked.upgrade_authority,
        majors: targets,
    };
    let deployment = Some(mainnet_deployment_json(&record, previous));
    Ok(MajorsOutcome { output, deployment })
}

fn header_json(
    args: &MajorsArgs,
    checked: &CheckedTarget,
    publisher: &Pubkey,
    plan: Value,
) -> Value {
    json!({"cluster": checked.cluster.name(), "endpoint": endpoint_label(&args.url),
        "genesis_hash": checked.genesis_hash, "feeds_program": mintbeam_feeds::ID.to_string(),
        "upgrade_authority": checked.upgrade_authority.map(|key| key.to_string()),
        "publisher": publisher.to_string(), "plan": plan, "dry_run": args.dry_run})
}

/// Send what is missing, then read every major by simulation.
fn executed(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    publisher: &Keypair,
    targets: &[MajorTarget],
    mut output: Value,
) -> Result<Value, String> {
    output["sent"] = send_missing(args, rpc, waiter, publisher, targets)?;
    let reads: Vec<Value> = targets
        .iter()
        .map(|t| read_major(rpc, t, &publisher.pubkey()))
        .collect();
    output["reads"] = json!(reads);
    Ok(output)
}

/// The guards of `crate::mainnet_guard`, in order, before anything else is read.
///
/// Example: `check_target(&args, &rpc, &publisher, cfg!(feature = "mainnet"))?.cluster`.
pub fn check_target(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    publisher: &Pubkey,
    mainnet_build: bool,
) -> Result<CheckedTarget, String> {
    check_mainnet_build(crate::mainnet_majors_args::MAJORS_COMMAND, mainnet_build)?;
    let genesis_hash = rpc.genesis_hash().map_err(|e| e.to_string())?;
    let cluster = check_majors_cluster(&args.url, &genesis_hash, args.rehearsal)?;
    check_publisher(cluster, publisher)?;
    let upgrade_authority = feeds_upgrade_authority(rpc)?;
    check_upgrade_authority(cluster, upgrade_authority)?;
    Ok(CheckedTarget {
        cluster,
        genesis_hash,
        upgrade_authority,
    })
}

/// Pyth state, what is missing, the estimate and the budget checks, as printed.
fn plan_json(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    publisher: &Pubkey,
    targets: &[MajorTarget],
) -> Result<Value, String> {
    let now = SysvarClock::new(rpc)
        .unix_now()
        .map_err(|e| e.to_string())?;
    let pyth = pyth_json(rpc, now)?;
    let missing = missing_majors(rpc, targets)?;
    let estimate = feed_cost(rpc, args.priority_fee_micro_lamports)? * missing.len() as u64;
    let balance = balance_of(rpc, publisher)?;
    check_budget(estimate, args.max_spend_lamports, balance)?;
    let symbols = |list: &[MajorTarget]| list.iter().map(|t| t.asset.symbol).collect::<Vec<_>>();
    Ok(
        json!({"pyth": pyth, "register": symbols(&missing), "estimate_lamports": estimate,
        "balance_lamports": balance, "max_spend_lamports": args.max_spend_lamports,
        "already_registered": symbols(&targets.iter().filter(|t| !missing.contains(t)).copied().collect::<Vec<_>>())}),
    )
}

fn pyth_json(rpc: &dyn SolanaRpc, now: i64) -> Result<Vec<Value>, String> {
    crate::config::ASSETS
        .iter()
        .map(|asset| major_price_state(rpc, asset).map(|state| price_state_json(&state, now)))
        .collect()
}

/// Lamports `key` holds (0 when it does not exist).
///
/// Example: `balance_of(&rpc, &publisher.pubkey())? >= floor`.
pub fn balance_of(rpc: &dyn SolanaRpc, key: &Pubkey) -> Result<u64, String> {
    let found = rpc.accounts(&[*key]).map_err(|e| e.to_string())?;
    Ok(found
        .into_iter()
        .next()
        .flatten()
        .map_or(0, |account| account.lamports))
}

fn send_missing(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    publisher: &Keypair,
    targets: &[MajorTarget],
) -> Result<Value, String> {
    let missing = missing_majors(rpc, targets)?;
    let sender = TransactionSender::new(rpc, waiter, publisher);
    let (ceiling, priority) = (args.max_spend_lamports, args.priority_fee_micro_lamports);
    let sent = register_majors(&sender, rpc, &missing, ceiling, priority)?;
    let entries: Vec<Value> = missing
        .iter()
        .zip(&sent)
        .map(|(t, tx)| sent_json(t, tx))
        .collect();
    Ok(json!({"transactions": entries, "spent_lamports": spent_lamports(&sent)}))
}

fn sent_json(target: &MajorTarget, priced: &PricedTransaction) -> Value {
    let sent = &priced.sent;
    json!({"symbol": target.asset.symbol, "feed": target.feed.to_string(),
        "signature": sent.signature, "fee": sent.fee, "compute_units": sent.compute_units,
        "compute_unit_limit": priced.compute_unit_limit,
        "priority_fee_micro_lamports": priced.micro_lamports_per_unit,
        "priority_lamports": priced.priority_lamports(), "spent_lamports": -sent.balance_deltas[0]})
}

/// [`register_mainnet_majors`] on the file named by `args`, written back unless a dry run.
///
/// Example: `run_mainnet_majors(&args, &rpc, &ThreadWaiter, &publisher)?["reads"]`.
pub fn run_mainnet_majors(
    args: &MajorsArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    publisher: &Keypair,
) -> Result<Value, String> {
    let previous = existing_file(&args.deployments)?;
    let mainnet_build = cfg!(feature = "mainnet");
    let outcome = register_mainnet_majors(
        args,
        rpc,
        waiter,
        publisher,
        mainnet_build,
        previous.as_ref(),
    )?;
    if let Some(content) = &outcome.deployment {
        write_deployment(&args.deployments, content)?;
    }
    Ok(outcome.output)
}

fn existing_file(path: &Path) -> Result<Option<Value>, String> {
    match path.exists() {
        true => read_deployment(path).map(Some),
        false => Ok(None),
    }
}

#[cfg(test)]
#[path = "mainnet_majors_cli_tests.rs"]
mod tests;
