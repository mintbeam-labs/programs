//! `register-mainnet-majors`: BTC/USD, ETH/USD and SOL/USD under the publisher's key, and
//! nothing else (no collateral, no series, nothing of Predict). Registration reuses setup's
//! builder ([`register_major_ix`]). Idempotent: a feed that exists is checked against what
//! this command would register and left alone, so a rerun sends nothing.

use anchor_lang::prelude::Pubkey;
use anchor_lang::Space;
use mintbeam_feeds::{FeedConfig, ObservedPrice, PriceSource, PriceSourceKind};
use serde_json::{json, Value};
use solana_message::Message;
use solana_transaction::Transaction;

use crate::chain::priced_sender::{
    priority_lamports, send_priced, PricedTransaction, MAX_COMPUTE_UNITS,
};
use crate::chain::sender::TransactionSender;
use crate::chain::SolanaRpc;
use crate::config::{Asset, ASSETS, FEED_LIMITS};
use crate::dex_price_read::{observed_from_return, telling_logs};
use crate::dex_register::feed_config;
use crate::feed_id::FeedId;
use crate::instructions::feeds::read_price_ix;
use crate::pool_addresses::push_price_address_of;
use crate::pool_output::price_json;
use crate::setup::{major_feed_address, register_major_ix};

/// Lamports per signature; each registration is one transaction signed by the publisher.
pub const SIGNATURE_FEE_LAMPORTS: u64 = 5_000;

/// One major: its asset, its feed under the publisher and the Pyth account it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MajorTarget {
    pub asset: Asset,
    pub feed: Pubkey,
    pub price_account: Pubkey,
}

/// The three majors under `publisher`, in the order of [`ASSETS`].
///
/// Example: `major_targets(&publisher)[0].asset.symbol == "BTC/USD"`.
pub fn major_targets(publisher: &Pubkey) -> Vec<MajorTarget> {
    ASSETS
        .iter()
        .map(|asset| MajorTarget {
            asset: *asset,
            feed: major_feed_address(publisher, asset),
            price_account: push_price_address_of(&pyth_feed_id(asset)),
        })
        .collect()
}

fn pyth_feed_id(asset: &Asset) -> [u8; 32] {
    FeedId::from_hex(asset.pyth_feed_id)
        .expect("configured feed ids are hex")
        .0
}

/// The majors still to register; refuses a feed that exists with other settings.
///
/// Example: `missing_majors(&rpc, &major_targets(&publisher))?.is_empty()` after a setup.
pub fn missing_majors(
    rpc: &dyn SolanaRpc,
    targets: &[MajorTarget],
) -> Result<Vec<MajorTarget>, String> {
    let mut missing = Vec::new();
    for target in targets {
        match feed_config(rpc, &target.feed)? {
            None => missing.push(*target),
            Some(config) => check_registered(target, &config)?,
        }
    }
    Ok(missing)
}

/// An existing feed must be the Pyth pull feed this command would register.
fn check_registered(target: &MajorTarget, config: &FeedConfig) -> Result<(), String> {
    let source = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id: pyth_feed_id(&target.asset),
    };
    if config.source == source && config.limits == FEED_LIMITS && config.dex.is_none() {
        return Ok(());
    }
    Err(format!(
        "feed {} ({}) exists with source {:?} limits {:?}, expected {source:?} {FEED_LIMITS:?}",
        target.feed, target.asset.symbol, config.source, config.limits
    ))
}

/// Rent of one `FeedConfig` plus the most its one-signature transaction can pay in fees at
/// `micro_lamports_per_unit` (priority over the largest compute budget).
///
/// Example: `feed_cost(&rpc, 1_000)? * missing.len() as u64`.
pub fn feed_cost(rpc: &dyn SolanaRpc, micro_lamports_per_unit: u64) -> Result<u64, String> {
    let rent = rpc
        .rent_minimum(8 + FeedConfig::INIT_SPACE)
        .map_err(|e| e.to_string())?;
    Ok(rent
        + SIGNATURE_FEE_LAMPORTS
        + priority_lamports(MAX_COMPUTE_UNITS, micro_lamports_per_unit))
}

