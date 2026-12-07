//! The `dex_feeds` list of `deployments/<cluster>.json`. Each entry holds every account a
//! client passes to `read_price` for one DEX feed, in order, so it needs no pool
//! discovery. Amounts are decimal strings; a file written before DEX feeds has no list
//! and reads as an empty one.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::{pool_source::DexFeedConfig, FeedConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::instructions::dex_feeds::DexAccounts;
use crate::pool_cli_args::{parse_key, parse_pool};
use crate::pool_output::layout_name;

/// One registered DEX feed and the accounts of its `read_price`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DexFeedEntry {
    pub symbol: String,
    /// The feed account: `read_price`'s first account.
    pub address: String,
    pub token_mint: String,
    pub token_decimals: u8,
    /// The registered pool: `read_price`'s price source.
    pub pool: String,
    /// `pump-curve`, `pump-swap` or `raydium-cpmm`.
    pub layout: String,
    pub paired_mint: String,
    pub paired_decimals: u8,
    /// The registered Pyth feed of the paired asset (SOL/USD for wrapped SOL).
    pub major_feed: String,
    /// The Pyth `PriceUpdateV2` account passed for the major.
    pub major_price_account: String,
    /// The pool's vaults in its own order; none for a pump.fun curve.
    pub vaults: Vec<String>,
    /// Real paired base units the pool must hold for a read to succeed.
    pub min_paired_reserve: String,
    pub max_price_age_secs: u32,
    pub max_confidence_bps: u16,
    /// Every `read_price` account in order: feed, pool, major feed, major price, vaults.
    pub read_accounts: Vec<String>,
}

/// The typed accounts of an entry, ready for `read_dex_ix`.
#[derive(Clone, Debug)]
pub struct DexReadKeys {
    pub feed: Pubkey,
    pub layout: mintbeam_feeds::pool_source::PoolLayout,
    pub accounts: DexAccounts,
    pub major_price: Pubkey,
}

/// The DEX references of a feed account, or why it is not a DEX feed.
///
/// Example: `dex_of(&feed, &config)?.pool`.
pub fn dex_of(feed: &Pubkey, config: &FeedConfig) -> Result<DexFeedConfig, String> {
    config.dex.ok_or_else(|| {
        format!(
            "feed {feed} has source {:?} and no DEX references, expected a DEX feed",
            config.source.kind
        )
    })
}

/// The entry of a registered feed, given its pool's vaults and the major's Pyth account.
///
/// Example: `dex_feed_entry(&feed, &config, &pool.vaults, &push_sol)?.read_accounts`.
pub fn dex_feed_entry(
    feed: &Pubkey,
    config: &FeedConfig,
    vaults: &[Pubkey],
    major_price: &Pubkey,
) -> Result<DexFeedEntry, String> {
    let dex = dex_of(feed, config)?;
    let order = [*feed, dex.pool, dex.major_feed, *major_price];
    Ok(DexFeedEntry {
        symbol: config.symbol_str().to_string(),
        address: feed.to_string(),
        token_mint: config.asset_mint.to_string(),
        token_decimals: dex.token_decimals,
        pool: dex.pool.to_string(),
        layout: layout_name(dex.layout).to_string(),
        paired_mint: dex.paired_mint.to_string(),
        paired_decimals: dex.paired_decimals,
        major_feed: dex.major_feed.to_string(),
        major_price_account: major_price.to_string(),
        vaults: texts(vaults),
        min_paired_reserve: dex.min_paired_reserve.to_string(),
        max_price_age_secs: config.limits.max_price_age_secs,
        max_confidence_bps: config.limits.max_confidence_bps,
        read_accounts: texts(&[&order[..], vaults].concat()),
    })
}

fn texts(keys: &[Pubkey]) -> Vec<String> {
    keys.iter().map(ToString::to_string).collect()
}

