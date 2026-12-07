use crate::{
    errors::FeedsError,
    guard::ensure,
    pool_source::{DexFeedConfig, PoolLayout},
    state::FeedConfig,
};
use anchor_lang::prelude::*;

#[derive(Accounts)]
pub struct RepointDexFeed<'info> {
    pub authority: Signer<'info>,
    #[account(mut, has_one = authority)]
    pub feed: Account<'info, FeedConfig>,
    /// CHECK: validated by the selected decoder, including mint pair and vaults.
    pub pool: UncheckedAccount<'info>,
    /// CHECK: pinned to the original asset; token interface validates mint.
    #[account(address = feed.asset_mint)]
    pub token_mint: UncheckedAccount<'info>,
    /// CHECK: pinned to the original paired asset in the handler.
    pub paired_mint: UncheckedAccount<'info>,
    pub major_feed: Account<'info, FeedConfig>,
}

/// Authority-only migration: preserve pair, major, floor and limits, revalidate all new references.
/// Example: `repoint_dex_feed(ctx, PoolLayout::PumpSwap)`.
pub fn handle_repoint_dex_feed(ctx: Context<RepointDexFeed>, layout: PoolLayout) -> Result<()> {
    let old: DexFeedConfig = *crate::dex_read::dex_config(&ctx.accounts.feed)?;
    ctx.accounts.check_preserved_pair(&old)?;
    let new: DexFeedConfig = super::validated_config(
        layout,
        old.min_paired_reserve,
        &ctx.accounts.pool,
        &ctx.accounts.token_mint,
        &ctx.accounts.paired_mint,
        &ctx.accounts.major_feed.to_account_info(),
        ctx.remaining_accounts,
    )?;
    ctx.accounts.feed.dex = Some(new);
    Ok(())
}

impl RepointDexFeed<'_> {
    fn check_preserved_pair(&self, old: &DexFeedConfig) -> Result<()> {
        ensure(
            old.paired_mint == self.paired_mint.key() && old.major_feed == self.major_feed.key(),
            FeedsError::WrongMajorAsset,
            || {
                format!(
                    "paired={} major={}, expected {} / {}",
                    self.paired_mint.key(),
                    self.major_feed.key(),
                    old.paired_mint,
                    old.major_feed
                )
            },
        )
    }
}
