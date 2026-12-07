use anchor_lang::prelude::*;
use mintbeam_feeds::guard::ensure;
use mintbeam_feeds::program::MintbeamFeeds;
use mintbeam_feeds::PriceObservation;

use crate::constants::MARKET_AUTHORITY_SEED;
use crate::errors::PredictError;
use crate::events::RoundClosed;
use crate::state::{market_authority_seeds, RoundBoundary, RoundSeries, RoundWindow};
use crate::window_math::check_round_closable;

#[derive(Accounts)]
pub struct CloseRound<'info> {
    pub series: Box<Account<'info, RoundSeries>>,
    #[account(
        mut,
        close = rent_payer,
        has_one = series @ PredictError::WrongSeries,
        has_one = rent_payer @ PredictError::WrongRentPayer,
    )]
    pub round: Box<Account<'info, RoundWindow>>,
    /// CHECK: equal to `round.rent_payer` (has_one); it only receives lamports.
    #[account(mut)]
    pub rent_payer: UncheckedAccount<'info>,
    /// Close authority of the observations this series recorded; signs by seeds.
    #[account(seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump = series.authority_bump)]
    pub market_authority: SystemAccount<'info>,
    /// CHECK: must be `round.open.observation` when the open was captured (handler).
    #[account(mut)]
    pub open_observation: Option<UncheckedAccount<'info>>,
    /// CHECK: the open observation's rent payer; `mintbeam_feeds` checks it.
    #[account(mut)]
    pub open_observation_payer: Option<UncheckedAccount<'info>>,
    /// CHECK: must be `round.close.observation` when the close was captured (handler).
    #[account(mut)]
    pub close_observation: Option<UncheckedAccount<'info>>,
    /// CHECK: the close observation's rent payer; `mintbeam_feeds` checks it.
    #[account(mut)]
    pub close_observation_payer: Option<UncheckedAccount<'info>>,
    pub feeds_program: Program<'info, MintbeamFeeds>,
}

/// Permissionless: once the round is resolved and the series retention has passed,
/// log its final facts, close the observations this series recorded (rent back to
/// their payers) and close the round (rent back to the keeper that opened it).
///
/// Example: `close_round()` at `resolved_at + retention_secs`; see `predict_client::close_round_ix`.
pub fn handle_close_round(ctx: Context<CloseRound>) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let round = &ctx.accounts.round;
    check_round_closable(
        round.outcome,
        round.resolved_at,
        ctx.accounts.series.retention_secs,
        now,
    )?;
    emit!(ctx.accounts.final_facts(now));
    ctx.accounts.release_observation(RoundBoundary::Open)?;
    ctx.accounts.release_observation(RoundBoundary::Close)?;
    Ok(())
}

/// Rent payer of an observation account that `authority` may close, or `None` when the
/// account is already gone or was recorded by someone else (then it stays open).
///
/// Example: `observation_closable_by(info.owner, &info.try_borrow_data()?, &pda)`.
pub fn observation_closable_by(owner: &Pubkey, data: &[u8], authority: &Pubkey) -> Option<Pubkey> {
    if owner != &mintbeam_feeds::ID {
        return None;
    }
    let observation = PriceObservation::try_deserialize(&mut &data[..]).ok()?;
    (observation.close_authority == *authority).then_some(observation.rent_payer)
}

impl<'info> CloseRound<'info> {
    fn final_facts(&self, now: i64) -> RoundClosed {
        let round = &self.round;
        RoundClosed {
            series: round.series,
            round: round.key(),
            feed: round.feed,
            start_ts: round.start_ts,
            end_ts: round.end_ts,
            amm_market: round.amm_market,
            amm_market_id: round.amm_market_id,
            open: round.open,
            close: round.close,
            outcome: round.outcome,
            resolved_at: round.resolved_at,
            closed_at: now,
            rent_payer: round.rent_payer,
            rent_returned: round.to_account_info().lamports(),
        }
    }

