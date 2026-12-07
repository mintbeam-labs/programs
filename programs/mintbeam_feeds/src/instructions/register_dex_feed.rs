use crate::pool_source::tokens::mint_decimals;
use crate::{
    constants::*,
    pool_source::{DexFeedConfig, PoolLayout},
    state::*,
};
use anchor_lang::prelude::*;

/// Only layout and floor are arguments; all identities and decimals come from accounts.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct DexRegistration {
    pub symbol: [u8; SYMBOL_LEN],
    pub layout: PoolLayout,
    pub limits: FeedLimits,
    pub min_paired_reserve: u64,
}

#[derive(Accounts)]
#[instruction(params: DexRegistration)]
pub struct RegisterDexFeed<'info> {
    pub authority: Signer<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init, payer = payer, space = 8 + FeedConfig::INIT_SPACE,
        seeds = [FEED_SEED, authority.key().as_ref(), params.symbol.as_ref()], bump)]
    pub feed: Account<'info, FeedConfig>,
    /// CHECK: DEX owner, discriminator, identity and pair validated by decoder.
    pub pool: UncheckedAccount<'info>,
    /// CHECK: mint owner, initialization and decimals validated by token interface.
    pub token_mint: UncheckedAccount<'info>,
    /// CHECK: mint owner, initialization and decimals validated by token interface.
    pub paired_mint: UncheckedAccount<'info>,
    pub major_feed: Account<'info, FeedConfig>,
    pub system_program: Program<'info, System>,
}

/// Register a DEX reference; remaining accounts are the DEX's vaults.
/// Example: `handle_register_dex_feed(ctx, params)?`.
pub fn handle_register_dex_feed(
    ctx: Context<RegisterDexFeed>,
    params: DexRegistration,
) -> Result<()> {
    super::check_symbol(&params.symbol)?;
    crate::quote_rules::check_feed_limits(&params.limits)?;
    let config: DexFeedConfig = validated_config(
        params.layout,
        params.min_paired_reserve,
        &ctx.accounts.pool,
        &ctx.accounts.token_mint,
        &ctx.accounts.paired_mint,
        &ctx.accounts.major_feed.to_account_info(),
        ctx.remaining_accounts,
    )?;
    ctx.accounts.store(params, config, ctx.bumps.feed);
    Ok(())
}

impl RegisterDexFeed<'_> {
    fn store(&mut self, params: DexRegistration, config: DexFeedConfig, bump: u8) {
        self.feed.authority = self.authority.key();
        self.feed.symbol = params.symbol;
        self.feed.source = PriceSource {
            kind: PriceSourceKind::DexPoolSpot,
            feed_id: [0; 32],
        };
        self.feed.limits = params.limits;
        self.feed.bump = bump;
        self.feed.asset_mint = self.token_mint.key();
        self.feed.dex = Some(config);
    }
}

/// Shared registration/re-point validation. Example: `validated_config(layout, floor, pool, token, paired, major, vaults)?`.
pub fn validated_config<'info>(
    layout: PoolLayout,
    floor: u64,
    pool: &AccountInfo,
    token: &AccountInfo<'info>,
    paired: &AccountInfo<'info>,
    major: &AccountInfo,
    vaults: &[AccountInfo],
) -> Result<DexFeedConfig> {
    crate::dex_read::checked_major(major, paired.key)?;
    let config: DexFeedConfig = config_from_accounts(layout, floor, pool, [token, paired], major)?;
    crate::dex_read::read_reserves(&config, token.key, pool, vaults)?;
    Ok(config)
}

fn config_from_accounts(
    layout: PoolLayout,
    floor: u64,
    pool: &AccountInfo,
    mints: [&AccountInfo; 2],
    major: &AccountInfo,
) -> Result<DexFeedConfig> {
    Ok(DexFeedConfig {
        pool: *pool.key,
        layout,
        paired_mint: *mints[1].key,
        token_decimals: mint_decimals(mints[0])?,
        paired_decimals: mint_decimals(mints[1])?,
        major_feed: *major.key,
        min_paired_reserve: floor,
    })
}
