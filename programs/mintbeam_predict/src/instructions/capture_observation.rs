use anchor_lang::prelude::*;
use mintbeam_feeds::guard::ensure;
use mintbeam_feeds::program::MintbeamFeeds;
use mintbeam_feeds::{FeedConfig, ObservedPrice};

use crate::constants::MARKET_AUTHORITY_SEED;
use crate::errors::PredictError;
use crate::state::{
    market_authority_seeds, CapturedObservation, RoundBoundary, RoundOutcome, RoundSeries,
    RoundWindow,
};
use crate::window_math::{capture_deadline, check_capture_open};

#[derive(Accounts)]
pub struct CaptureObservation<'info> {
    /// Anyone; pays the observation's rent the first time a boundary is recorded.
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(has_one = feed @ PredictError::WrongFeed)]
    pub series: Box<Account<'info, RoundSeries>>,
    #[account(mut, has_one = series @ PredictError::WrongSeries)]
    pub round: Box<Account<'info, RoundWindow>>,
    /// Signs `record_observation` as the observation's close authority, so only this
    /// series' `close_round` can later close what it recorded.
    #[account(seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump = series.authority_bump)]
    pub market_authority: SystemAccount<'info>,
    pub feed: Box<Account<'info, FeedConfig>>,
    /// CHECK: validated by `mintbeam_feeds` (owner, layout, feed id, boundary rule).
    pub price_source: UncheckedAccount<'info>,
    /// CHECK: PDA `["observation", feed, boundary_ts]`, verified and created by `mintbeam_feeds`.
    #[account(mut)]
    pub observation: UncheckedAccount<'info>,
    pub feeds_program: Program<'info, MintbeamFeeds>,
    pub system_program: Program<'info, System>,
}

/// Record the boundary's observation in `mintbeam_feeds` by CPI and copy it into the round.
///
/// Example: `capture_observation(RoundBoundary::Close)` once `now >= end_ts`; see `predict_client::capture_ix`.
pub fn handle_capture_observation(
    ctx: Context<CaptureObservation>,
    boundary: RoundBoundary,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    check_capture_allowed(
        &ctx.accounts.round,
        boundary,
        ctx.accounts.series.void_grace_secs,
        now,
    )?;
    let boundary_ts = ctx.accounts.round.boundary_ts(boundary);
    let price = ctx.accounts.record_in_feeds(boundary_ts)?;
    let capture = CapturedObservation {
        observation: ctx.accounts.observation.key(),
        price,
    };
    ctx.accounts.round.store_capture(boundary, capture);
    Ok(())
}

/// A boundary is captured once, before the deadline, on an unsettled round.
fn check_capture_allowed(
    round: &RoundWindow,
    boundary: RoundBoundary,
    void_grace_secs: u32,
    now: i64,
) -> Result<()> {
    ensure(
        round.outcome == RoundOutcome::Pending,
        PredictError::RoundAlreadySettled,
        || format!("outcome={:?}, expected Pending", round.outcome),
    )?;
    ensure(
        round.captured(boundary).is_none(),
        PredictError::ObservationAlreadyCaptured,
        || format!("boundary={boundary:?} already holds an observation, expected an empty slot"),
    )?;
    check_capture_open(now, capture_deadline(round.end_ts, void_grace_secs)?)
}

impl<'info> CaptureObservation<'info> {
    fn record_in_feeds(&self, boundary_ts: i64) -> Result<ObservedPrice> {
        let series_key = self.series.key();
        let bump = [self.series.authority_bump];
        let seeds = market_authority_seeds(&series_key, &bump);
        let accounts = mintbeam_feeds::cpi::accounts::RecordObservation {
            payer: self.payer.to_account_info(),
            close_authority: self.market_authority.to_account_info(),
            feed: self.feed.to_account_info(),
            price_source: self.price_source.to_account_info(),
            observation: self.observation.to_account_info(),
            system_program: self.system_program.to_account_info(),
        };
        let signer: &[&[&[u8]]] = &[&seeds];
        let ctx = CpiContext::new_with_signer(mintbeam_feeds::ID, accounts, signer);
        Ok(mintbeam_feeds::cpi::record_observation(ctx, boundary_ts)?.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_round;

    fn round(outcome: RoundOutcome) -> RoundWindow {
        test_round(None, None, outcome)
    }

    fn some_capture() -> CapturedObservation {
        let price = ObservedPrice {
            price: 1,
            conf: 0,
            expo: 0,
            publish_time: 600,
            prev_publish_time: 599,
        };
        CapturedObservation {
            observation: Pubkey::new_unique(),
            price,
        }
    }

    #[test]
    fn allows_a_first_capture_before_the_deadline() {
        assert!(check_capture_allowed(
            &round(RoundOutcome::Pending),
            RoundBoundary::Open,
            120,
            600
        )
        .is_ok());
    }

    #[test]
    fn refuses_a_second_capture_of_the_same_boundary() {
        let mut captured = round(RoundOutcome::Pending);
        captured.store_capture(RoundBoundary::Open, some_capture());
        let result = check_capture_allowed(&captured, RoundBoundary::Open, 120, 601);
        assert_eq!(
            result.unwrap_err(),
            PredictError::ObservationAlreadyCaptured.into()
        );
    }

    #[test]
    fn refuses_after_the_deadline_and_on_settled_rounds() {
        let late = check_capture_allowed(
            &round(RoundOutcome::Pending),
            RoundBoundary::Close,
            120,
            1_021,
        );
        assert_eq!(
            late.unwrap_err(),
            PredictError::CaptureDeadlinePassed.into()
        );
        let settled =
            check_capture_allowed(&round(RoundOutcome::Void), RoundBoundary::Close, 120, 950);
        assert_eq!(
            settled.unwrap_err(),
            PredictError::RoundAlreadySettled.into()
        );
    }
}
