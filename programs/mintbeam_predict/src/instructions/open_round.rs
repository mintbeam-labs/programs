use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, Token};
use mintbeam_feeds::FeedConfig;

use crate::amm_adapter::{
    create_amm_market, market_name, AmmInitializeMarket, AmmMarketTerms, PmAmm,
};
use crate::constants::*;
use crate::errors::PredictError;
use crate::state::{market_authority_seeds, RoundOutcome, RoundSeries, RoundWindow};
use crate::window_math::{check_open_timing, check_window_alignment, window_end};

#[derive(Accounts)]
#[instruction(start_ts: i64)]
pub struct OpenRound<'info> {
    #[account(mut)]
    pub keeper: Signer<'info>,
    #[account(
        has_one = keeper @ PredictError::NotSeriesKeeper,
        has_one = feed @ PredictError::WrongFeed,
        has_one = collateral_mint @ PredictError::WrongCollateralMint,
    )]
    pub series: Box<Account<'info, RoundSeries>>,
    pub feed: Box<Account<'info, FeedConfig>>,
    #[account(
        init,
        payer = keeper,
        space = 8 + RoundWindow::INIT_SPACE,
        seeds = [ROUND_SEED, series.key().as_ref(), &start_ts.to_le_bytes()],
        bump,
    )]
    pub round: Box<Account<'info, RoundWindow>>,
    /// Signs `initialize_market` as authority and pays the AMM accounts' rent.
    #[account(mut, seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump = series.authority_bump)]
    pub market_authority: SystemAccount<'info>,
    /// CHECK: created by the AMM at its PDA `["market", market_id]`, which it verifies.
    #[account(mut)]
    pub amm_market: UncheckedAccount<'info>,
    pub collateral_mint: Box<Account<'info, Mint>>,
    /// CHECK: AMM PDA `["yes_mint", market]`, created and verified by the AMM.
    #[account(mut)]
    pub yes_mint: UncheckedAccount<'info>,
    /// CHECK: AMM PDA `["no_mint", market]`, created and verified by the AMM.
    #[account(mut)]
    pub no_mint: UncheckedAccount<'info>,
    /// CHECK: AMM PDA `["vault", market]`, created and verified by the AMM.
    #[account(mut)]
    pub vault: UncheckedAccount<'info>,
    /// CHECK: Metaplex metadata PDA of `yes_mint`, created by Metaplex via the AMM.
    #[account(mut)]
    pub yes_metadata: UncheckedAccount<'info>,
    /// CHECK: Metaplex metadata PDA of `no_mint`, created by Metaplex via the AMM.
    #[account(mut)]
    pub no_metadata: UncheckedAccount<'info>,
    /// CHECK: the AMM enforces the Metaplex Token Metadata program address.
    pub token_metadata_program: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
    pub amm_program: Program<'info, PmAmm>,
}

/// Check the schedule, create the AMM market by CPI, then record the round.
///
/// Example: `open_round(1_796_567_100, random_u64)`, signed by the series keeper before the window starts.
pub fn handle_open_round(ctx: Context<OpenRound>, start_ts: i64, amm_market_id: u64) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let end_ts = check_round_schedule(&ctx.accounts.series, start_ts, now)?;
    ctx.accounts
        .create_market(amm_market_id, start_ts, end_ts)?;
    let bump = ctx.bumps.round;
    ctx.accounts
        .record_round(start_ts, end_ts, amm_market_id, bump);
    Ok(())
}

/// End of a valid round starting at `start_ts`, or the rule it breaks.
fn check_round_schedule(series: &RoundSeries, start_ts: i64, now: i64) -> Result<i64> {
    check_window_alignment(start_ts, series.window_secs)?;
    let end_ts = window_end(start_ts, series.window_secs)?;
    check_open_timing(now, start_ts, end_ts, series.max_open_ahead_secs)?;
    Ok(end_ts)
}

impl<'info> OpenRound<'info> {
    fn create_market(&self, market_id: u64, start_ts: i64, end_ts: i64) -> Result<()> {
        let series_key = self.series.key();
        let bump = [self.series.authority_bump];
        let seeds = market_authority_seeds(&series_key, &bump);
        let terms = AmmMarketTerms {
            market_id,
            end_ts,
            name: market_name(self.feed.symbol_str(), start_ts),
            initial_price_bps: self.series.initial_price_bps,
        };
        create_amm_market(self.amm_accounts(), &[&seeds], terms)
    }

    fn amm_accounts(&self) -> AmmInitializeMarket<'info> {
        AmmInitializeMarket {
            authority: self.market_authority.to_account_info(),
            market: self.amm_market.to_account_info(),
            collateral_mint: self.collateral_mint.to_account_info(),
            yes_mint: self.yes_mint.to_account_info(),
            no_mint: self.no_mint.to_account_info(),
            vault: self.vault.to_account_info(),
            yes_metadata: self.yes_metadata.to_account_info(),
            no_metadata: self.no_metadata.to_account_info(),
            token_metadata_program: self.token_metadata_program.to_account_info(),
            system_program: self.system_program.to_account_info(),
            token_program: self.token_program.to_account_info(),
            rent: self.rent.to_account_info(),
        }
    }

    fn record_round(&mut self, start_ts: i64, end_ts: i64, amm_market_id: u64, bump: u8) {
        let round = &mut self.round;
        round.series = self.series.key();
        round.feed = self.feed.key();
        round.start_ts = start_ts;
        round.end_ts = end_ts;
        round.amm_market = self.amm_market.key();
        round.amm_market_id = amm_market_id;
        round.open = None;
        round.close = None;
        round.outcome = RoundOutcome::Pending;
        round.bump = bump;
        round.rent_payer = self.keeper.key();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> RoundSeries {
        RoundSeries {
            admin: Pubkey::default(),
            keeper: Pubkey::default(),
            feed: Pubkey::default(),
            collateral_mint: Pubkey::default(),
            window_secs: 300,
            initial_price_bps: 0,
            max_open_ahead_secs: 3_600,
            void_grace_secs: 120,
            retention_secs: 420,
            fee_destination: Pubkey::default(),
            bump: 0,
            authority_bump: 0,
        }
    }

    #[test]
    fn schedule_returns_the_window_end() {
        assert_eq!(
            check_round_schedule(&series(), 1_796_567_100, 1_796_567_000).unwrap(),
            1_796_567_400
        );
    }

    #[test]
    fn schedule_rejects_a_misaligned_start() {
        let result = check_round_schedule(&series(), 1_796_567_150, 1_796_567_000);
        assert_eq!(result.unwrap_err(), PredictError::WindowNotAligned.into());
    }
}
