//! One tick of `publish-mainnet-prices`, in order: demand (when asked for), which majors
//! are due, the balance floor, the daily cap against an upper bound of the cost, Hermes's
//! latest signed updates, the publication, the ledger. Every outcome is one JSON value
//! with an `event`; only the balance floor and a ledger that cannot be written stop the
//! command, since without them spending would no longer be bounded.

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::chain::clock::SysvarClock;
use crate::chain::priced_sender::{priority_lamports, PricedTransaction, MAX_COMPUTE_UNITS};
use crate::chain::sender::TransactionSender;
use crate::chain::{ChainClock, SolanaRpc};
use crate::demand_poller::DemandPoller;
use crate::feed_id::FeedId;
use crate::hermes_client::LatestHermes;
use crate::hermes_response::parse_hermes_batch;
use crate::instructions::push_oracle::{price_feed_address, MAJORS_SHARD};
use crate::mainnet_majors::SIGNATURE_FEE_LAMPORTS;
use crate::mainnet_majors_cli::balance_of;
use crate::price_publisher::{publish_groups, PublishContext, PublishOutcome};
use crate::publish_args::PublishArgs;
use crate::publish_plan::{due_majors, vaa_groups, DueMajor, VaaGroup};
use crate::signed_payload::split_signed_payload;
use crate::spend_ledger::SpendLedger;
use crate::wall_clock::WallClock;

/// The demand answer's entry for the Feeds page: the web app lists it, with the same
/// `wantedUntilMs` contract as a Play series (`crate::demand_answer`), while someone has
/// Feeds open. Not a `<SYMBOL>:<WINDOW>` label, so no round series can collide with it.
pub const FEEDS_DEMAND_LABEL: &str = "feeds";

/// What a tick reads and writes through.
pub struct TickDeps<'a> {
    pub rpc: &'a dyn SolanaRpc,
    pub sender: &'a TransactionSender<'a>,
    pub publisher: &'a Keypair,
    pub hermes: &'a dyn LatestHermes,
    pub demand: Option<&'a DemandPoller<'a>>,
    pub ledger: &'a SpendLedger<'a>,
    pub wall: &'a dyn WallClock,
}

/// Why a tick ended without a publication.
enum TickHalt {
    /// Spending could no longer be bounded: the command stops.
    Stop(String),
    /// This tick only; the next one tries again.
    Skip(String),
}

impl From<String> for TickHalt {
    fn from(reason: String) -> Self {
        TickHalt::Skip(reason)
    }
}

/// The most one publication of `due` majors can cost in fees: at worst one VAA per major
/// (when Hermes signed them apart), each in two transactions after a lone close of the VAA
/// before it, every transaction with one signature and the largest budget. Only the first
/// group needs that close in the usual rotation (a VAA left by an interruption), but every
/// group does when another program's account takes one of the two VAA addresses: the other
/// address then holds each group's VAA in turn (`vaa_rotation`).
///
/// Example: `publication_bound(3, 1_000) == 9 * (5_000 + 1_400)`.
pub fn publication_bound(due: usize, micro_lamports_per_unit: u64) -> u64 {
    let transactions = 3 * due as u64;
    let per_transaction =
        SIGNATURE_FEE_LAMPORTS + priority_lamports(MAX_COMPUTE_UNITS, micro_lamports_per_unit);
    transactions * per_transaction
}

/// One tick; `Err` only when the command must stop.
///
/// Example: `let line = tick(&deps, &args)?; println!("{line}");`
pub fn tick(deps: &TickDeps, args: &PublishArgs) -> Result<Value, String> {
    if let Some(verdict) = deps
        .demand
        .map(DemandPoller::verdict)
        .filter(|v| !v.is_wanted())
    {
        return Ok(
            json!({"event": "idle", "demand": verdict.kind(), "detail": verdict.describe()}),
        );
    }
    match publish_due(deps, args) {
        Ok(line) => Ok(line),
        Err(TickHalt::Stop(reason)) => Err(reason),
        Err(TickHalt::Skip(reason)) => Ok(json!({"event": "skipped", "detail": reason})),
    }
}

fn publish_due(deps: &TickDeps, args: &PublishArgs) -> Result<Value, TickHalt> {
    let now = cluster_now(deps.rpc)?;
    let due = due_majors(deps.rpc, now)?;
    if due.is_empty() {
        return Ok(json!({"event": "fresh", "cluster_unix": now}));
    }
    let balance = balance_of(deps.rpc, &deps.publisher.pubkey())?;
    check_floor(balance, args.balance_floor_lamports)?;
    if let Some(capped) = cap_line(deps, args, due.len()) {
        return Ok(capped);
    }
    let groups = fetched_groups(deps.hermes, &due)?;
    if groups.is_empty() {
        return Ok(json!({"event": "nothing_newer", "due": symbols(&due)}));
    }
    let outcome = publish_groups(&publish_context(deps, args), &groups);
    let spent_at = deps.wall.unix_ms();
    deps.ledger
        .record(spent_at, outcome.fees())
        .map_err(TickHalt::Stop)?;
    Ok(publication_line(deps, args, &groups, &outcome, balance))
}

