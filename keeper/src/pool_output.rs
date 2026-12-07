//! JSON prices are integer decimal pairs, avoiding float precision loss in clients.
use crate::{
    chain::SolanaRpc,
    config::FEED_LIMITS,
    pool_snapshot::{required_accounts, FoundPool},
};
use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::{asset_binding::*, pool_source::PoolLayout, ObservedPrice};
use serde_json::{json, Value};

/// Compact quote shape. Example: `price_json(observed)`.
pub fn price_json(observed: ObservedPrice) -> Value {
    json!({"mantissa":observed.price.to_string(),"exponent":observed.expo,
        "confidence":observed.conf.to_string(),"publish_time":observed.publish_time})
}

/// Stable CLI layout names. Example: `layout_name(PoolLayout::PumpCurve) == "pump-curve"`.
pub fn layout_name(layout: PoolLayout) -> &'static str {
    match layout {
        PoolLayout::PumpCurve => "pump-curve",
        PoolLayout::PumpSwap => "pump-swap",
        PoolLayout::RaydiumCpmm => "raydium-cpmm",
    }
}

/// Authenticate an available major price, including freshness and full verification.
/// Example: `major_quote(rpc, &wrapped_sol, &update, now)?`.
pub fn major_quote(
    rpc: &dyn SolanaRpc,
    paired: &Pubkey,
    update: &Pubkey,
    now: i64,
) -> Result<ObservedPrice, String> {
    let source = major_source(paired)
        .ok_or_else(|| format!("paired={paired}, expected audited major binding"))?;
    let accounts = required_accounts(rpc, &[*update])?;
    let quote = mintbeam_feeds::price_source::quote_from_parts(
        &mintbeam_feeds::price_source::PythPullDecoder,
        &source,
        &accounts[0].owner,
        &accounts[0].data,
    )
    .map_err(|e| e.to_string())?;
    mintbeam_feeds::quote_rules::validate_for_read(&quote.observed, &FEED_LIMITS, now)
        .map_err(|e| e.to_string())?;
    Ok(quote.observed)
}

/// One candidate with all read references and exact prices. Example: `pool_json(&pool, Some(major))?`.
pub fn pool_json(pool: &FoundPool, major: Option<ObservedPrice>) -> Result<Value, String> {
    let quote: ObservedPrice = pool_price(pool, UNIT_PRICE)?;
    let usd: Option<ObservedPrice> = major.map(|price| pool_price(pool, price)).transpose()?;
    Ok(
        json!({"layout":layout_name(pool.layout),"pool":pool.pool.to_string(),
        "token_mint":pool.token.to_string(),"paired_mint":pool.paired.to_string(),
        "decimals":pool.decimals,"vaults":pool.vaults.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "reserves":{"token":pool.reserves.token.to_string(),"paired":pool.reserves.paired.to_string(),
            "real_paired_liquidity":pool.reserves.liquidity.to_string()},
        "paired_price":price_json(quote),"major_usd":major.map(price_json),"usd_price":usd.map(price_json)}),
    )
}

const UNIT_PRICE: ObservedPrice = ObservedPrice {
    price: 1,
    conf: 0,
    expo: 0,
    publish_time: 0,
    prev_publish_time: 0,
};

fn pool_price(pool: &FoundPool, major: ObservedPrice) -> Result<ObservedPrice, String> {
    mintbeam_feeds::dex_math::usd_spot(pool.reserves, pool.decimals[0], pool.decimals[1], major)
        .map_err(|e| e.to_string())
}
