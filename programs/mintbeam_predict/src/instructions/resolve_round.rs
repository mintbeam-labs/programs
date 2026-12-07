use anchor_lang::prelude::*;
use mintbeam_feeds::guard::ensure;

use crate::amm_adapter::{resolve_amm_market, AmmResolveMarket, PmAmm};
use crate::constants::MARKET_AUTHORITY_SEED;
use crate::errors::PredictError;
use crate::outcome_rules::{settle_outcome, winning_side_for, WinningSide};
use crate::state::{market_authority_seeds, RoundOutcome, RoundSeries, RoundWindow};
use crate::window_math::capture_deadline;

#[derive(Accounts)]
pub struct ResolveRound<'info> {
    pub series: Box<Account<'info, RoundSeries>>,
    #[account(
        mut,
        has_one = series @ PredictError::WrongSeries,
        has_one = amm_market @ PredictError::WrongAmmMarket,
    )]
    pub round: Box<Account<'info, RoundWindow>>,
    /// The AMM market authority; signs `resolve_market` through `invoke_signed`.
    #[account(seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump = series.authority_bump)]
    pub market_authority: SystemAccount<'info>,
    /// CHECK: equal to `round.amm_market` (has_one); the AMM checks its own constraints.
    #[account(mut)]
    pub amm_market: UncheckedAccount<'info>,
    pub amm_program: Program<'info, PmAmm>,
}

/// Permissionless: decide the outcome from the round's observations and resolve the
/// AMM market by CPI with the series PDA as signer.
///
/// Example: `resolve_round()` by anyone after `end_ts`; see `predict_client::resolve_round_ix`.
pub fn handle_resolve_round(ctx: Context<ResolveRound>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let outcome = decide_outcome(
        &ctx.accounts.round,
        ctx.accounts.series.void_grace_secs,
        now,
    )?;
    let side = winning_side_for(outcome)?;
    ctx.accounts.resolve_on_amm(side)?;
    let round = &mut ctx.accounts.round;
    round.outcome = outcome;
    round.resolved_at = now;
    msg!(
        "round start_ts={} outcome={:?} amm_side={:?}",
        round.start_ts,
        outcome,
        side
    );
    Ok(())
}

/// Outcome of an unsettled round at `now`.
fn decide_outcome(round: &RoundWindow, void_grace_secs: u32, now: i64) -> Result<RoundOutcome> {
    ensure(
        round.outcome == RoundOutcome::Pending,
        PredictError::RoundAlreadySettled,
        || format!("outcome={:?}, expected Pending", round.outcome),
    )?;
    let deadline = capture_deadline(round.end_ts, void_grace_secs)?;
    let open = round.open.as_ref().map(|capture| &capture.price);
    let close = round.close.as_ref().map(|capture| &capture.price);
    settle_outcome(open, close, now, round.end_ts, deadline)
}

impl<'info> ResolveRound<'info> {
    fn resolve_on_amm(&self, side: WinningSide) -> Result<()> {
        let series_key = self.series.key();
        let bump = [self.series.authority_bump];
        let seeds = market_authority_seeds(&series_key, &bump);
        let accounts = AmmResolveMarket {
            signer: self.market_authority.to_account_info(),
            market: self.amm_market.to_account_info(),
        };
        resolve_amm_market(accounts, &[&seeds], side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{test_round, CapturedObservation};
    use mintbeam_feeds::ObservedPrice;

    fn capture(price: i64) -> CapturedObservation {
        let price = ObservedPrice {
            price,
            conf: 0,
            expo: -8,
            publish_time: 1,
            prev_publish_time: 0,
        };
        CapturedObservation {
            observation: Pubkey::new_unique(),
            price,
        }
    }

    fn round(open: Option<i64>, close: Option<i64>, outcome: RoundOutcome) -> RoundWindow {
        test_round(open.map(capture), close.map(capture), outcome)
    }

    #[test]
    fn decides_down_from_both_observations() {
        let result = decide_outcome(&round(Some(10), Some(9), RoundOutcome::Pending), 120, 900);
        assert_eq!(result.unwrap(), RoundOutcome::Down);
    }

    #[test]
    fn decides_void_after_the_deadline_without_a_close() {
        let result = decide_outcome(&round(Some(10), None, RoundOutcome::Pending), 120, 1_021);
        assert_eq!(result.unwrap(), RoundOutcome::Void);
    }

    #[test]
    fn refuses_to_decide_twice() {
        let result = decide_outcome(&round(Some(10), Some(11), RoundOutcome::Up), 120, 1_000);
        assert_eq!(
            result.unwrap_err(),
            PredictError::RoundAlreadySettled.into()
        );
    }
}
