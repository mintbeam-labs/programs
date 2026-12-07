//! Read references are bound at registration; a caller cannot substitute a deeper pool.
use crate::pool_source::reserves::{snapshot_reserves, PoolReserves};
use crate::{
    errors::FeedsError,
    guard::ensure,
    pool_source::{decode_pool, DexFeedConfig},
    state::*,
};
use anchor_lang::prelude::*;

/// Decode a program-owned major feed and enforce the mint binding.
/// Example: `checked_major(&account, &paired_mint)?`.
pub fn checked_major(account: &AccountInfo, paired: &Pubkey) -> Result<FeedConfig> {
    ensure(
        *account.owner == crate::ID,
        FeedsError::WrongSourceOwner,
        || format!("major owner={}, expected {}", account.owner, crate::ID),
    )?;
    let bytes = account.try_borrow_data()?;
    let major: FeedConfig = FeedConfig::try_deserialize(&mut bytes.as_ref())?;
    check_major_binding(&major, paired)?;
    Ok(major)
}

fn check_major_binding(major: &FeedConfig, paired: &Pubkey) -> Result<()> {
    ensure(
        major.source.kind == PriceSourceKind::PythPull
            && major.asset_mint == *paired
            && *paired != Pubkey::default(),
        FeedsError::WrongMajorAsset,
        || {
            format!(
                "paired={paired} major asset={} kind={:?}, expected matching bound Pyth major",
                major.asset_mint, major.source.kind
            )
        },
    )
}

/// Authenticate pool and enforce its real paired liquidity floor.
/// Example: `read_reserves(&config, &mint, &pool, vaults)?`.
pub fn read_reserves(
    config: &DexFeedConfig,
    token: &Pubkey,
    pool: &AccountInfo,
    vaults: &[AccountInfo],
) -> Result<PoolReserves> {
    ensure(
        *pool.key == config.pool,
        FeedsError::WrongPoolReference,
        || format!("pool={}, expected {}", pool.key, config.pool),
    )?;
    let bytes = pool.try_borrow_data()?;
    let snapshot = decode_pool(config.layout, pool.key, pool.owner, token, &bytes)?;
    let reserves: PoolReserves = snapshot_reserves(&snapshot, vaults, token, &config.paired_mint)?;
    check_liquidity_floor(reserves.liquidity, config.min_paired_reserve)?;
    Ok(reserves)
}

fn check_liquidity_floor(liquidity: u64, floor: u64) -> Result<()> {
    ensure(
        floor > 0 && liquidity >= floor,
        FeedsError::InsufficientPoolLiquidity,
        || {
            format!(
                "liquidity={} floor={}, expected liquidity >= floor > 0",
                liquidity, floor
            )
        },
    )
}

/// Remaining accounts: major feed, major price, then the layout's vaults in pool order.
/// Example: `read_dex_price(feed, pool, remaining, now)?`.
pub fn read_dex_price(
    feed: &FeedConfig,
    pool: &AccountInfo,
    remaining: &[AccountInfo],
    now: i64,
) -> Result<ObservedPrice> {
    let config: &DexFeedConfig = dex_config(feed)?;
    let quote: ObservedPrice = read_major_leg(config, remaining, now)?;
    crate::quote_rules::validate_for_read(&quote, &feed.limits, now)?;
    let reserves: PoolReserves = read_reserves(config, &feed.asset_mint, pool, &remaining[2..])?;
    crate::dex_math::usd_spot(
        reserves,
        config.token_decimals,
        config.paired_decimals,
        quote,
    )
}

/// Require a DEX reference with a diagnostic. Example: `dex_config(feed)?`.
pub fn dex_config(feed: &FeedConfig) -> Result<&DexFeedConfig> {
    feed.dex.as_ref().ok_or_else(|| {
        crate::guard::log_rejection(&format!(
            "source={:?} dex=None, expected registered DEX references",
            feed.source.kind
        ));
        error!(FeedsError::WrongPoolReference)
    })
}

fn read_major_leg(
    config: &DexFeedConfig,
    remaining: &[AccountInfo],
    now: i64,
) -> Result<ObservedPrice> {
    check_major_accounts(config, remaining)?;
    let major: FeedConfig = checked_major(&remaining[0], &config.paired_mint)?;
    let quote = crate::price_source::load_quote(&major.source, &remaining[1])?;
    crate::quote_rules::validate_for_read(&quote.observed, &major.limits, now)?;
    Ok(quote.observed)
}

fn check_major_accounts(config: &DexFeedConfig, remaining: &[AccountInfo]) -> Result<()> {
    ensure(remaining.len() >= 2, FeedsError::WrongPoolReference, || {
        format!(
            "remaining count={}, expected major feed, major price, vaults",
            remaining.len()
        )
    })?;
    ensure(
        *remaining[0].key == config.major_feed,
        FeedsError::WrongPoolReference,
        || format!("major={}, expected {}", remaining[0].key, config.major_feed),
    )
}