    /// Close the boundary's observation if the round captured one and this series
    /// recorded it. The series rule `retention >= window + grace` means neither
    /// neighbour round can still capture it.
    fn release_observation(&self, boundary: RoundBoundary) -> Result<()> {
        let Some(captured) = self.round.captured(boundary) else {
            return Ok(());
        };
        let (observation, payer) = self.observation_accounts(boundary);
        let observation = observation.ok_or_else(|| missing_account(boundary, "observation"))?;
        check_same_observation(boundary, observation.key(), captured.observation)?;
        let data = observation.try_borrow_data()?.to_vec();
        let authority = self.market_authority.key();
        if observation_closable_by(observation.owner, &data, &authority).is_none() {
            return Ok(());
        }
        let payer = payer.ok_or_else(|| missing_account(boundary, "observation rent payer"))?;
        self.close_in_feeds(observation, payer)
    }

    fn observation_accounts(
        &self,
        boundary: RoundBoundary,
    ) -> (Option<AccountInfo<'info>>, Option<AccountInfo<'info>>) {
        let pair = match boundary {
            RoundBoundary::Open => (&self.open_observation, &self.open_observation_payer),
            RoundBoundary::Close => (&self.close_observation, &self.close_observation_payer),
        };
        (
            pair.0.as_ref().map(|a| a.to_account_info()),
            pair.1.as_ref().map(|a| a.to_account_info()),
        )
    }

    fn close_in_feeds(
        &self,
        observation: AccountInfo<'info>,
        payer: AccountInfo<'info>,
    ) -> Result<()> {
        let series_key = self.series.key();
        let bump = [self.series.authority_bump];
        let seeds = market_authority_seeds(&series_key, &bump);
        let accounts = mintbeam_feeds::cpi::accounts::CloseObservation {
            close_authority: self.market_authority.to_account_info(),
            observation,
            rent_payer: payer,
        };
        let signer: &[&[&[u8]]] = &[&seeds];
        let ctx = CpiContext::new_with_signer(mintbeam_feeds::ID, accounts, signer);
        mintbeam_feeds::cpi::close_observation(ctx)
    }
}

fn check_same_observation(boundary: RoundBoundary, passed: Pubkey, captured: Pubkey) -> Result<()> {
    ensure(passed == captured, PredictError::WrongObservation, || {
        format!("{boundary:?}: got {passed}, expected the captured {captured}")
    })
}

fn missing_account(boundary: RoundBoundary, what: &str) -> Error {
    msg!(
        "{}: {boundary:?} was captured, expected its {what} account",
        PredictError::MissingObservation
    );
    error!(PredictError::MissingObservation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mintbeam_feeds::ObservedPrice;

    fn observation_bytes(close_authority: Pubkey, rent_payer: Pubkey) -> Vec<u8> {
        let price = ObservedPrice {
            price: 1,
            conf: 0,
            expo: 0,
            publish_time: 600,
            prev_publish_time: 599,
        };
        let observation = PriceObservation {
            feed: Pubkey::new_unique(),
            boundary_ts: 600,
            price,
            recorded_at: 601,
            bump: 255,
            rent_payer,
            close_authority,
        };
        let mut data = Vec::new();
        observation.try_serialize(&mut data).unwrap();
        data
    }

    #[test]
    fn an_observation_this_series_recorded_is_closable_and_names_its_payer() {
        let (pda, payer) = (Pubkey::new_unique(), Pubkey::new_unique());
        let data = observation_bytes(pda, payer);
        assert_eq!(
            observation_closable_by(&mintbeam_feeds::ID, &data, &pda),
            Some(payer)
        );
    }

    #[test]
    fn an_observation_of_another_closer_or_owner_or_a_closed_account_is_left_alone() {
        let pda = Pubkey::new_unique();
        let data = observation_bytes(Pubkey::new_unique(), Pubkey::new_unique());
        assert_eq!(
            observation_closable_by(&mintbeam_feeds::ID, &data, &pda),
            None
        );
        let ours = observation_bytes(pda, Pubkey::new_unique());
        assert_eq!(
            observation_closable_by(&Pubkey::default(), &ours, &pda),
            None
        );
        assert_eq!(
            observation_closable_by(&mintbeam_feeds::ID, &[], &pda),
            None
        );
    }
}