/// Refuse a cost above the ceiling or the publisher's balance.
///
/// Example: `check_budget(cost, args.max_spend_lamports, balance)?`.
pub fn check_budget(cost: u64, max_spend: Option<u64>, balance: u64) -> Result<(), String> {
    if let Some(ceiling) = max_spend.filter(|ceiling| cost > *ceiling) {
        return Err(format!(
            "estimate {cost} lamports is above --max-spend-lamports {ceiling}, expected at most the ceiling"
        ));
    }
    if balance < cost {
        return Err(format!(
            "the publisher holds {balance} lamports, expected at least the estimate {cost}"
        ));
    }
    Ok(())
}

/// One transaction per missing feed, each with a compute limit measured by simulation and
/// a priority of `micro_lamports_per_unit`; stops once the publisher has spent more than
/// `max_spend`.
///
/// Example: `register_majors(&sender, &rpc, &missing, Some(10_000_000), 1_000)?.len()`.
pub fn register_majors(
    sender: &TransactionSender,
    rpc: &dyn SolanaRpc,
    missing: &[MajorTarget],
    max_spend: Option<u64>,
    micro_lamports_per_unit: u64,
) -> Result<Vec<PricedTransaction>, String> {
    let mut sent = Vec::new();
    for target in missing {
        sent.push(register_major(
            sender,
            rpc,
            target,
            micro_lamports_per_unit,
        )?);
        check_spent(&sent, max_spend, target.asset.symbol)?;
    }
    Ok(sent)
}

/// One major's feed, registered by the publisher with a measured compute limit.
fn register_major(
    sender: &TransactionSender,
    rpc: &dyn SolanaRpc,
    target: &MajorTarget,
    micro_lamports_per_unit: u64,
) -> Result<PricedTransaction, String> {
    let publisher = sender.payer();
    let ix = register_major_ix(&publisher, &target.asset);
    send_priced(
        sender,
        rpc,
        &[ix],
        &[],
        &[publisher],
        micro_lamports_per_unit,
    )
    .map_err(|e| format!("register_feed {}: {e}", target.asset.symbol))
}

/// Lamports the publisher lost over `sent`, from each transaction's balance change.
///
/// Example: `spent_lamports(&sent) <= ceiling`.
pub fn spent_lamports(sent: &[PricedTransaction]) -> u64 {
    let total: i128 = sent.iter().map(|tx| -tx.sent.balance_deltas[0]).sum();
    u64::try_from(total.max(0)).unwrap_or(u64::MAX)
}

fn check_spent(
    sent: &[PricedTransaction],
    max_spend: Option<u64>,
    after: &str,
) -> Result<(), String> {
    let spent = spent_lamports(sent);
    match max_spend {
        Some(ceiling) if spent > ceiling => Err(format!(
            "spent {spent} lamports after {after}, above --max-spend-lamports {ceiling}; stopped"
        )),
        _ => Ok(()),
    }
}

/// Simulated `read_price` of one major, paid (never charged) by `fee_payer`: the price the
/// program returns, or its refusal with the log lines that explain it.
///
/// Example: `read_major(&rpc, &targets[1], &publisher)["price"]["decimal"]`.
pub fn read_major(rpc: &dyn SolanaRpc, target: &MajorTarget, fee_payer: &Pubkey) -> Value {
    let (price, refusal) = match simulated_price(rpc, target, fee_payer) {
        Ok(observed) => (Some(price_json(observed)), None),
        Err(refusal) => (None, Some(refusal)),
    };
    json!({"symbol": target.asset.symbol, "feed": target.feed.to_string(),
        "price_account": target.price_account.to_string(), "price": price, "refusal": refusal})
}

fn simulated_price(
    rpc: &dyn SolanaRpc,
    target: &MajorTarget,
    fee_payer: &Pubkey,
) -> Result<ObservedPrice, String> {
    let ix = read_price_ix(&target.feed, &target.price_account);
    let transaction = Transaction::new_unsigned(Message::new(&[ix], Some(fee_payer)));
    let simulation = rpc
        .simulate_transaction(&transaction)
        .map_err(|e| e.to_string())?;
    if let Some(error) = simulation.error {
        return Err(format!("{error} {:?}", telling_logs(&simulation.logs)));
    }
    observed_from_return(simulation.return_data.as_deref())
}

#[cfg(test)]
#[path = "mainnet_majors_tests.rs"]
pub(crate) mod tests;
