//! `register-dex` and `read-dex` over injected chain access. `main` supplies the HTTP
//! client; the `run_*` wrappers are the only file I/O, around testable pure steps.

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};
use solana_keypair::Keypair;

use crate::chain::sender::{SentTransaction, TransactionSender};
use crate::chain::{SolanaRpc, Waiter};
use crate::cluster_guard::check_cluster;
use crate::deployment_file::{check_deployment_genesis, read_deployment, write_deployment};
use crate::dex_cli_args::{DexReadArgs, DexRegisterArgs};
use crate::dex_deployment::{find_dex_feed, major_feed_for, with_dex_feed};
use crate::dex_price_read::read_dex_feed;
use crate::dex_register::ensure_dex_feed;
use crate::pool_cli_args::parse_key;

/// Register the feed unless it exists; returns the updated file content and the output.
/// The cluster guard runs first, so mainnet is refused before anything is read or sent.
///
/// Example: `let (content, output) = register_dex(&file, &args, &rpc, &ThreadWaiter, &keeper)?;`
pub fn register_dex(
    deployment: &Value,
    args: &DexRegisterArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    keeper: &Keypair,
) -> Result<(Value, Value), String> {
    let genesis = rpc.genesis_hash().map_err(|e| e.to_string())?;
    check_cluster(&args.url, &genesis, args.rehearsal)?;
    check_deployment_genesis(deployment, &genesis, &args.deployments)?;
    let major_feed = major_feed_for(deployment, &args.request.paired)?;
    let sender = TransactionSender::new(rpc, waiter, keeper);
    let outcome = ensure_dex_feed(rpc, &sender, major_feed, &args.request)?;
    let updated = with_dex_feed(deployment, outcome.entry.clone())?;
    let output = json!({"dex_feed": outcome.entry, "sent": outcome.sent.map(sent_json),
        "deployments": args.deployments.display().to_string()});
    Ok((updated, output))
}

/// [`register_dex`] on the file named by `args`, written back with the entry.
///
/// Example: `run_register_dex(&args, &rpc, &ThreadWaiter, &keeper)?["dex_feed"]`.
pub fn run_register_dex(
    args: &DexRegisterArgs,
    rpc: &dyn SolanaRpc,
    waiter: &dyn Waiter,
    keeper: &Keypair,
) -> Result<Value, String> {
    let deployment = read_deployment(&args.deployments)?;
    let (updated, output) = register_dex(&deployment, args, rpc, waiter, keeper)?;
    write_deployment(&args.deployments, &updated)?;
    Ok(output)
}

/// Simulated read of one entry; the file's keeper is the (never charged) fee payer.
///
/// Example: `read_dex(&file, &args, &rpc)?["usd_price"]`.
pub fn read_dex(
    deployment: &Value,
    args: &DexReadArgs,
    rpc: &dyn SolanaRpc,
) -> Result<Value, String> {
    let genesis = rpc.genesis_hash().map_err(|e| e.to_string())?;
    check_deployment_genesis(deployment, &genesis, &args.deployments)?;
    let entry = find_dex_feed(deployment, &args.feed)?;
    let fee_payer: Pubkey = parse_key(deployment["keeper"].as_str().unwrap_or_default())?;
    read_dex_feed(rpc, &entry, &fee_payer)
}

/// [`read_dex`] on the file named by `args`. Example: `run_read_dex(&args, &rpc)?`.
pub fn run_read_dex(args: &DexReadArgs, rpc: &dyn SolanaRpc) -> Result<Value, String> {
    read_dex(&read_deployment(&args.deployments)?, args, rpc)
}

fn sent_json(sent: SentTransaction) -> Value {
    json!({"signature": sent.signature, "compute_units": sent.compute_units, "fee": sent.fee})
}
