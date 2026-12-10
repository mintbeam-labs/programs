//! Mintbeam Feeds: registered price references that any program can read in the
//! same transaction, and write-once price observations at round boundaries.
//!
//! Observations are closed by whoever signed as their close authority, which returns
//! the rent to the payer; `mintbeam_predict` does so once its rounds are done.
//!
//! Prices come from external oracles through `price_source` (Pyth Core pull for
//! majors; a mock oracle for local tests). This program never sees an HTTP API.
#![allow(unexpected_cfgs)]

pub mod asset_binding;
pub mod constants;
pub mod dex_math;
pub mod dex_read;
pub mod errors;
pub mod guard;
pub mod instructions;
pub mod pool_source;
pub mod price_math;
pub mod price_source;
pub mod quote_rules;
pub mod state;

use anchor_lang::prelude::*;

pub use constants::*;
pub use instructions::*;
pub use state::*;
#[cfg(not(feature = "mainnet"))] // devnet; the mainnet id is at the end of this file
declare_id!("4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS");

#[program]
pub mod mintbeam_feeds {
    use super::*;

    /// Register a pool-backed spot reference. Example: `register_dex_feed(ctx, params)`.
    pub fn register_dex_feed(ctx: Context<RegisterDexFeed>, params: DexRegistration) -> Result<()> {
        instructions::handle_register_dex_feed(ctx, params)
    }

    /// Authority-only re-point to a validated replacement pool. Example: `repoint_dex_feed(ctx, PoolLayout::PumpSwap)`.
    pub fn repoint_dex_feed(
        ctx: Context<RepointDexFeed>,
        layout: pool_source::PoolLayout,
    ) -> Result<()> {
        instructions::handle_repoint_dex_feed(ctx, layout)
    }

    /// Register a feed under the signer's namespace.
    /// Example: `register_feed(b"BTC/USD" padded, PriceSource { kind: PythPull, feed_id }, limits)`.
    pub fn register_feed(
        ctx: Context<RegisterFeed>,
        symbol: [u8; SYMBOL_LEN],
        source: PriceSource,
        limits: FeedLimits,
    ) -> Result<()> {
        instructions::handle_register_feed(ctx, symbol, source, limits)
    }

    /// Read and validate the current price; returned as return data.
    /// Example (CPI): `mintbeam_feeds::cpi::read_price(ctx)?.get()`.
    pub fn read_price(ctx: Context<ReadPrice>) -> Result<ObservedPrice> {
        instructions::handle_read_price(ctx)
    }

    /// Record (once) the price of `boundary_ts` under the unique-update rule; returned
    /// as return data. Example (CPI): `mintbeam_feeds::cpi::record_observation(ctx, start_ts)?.get()`.
    pub fn record_observation(
        ctx: Context<RecordObservation>,
        boundary_ts: i64,
    ) -> Result<ObservedPrice> {
        instructions::handle_record_observation(ctx, boundary_ts)
    }

    /// Close an observation, signed by its recorded close authority; the rent goes
    /// back to its payer. Example (CPI): `mintbeam_feeds::cpi::close_observation(ctx)`.
    pub fn close_observation(ctx: Context<CloseObservation>) -> Result<()> {
        instructions::handle_close_observation(ctx)
    }
}

// The program id per cluster. Every build answers to the devnet id above (tests, devnet,
// `mintbeam_predict`'s CPI) except one made with `--features mainnet`, which only
// `scripts/deploy-mainnet.sh` and the keeper's `mainnet` feature make. Both deploy scripts
// read the id back from the binary they send. This line is the only place that names the
// mainnet id; until its keypair exists it holds a placeholder the deploy script refuses.
// It sits after the program module, and the devnet line above took a blank line's place,
// so the default builds keep their bytes: `mintbeam_predict` embeds this file's line numbers.
#[cfg(feature = "mainnet")]
declare_id!("MintFeedsMainnetP1aceho1der1111111111111111");