impl DexFeedEntry {
    /// Parse the entry's addresses. Example: `read_dex_ix(&keys.feed, &keys.accounts, &keys.major_price)`.
    pub fn read_keys(&self) -> Result<DexReadKeys, String> {
        let (layout, pool) = parse_pool(&format!("{}:{}", self.layout, self.pool))?;
        let vaults: Vec<Pubkey> = self
            .vaults
            .iter()
            .map(|v| parse_key(v))
            .collect::<Result<_, _>>()?;
        let accounts = DexAccounts {
            pool,
            token: parse_key(&self.token_mint)?,
            paired: parse_key(&self.paired_mint)?,
            major: parse_key(&self.major_feed)?,
            vaults,
        };
        Ok(DexReadKeys {
            feed: parse_key(&self.address)?,
            layout,
            accounts,
            major_price: parse_key(&self.major_price_account)?,
        })
    }
}

/// The `dex_feeds` entries of a deployments file; none when the list is absent.
///
/// Example: `dex_feeds_of(&content)?.len()`.
pub fn dex_feeds_of(content: &Value) -> Result<Vec<DexFeedEntry>, String> {
    match content.get("dex_feeds") {
        None | Some(Value::Null) => Ok(vec![]),
        Some(list) => serde_json::from_value(list.clone())
            .map_err(|e| format!("dex_feeds: {e}, expected a list of DEX feed entries")),
    }
}

/// `content` with `entry` appended, or replacing the entry of the same feed address.
///
/// Example: `write_deployment(path, &with_dex_feed(&content, entry)?)?`.
pub fn with_dex_feed(content: &Value, entry: DexFeedEntry) -> Result<Value, String> {
    let mut entries = dex_feeds_of(content)?;
    match entries
        .iter_mut()
        .find(|known| known.address == entry.address)
    {
        Some(known) => *known = entry,
        None => entries.push(entry),
    }
    let mut updated = content.clone();
    updated["dex_feeds"] = serde_json::to_value(entries).expect("DEX entries serialize");
    Ok(updated)
}

/// A rewritten setup file keeps the `dex_feeds` of the file it replaces.
///
/// Example: `keep_dex_feeds(deployment_json(name, genesis, &targets), previous.as_ref())`.
pub fn keep_dex_feeds(mut fresh: Value, previous: Option<&Value>) -> Value {
    if let Some(list) = previous.and_then(|content| content.get("dex_feeds")) {
        fresh["dex_feeds"] = list.clone();
    }
    fresh
}

/// The entry whose symbol or feed address is `wanted`.
///
/// Example: `find_dex_feed(&content, "WIF/USD")?.pool`.
pub fn find_dex_feed(content: &Value, wanted: &str) -> Result<DexFeedEntry, String> {
    let entries = dex_feeds_of(content)?;
    let known: Vec<String> = entries.iter().map(|entry| entry.symbol.clone()).collect();
    entries
        .into_iter()
        .find(|entry| entry.symbol == wanted || entry.address == wanted)
        .ok_or_else(|| {
            format!("DEX feed '{wanted}' is not in dex_feeds, expected one of {known:?}")
        })
}

/// The file's registered Pyth feed bound to `paired` (SOL/USD for wrapped SOL).
///
/// Example: `major_feed_for(&content, &WRAPPED_SOL)? == sol_usd_feed`.
pub fn major_feed_for(content: &Value, paired: &Pubkey) -> Result<Pubkey, String> {
    let source = mintbeam_feeds::asset_binding::major_source(paired)
        .ok_or_else(|| format!("paired={paired}, expected wrapped SOL or USDC"))?;
    let wanted = hex::encode(source.feed_id);
    let feeds = content["feeds"].as_array().cloned().unwrap_or_default();
    let found = feeds
        .iter()
        .find(|feed| feed["pyth_feed_id"] == wanted.as_str());
    let address = found
        .and_then(|feed| feed["address"].as_str())
        .ok_or_else(|| {
            format!("no feed with pyth_feed_id {wanted} in the file, expected setup to register it")
        })?;
    parse_key(address)
}

#[cfg(test)]
#[path = "dex_deployment_tests.rs"]
mod tests;
