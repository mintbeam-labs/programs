use anchor_lang::prelude::*;

use crate::price_source::load_quote;
use crate::quote_rules::validate_for_read;
use crate::state::{FeedConfig, ObservedPrice};

#[derive(Accounts)]
pub struct ReadPrice<'info> {
    pub feed: Account<'info, FeedConfig>,
    /// CHECK: owner, layout and feed id are validated by the decoder that the feed's
    /// source kind selects (`price_source::load_quote`).
    pub price_source: UncheckedAccount<'info>,
}

/// Current validated price; Anchor sets it as return data for CPI callers.
///
/// Example: `mintbeam_feeds::cpi::read_price(ctx)?.get()` from a caller; clients use `feeds_client::read_price_ix`.
pub fn handle_read_price(ctx: Context<ReadPrice>) -> Result<ObservedPrice> {
    let feed = &ctx.accounts.feed;
    if feed.source.kind == crate::state::PriceSourceKind::DexPoolSpot {
        return crate::dex_read::read_dex_price(
            feed,
            &ctx.accounts.price_source,
            ctx.remaining_accounts,
            Clock::get()?.unix_timestamp,
        );
    }
    let quote = load_quote(&feed.source, &ctx.accounts.price_source)?;
    validate_for_read(&quote.observed, &feed.limits, Clock::get()?.unix_timestamp)?;
    Ok(quote.observed)
}
