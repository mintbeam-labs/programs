use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, TokenAccount};
use mintbeam_feeds::guard::ensure;
use mintbeam_feeds::FeedConfig;

use crate::constants::*;
use crate::errors::PredictError;
use crate::state::{RoundSeries, SeriesParams};

#[derive(Accounts)]
#[instruction(params: SeriesParams)]
pub struct CreateSeries<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    /// Pinned for every round of the series; owner checked by `Account`.
    pub feed: Box<Account<'info, FeedConfig>>,
    pub collateral_mint: Box<Account<'info, Mint>>,
    #[account(
        init,
        payer = admin,
        space = 8 + RoundSeries::INIT_SPACE,
        seeds = [SERIES_SEED, admin.key().as_ref(), feed.key().as_ref(), &params.window_secs.to_le_bytes()],
        bump,
    )]
    pub series: Box<Account<'info, RoundSeries>>,
    /// The PDA that will sign as AMM market authority. Not created here: it only
    /// needs SOL (a plain transfer) before rounds are opened.
    #[account(seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump)]
    pub market_authority: SystemAccount<'info>,
    /// Receives withdrawn creator fees, fixed for the life of the series. It must hold
    /// the collateral and must not belong to the PDA (fees would never leave it).
    #[account(
        constraint = fee_destination.mint == collateral_mint.key() @ PredictError::WrongCollateralMint,
        constraint = fee_destination.owner != market_authority.key() @ PredictError::InvalidFeeDestination,
    )]
    pub fee_destination: Box<Account<'info, TokenAccount>>,
    pub system_program: Program<'info, System>,
}

/// Validate parameters and store the series.
///
/// Example: `create_series(SeriesParams { window_secs: 300, initial_price_bps: 0, .. })`.
pub fn handle_create_series(ctx: Context<CreateSeries>, params: SeriesParams) -> Result<()> {
    check_series_params(&params)?;
    let series = &mut ctx.accounts.series;
    series.admin = ctx.accounts.admin.key();
    series.keeper = params.keeper;
    series.feed = ctx.accounts.feed.key();
    series.collateral_mint = ctx.accounts.collateral_mint.key();
    series.window_secs = params.window_secs;
    series.initial_price_bps = params.initial_price_bps;
    series.max_open_ahead_secs = params.max_open_ahead_secs;
    series.void_grace_secs = params.void_grace_secs;
    series.retention_secs = params.retention_secs;
    series.fee_destination = ctx.accounts.fee_destination.key();
    series.bump = ctx.bumps.series;
    series.authority_bump = ctx.bumps.market_authority;
    Ok(())
}

/// Bounds of every series parameter, including the AMM's initial price rule.
///
/// Example: `check_series_params(&SeriesParams { window_secs: 300, initial_price_bps: 0, max_open_ahead_secs: 3_600, void_grace_secs: 120, retention_secs: 420, keeper })`.
pub fn check_series_params(params: &SeriesParams) -> Result<()> {
    ensure(
        series_params_in_range(params),
        PredictError::InvalidSeriesParams,
        || {
            format!(
            "{params:?}, expected window {MIN_WINDOW_SECS}..={MAX_WINDOW_SECS}, price 0 or {AMM_MIN_PRICE_BPS}..={AMM_MAX_PRICE_BPS}, ahead window..={MAX_OPEN_AHEAD_LIMIT_SECS}, grace 1..={MAX_VOID_GRACE_SECS}, retention window+grace..={MAX_RETENTION_SECS}"
        )
        },
    )
}

/// Window, grace and lead come first; retention must cover a neighbour round's whole
/// capture period (`window + grace`), so closing a shared observation breaks nobody.
fn series_params_in_range(params: &SeriesParams) -> bool {
    let window_ok = (MIN_WINDOW_SECS..=MAX_WINDOW_SECS).contains(&params.window_secs);
    let price_ok = params.initial_price_bps == 0
        || (AMM_MIN_PRICE_BPS..=AMM_MAX_PRICE_BPS).contains(&params.initial_price_bps);
    let ahead_ok =
        (params.window_secs..=MAX_OPEN_AHEAD_LIMIT_SECS).contains(&params.max_open_ahead_secs);
    let grace_ok = (1..=MAX_VOID_GRACE_SECS).contains(&params.void_grace_secs);
    // Both terms are bounded by 86_400 above, so the sum cannot overflow u32.
    let min_retention = params.window_secs.saturating_add(params.void_grace_secs);
    let retention_ok = (min_retention..=MAX_RETENTION_SECS).contains(&params.retention_secs);
    window_ok && price_ok && ahead_ok && grace_ok && retention_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> SeriesParams {
        SeriesParams {
            window_secs: 300,
            initial_price_bps: 0,
            max_open_ahead_secs: 3_600,
            void_grace_secs: 120,
            retention_secs: 420,
            keeper: Pubkey::new_unique(),
        }
    }

    fn rejected(params: SeriesParams) -> bool {
        check_series_params(&params).unwrap_err() == PredictError::InvalidSeriesParams.into()
    }

    #[test]
    fn accepts_the_first_product_values() {
        assert!(check_series_params(&params()).is_ok());
        assert!(check_series_params(&SeriesParams {
            initial_price_bps: 5_000,
            ..params()
        })
        .is_ok());
    }

    #[test]
    fn rejects_initial_prices_the_amm_refuses() {
        assert!(rejected(SeriesParams {
            initial_price_bps: 99,
            ..params()
        }));
        assert!(rejected(SeriesParams {
            initial_price_bps: 9_901,
            ..params()
        }));
    }

    #[test]
    fn rejects_a_lead_shorter_than_one_window() {
        assert!(rejected(SeriesParams {
            max_open_ahead_secs: 299,
            ..params()
        }));
    }

    #[test]
    fn rejects_a_retention_shorter_than_window_plus_grace_or_over_the_cap() {
        assert!(rejected(SeriesParams {
            retention_secs: 419,
            ..params()
        }));
        assert!(rejected(SeriesParams {
            retention_secs: MAX_RETENTION_SECS + 1,
            ..params()
        }));
        assert!(check_series_params(&SeriesParams {
            retention_secs: MAX_RETENTION_SECS,
            ..params()
        })
        .is_ok());
    }

    #[test]
    fn rejects_out_of_range_window_and_grace() {
        assert!(rejected(SeriesParams {
            window_secs: 59,
            ..params()
        }));
        assert!(rejected(SeriesParams {
            void_grace_secs: 0,
            ..params()
        }));
    }
}
