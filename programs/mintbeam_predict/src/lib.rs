//! Mintbeam Predict: the resolution adapter between Mintbeam price observations and
//! the PREDICT pm-AMM (third party, not Mintbeam's). Each 5-minute Up/Down round
//! owns one AMM market whose authority is a PDA of this program, so only the rules
//! below can resolve it.
#![allow(unexpected_cfgs)]

pub mod amm_adapter;
mod amm_bindings;
pub mod constants;
pub mod errors;
pub mod events;
pub mod instructions;
pub mod outcome_rules;
pub mod state;
pub mod window_math;

use anchor_lang::prelude::*;

pub use constants::*;
pub use instructions::*;
pub use state::*;

declare_id!("5Rj6PgTxzMTmLvB6ES4Q89TUsJXCi6WX1zLys82td7bj");

pub use amm_bindings::pm_amm;

#[program]
pub mod mintbeam_predict {
    use super::*;

    /// Create a series of rounds for one feed and window length.
    /// Example: `create_series(SeriesParams { window_secs: 300, initial_price_bps: 0, .. })`.
    pub fn create_series(ctx: Context<CreateSeries>, params: SeriesParams) -> Result<()> {
        instructions::handle_create_series(ctx, params)
    }

    /// Keeper-only: open a future round and create its AMM market by CPI.
    /// Example: `open_round(1_796_567_100, random_market_id)` at least 1 s before 1_796_567_100.
    pub fn open_round(ctx: Context<OpenRound>, start_ts: i64, amm_market_id: u64) -> Result<()> {
        instructions::handle_open_round(ctx, start_ts, amm_market_id)
    }

    /// Permissionless: capture the opening or closing observation by CPI into Feeds.
    /// Example: `capture_observation(RoundBoundary::Open)` just after `start_ts`.
    pub fn capture_observation(
        ctx: Context<CaptureObservation>,
        boundary: RoundBoundary,
    ) -> Result<()> {
        instructions::handle_capture_observation(ctx, boundary)
    }

    /// Permissionless: decide Up/Down/Tie/Void and resolve the AMM market by CPI.
    /// Example: `resolve_round()` once the closing observation exists.
    pub fn resolve_round(ctx: Context<ResolveRound>) -> Result<()> {
        instructions::handle_resolve_round(ctx)
    }

    /// Permissionless: after resolution plus the series retention, log the round's
    /// final facts and return the rent of the round and of its observations.
    /// Example: `close_round()` at `resolved_at + retention_secs` or later.
    pub fn close_round(ctx: Context<CloseRound>) -> Result<()> {
        instructions::handle_close_round(ctx)
    }

    /// Admin-only: move creator fees from a market-authority token account to the
    /// series' fixed destination. Example: `withdraw_creator_fees()` signed by the admin.
    pub fn withdraw_creator_fees(ctx: Context<WithdrawCreatorFees>) -> Result<()> {
        instructions::handle_withdraw_creator_fees(ctx)
    }
}
