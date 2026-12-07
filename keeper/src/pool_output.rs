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
        "decimal":decimal_text(observed.price, observed.expo),
        "confidence":observed.conf.to_string(),"publish_time":observed.publish_time})
}

/// `mantissa × 10^exponent` written out exactly, with every digit the exponent gives.
///
/// Example: `decimal_text(123_456, -8) == "0.00123456"`.
pub fn decimal_text(mantissa: i64, exponent: i32) -> String {
    let sign = if mantissa < 0 { "-" } else { "" };
    let digits = mantissa.unsigned_abs().to_string();
    if exponent >= 0 {
        return format!("{sign}{digits}{}", "0".repeat(exponent as usize));
    }
    let scale = exponent.unsigned_abs() as usize;
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (whole, fraction) = padded.split_at(padded.len() - scale);
    format!("{sign}{whole}.{fraction}")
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
    let observed = major_price(rpc, paired, update)?;
    mintbeam_feeds::quote_rules::validate_for_read(&observed, &FEED_LIMITS, now)
        .map_err(|e| e.to_string())?;
    Ok(observed)
}

/// The verified Pyth price of `paired`'s major as stored, without the freshness check.
/// Example: `major_price(rpc, &wrapped_sol, &update)?.publish_time`.
pub fn major_price(
    rpc: &dyn SolanaRpc,
    paired: &Pubkey,
    update: &Pubkey,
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

/// A major of exactly 1: composing with it prices the token in its paired asset.
pub const UNIT_PRICE: ObservedPrice = ObservedPrice {
    price: 1,
    conf: 0,
    expo: 0,
    publish_time: 0,
    prev_publish_time: 0,
};

/// The program's own spot arithmetic on discovered reserves.
/// Example: `pool_price(&pool, UNIT_PRICE)?` is the token's price in its paired asset.
pub fn pool_price(pool: &FoundPool, major: ObservedPrice) -> Result<ObservedPrice, String> {
    mintbeam_feeds::dex_math::usd_spot(pool.reserves, pool.decimals[0], pool.decimals[1], major)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_are_exact_for_every_exponent_and_sign() {
        assert_eq!(decimal_text(123_456, -8), "0.00123456");
        assert_eq!(decimal_text(13_812_345_678, -8), "138.12345678");
        assert_eq!(decimal_text(5, -12), "0.000000000005");
        assert_eq!(decimal_text(-25, -1), "-2.5");
        assert_eq!(decimal_text(7, 2), "700");
        assert_eq!(decimal_text(0, -2), "0.00");
        assert_eq!(decimal_text(i64::MIN, -3), "-9223372036854775.808");
    }

    #[test]
    fn price_json_carries_the_exact_decimal() {
        let observed = ObservedPrice {
            price: 1_250,
            expo: -3,
            ..UNIT_PRICE
        };
        assert_eq!(price_json(observed)["decimal"], "1.250");
    }
}
