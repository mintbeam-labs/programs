use anchor_lang::prelude::*;

use crate::errors::FeedsError;
use crate::state::{ObservedPrice, PriceObservation};

#[derive(Accounts)]
pub struct CloseObservation<'info> {
    /// The signer stored as `close_authority` when the price was first recorded.
    pub close_authority: Signer<'info>,
    #[account(
        mut,
        close = rent_payer,
        has_one = close_authority @ FeedsError::NotCloseAuthority,
        has_one = rent_payer @ FeedsError::WrongRentPayer,
    )]
    pub observation: Account<'info, PriceObservation>,
    /// CHECK: equal to `observation.rent_payer` (has_one); it only receives lamports.
    #[account(mut)]
    pub rent_payer: UncheckedAccount<'info>,
}

/// Logged before an observation is closed, so its history can be rebuilt off-chain.
#[event]
pub struct ObservationClosed {
    pub observation: Pubkey,
    pub feed: Pubkey,
    pub boundary_ts: i64,
    pub price: ObservedPrice,
    pub recorded_at: i64,
    pub rent_payer: Pubkey,
    pub lamports_returned: u64,
}

/// Close an observation and return its rent to whoever paid it. Feeds sets no time
/// rule: the close authority knows when no reader needs the account any more.
///
/// Example: `mintbeam_feeds::cpi::close_observation(ctx)` signed by the series PDA
/// from `mintbeam_predict::close_round`.
pub fn handle_close_observation(ctx: Context<CloseObservation>) -> Result<()> {
    let observation = &ctx.accounts.observation;
    emit!(ObservationClosed {
        observation: observation.key(),
        feed: observation.feed,
        boundary_ts: observation.boundary_ts,
        price: observation.price,
        recorded_at: observation.recorded_at,
        rent_payer: observation.rent_payer,
        lamports_returned: observation.to_account_info().lamports(),
    });
    Ok(())
}
