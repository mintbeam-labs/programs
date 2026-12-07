use anchor_lang::prelude::*;

use crate::constants::OBSERVATION_SEED;
use crate::price_source::load_quote;
use crate::quote_rules::validate_for_boundary;
use crate::state::{FeedConfig, ObservedPrice, PriceObservation};

#[derive(Accounts)]
#[instruction(boundary_ts: i64)]
pub struct RecordObservation<'info> {
    /// Pays the rent on first recording and gets it back when the observation closes.
    #[account(mut)]
    pub payer: Signer<'info>,
    /// Stored on first recording as the only signer that may close the observation.
    /// Ignored when the observation already exists.
    pub close_authority: Signer<'info>,
    pub feed: Account<'info, FeedConfig>,
    /// CHECK: validated by the decoder that the feed's source kind selects; read only
    /// when the observation does not exist yet.
    pub price_source: UncheckedAccount<'info>,
    // init_if_needed is safe here: the PDA is bound to (feed, boundary) and the
    // handler never overwrites a recorded observation.
    #[account(
        init_if_needed,
        payer = payer,
        space = 8 + PriceObservation::INIT_SPACE,
        seeds = [OBSERVATION_SEED, feed.key().as_ref(), &boundary_ts.to_le_bytes()],
        bump,
    )]
    pub observation: Account<'info, PriceObservation>,
    pub system_program: Program<'info, System>,
}

/// The observation for `boundary_ts`: stored on first valid call, returned afterwards.
/// The return value is set as return data for CPI callers.
///
/// Example: `mintbeam_feeds::cpi::record_observation(ctx, round.start_ts)?.get()` from `mintbeam_predict`.
pub fn handle_record_observation(
    ctx: Context<RecordObservation>,
    boundary_ts: i64,
) -> Result<ObservedPrice> {
    check_boundary_source(ctx.accounts.feed.source.kind)?;
    if ctx.accounts.observation.is_recorded() {
        return Ok(ctx.accounts.observation.price);
    }
    let feed = &ctx.accounts.feed;
    let quote = load_quote(&feed.source, &ctx.accounts.price_source)?;
    let now = Clock::get()?.unix_timestamp;
    validate_for_boundary(&quote.observed, &feed.limits, boundary_ts, now)?;
    let bump = ctx.bumps.observation;
    ctx.accounts.store(boundary_ts, quote.observed, now, bump);
    Ok(quote.observed)
}

fn check_boundary_source(kind: crate::PriceSourceKind) -> Result<()> {
    crate::guard::ensure(
        kind != crate::PriceSourceKind::DexPoolSpot,
        crate::errors::FeedsError::DexObservationDisabled,
        || format!("source={kind:?}, expected manipulation-resistant boundary oracle"),
    )
}

impl<'info> RecordObservation<'info> {
    fn store(&mut self, boundary_ts: i64, price: ObservedPrice, now: i64, bump: u8) {
        let observation = &mut self.observation;
        observation.feed = self.feed.key();
        observation.boundary_ts = boundary_ts;
        observation.price = price;
        observation.recorded_at = now;
        observation.bump = bump;
        observation.rent_payer = self.payer.key();
        observation.close_authority = self.close_authority.key();
    }
}