/// The cluster's own Unix time, which account ages are measured against.
fn cluster_now(rpc: &dyn SolanaRpc) -> Result<i64, String> {
    SysvarClock::new(rpc)
        .unix_now()
        .map_err(|e| format!("the cluster's clock: {e}"))
}

fn check_floor(balance: u64, floor: u64) -> Result<(), TickHalt> {
    match balance < floor {
        false => Ok(()),
        true => Err(TickHalt::Stop(format!(
            "the publisher holds {balance} lamports, expected at least the floor {floor}; stopped"
        ))),
    }
}

/// `Some` line when the cost bound would take the last 24 h past the daily cap.
fn cap_line(deps: &TickDeps, args: &PublishArgs, due: usize) -> Option<Value> {
    let spent = deps.ledger.spent_in_day(deps.wall.unix_ms());
    let bound = publication_bound(due, args.priority_fee_micro_lamports);
    let cap = args.max_spend_lamports_per_day;
    (spent + bound > cap).then(|| {
        json!({"event": "capped", "spent_24h_lamports": spent, "bound_lamports": bound,
            "max_spend_lamports_per_day": cap})
    })
}

fn fetched_groups(hermes: &dyn LatestHermes, due: &[DueMajor]) -> Result<Vec<VaaGroup>, String> {
    let feeds = due
        .iter()
        .map(|major| FeedId::from_hex(major.asset.pyth_feed_id))
        .collect::<Result<Vec<_>, _>>()?;
    let body = hermes
        .latest_updates(&feeds)
        .map_err(|e| format!("Hermes: {e:?}"))?;
    let batch = parse_hermes_batch(&body)?;
    let payloads = batch
        .payloads
        .iter()
        .map(|payload| split_signed_payload(payload))
        .collect::<Result<Vec<_>, _>>()?;
    vaa_groups(&payloads, due)
}

fn publish_context<'a>(deps: &'a TickDeps, args: &PublishArgs) -> PublishContext<'a> {
    PublishContext {
        rpc: deps.rpc,
        sender: deps.sender,
        publisher: deps.publisher,
        micro_lamports_per_unit: args.priority_fee_micro_lamports,
    }
}

/// The JSON line of one publication, landed or not, with its cost.
fn publication_line(
    deps: &TickDeps,
    args: &PublishArgs,
    groups: &[VaaGroup],
    outcome: &PublishOutcome,
    balance_before: u64,
) -> Value {
    let event = outcome.error.as_ref().map_or("published", |_| "failed");
    let transactions: Vec<Value> = outcome.landed.iter().map(transaction_json).collect();
    json!({"event": event, "unix_ms": deps.wall.unix_ms(), "posts": posts_json(groups),
        "transactions": transactions, "fee_lamports": outcome.fees(),
        "failed_transaction": outcome.failed.as_ref().map(transaction_json),
        "foreign_vaa_accounts": foreign_json(&outcome.foreign_vaa_accounts),
        "rent_moved_lamports": i64::try_from(outcome.rent_moved()).unwrap_or(i64::MAX),
        "priority_fee_micro_lamports": args.priority_fee_micro_lamports,
        "spent_24h_lamports": deps.ledger.spent_in_day(deps.wall.unix_ms()),
        "max_spend_lamports_per_day": args.max_spend_lamports_per_day,
        "balance_before_lamports": balance_before, "error": outcome.error})
}

fn posts_json(groups: &[VaaGroup]) -> Vec<Value> {
    let posts = groups.iter().flat_map(|group| group.posts.iter());
    posts
        .map(|post| {
            json!({"symbol": post.symbol, "account": price_feed_address(MAJORS_SHARD, &post.feed_id).to_string(),
                "publish_time": post.publish_time, "price": post.price.to_string(), "expo": post.expo})
        })
        .collect()
}

fn transaction_json(priced: &PricedTransaction) -> Value {
    json!({"signature": priced.sent.signature, "fee": priced.sent.fee,
        "priority_lamports": priced.priority_lamports(), "compute_units": priced.sent.compute_units,
        "compute_unit_limit": priced.compute_unit_limit,
        "lamports": -priced.sent.balance_deltas[0]})
}

/// Another program's accounts at the publisher's VAA addresses, by address and owner.
fn foreign_json(foreign: &[(Pubkey, Pubkey)]) -> Vec<Value> {
    let entry = |(address, owner): &(Pubkey, Pubkey)| json!({"address": address.to_string(), "owner": owner.to_string()});
    foreign.iter().map(entry).collect()
}

fn symbols(due: &[DueMajor]) -> Vec<&'static str> {
    due.iter().map(|major| major.asset.symbol).collect()
}

#[cfg(test)]
#[path = "publish_tick_tests.rs"]
mod tests;
