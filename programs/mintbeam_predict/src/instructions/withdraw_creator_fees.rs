use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};
use mintbeam_feeds::guard::ensure;

use crate::constants::MARKET_AUTHORITY_SEED;
use crate::errors::PredictError;
use crate::events::CreatorFeesWithdrawn;
use crate::state::{market_authority_seeds, RoundSeries};

/// The pm-AMM's `swap` pays the market creator's half of the fee straight into a
/// collateral account owned by `market.authority` (our series PDA); the AMM keeps no
/// claimable balance (`swap.rs`, commit d5b407b). So withdrawing is a plain token
/// transfer signed by the PDA; no AMM instruction is involved.
#[derive(Accounts)]
pub struct WithdrawCreatorFees<'info> {
    pub admin: Signer<'info>,
    #[account(
        has_one = admin @ PredictError::NotSeriesAdmin,
        has_one = fee_destination @ PredictError::WrongFeeDestination,
    )]
    pub series: Box<Account<'info, RoundSeries>>,
    #[account(seeds = [MARKET_AUTHORITY_SEED, series.key().as_ref()], bump = series.authority_bump)]
    pub market_authority: SystemAccount<'info>,
    /// Any collateral account of the PDA; swappers name it as `creator_usdc`.
    #[account(
        mut,
        constraint = fee_account.owner == market_authority.key() @ PredictError::NotAuthorityFeeAccount,
        constraint = fee_account.mint == series.collateral_mint @ PredictError::NotAuthorityFeeAccount,
    )]
    pub fee_account: Box<Account<'info, TokenAccount>>,
    /// Fixed on the series at creation (has_one).
    #[account(mut)]
    pub fee_destination: Box<Account<'info, TokenAccount>>,
    pub token_program: Program<'info, Token>,
}

/// Admin-only: move the whole balance of a market-authority fee account to the
/// series' fixed destination.
///
/// Example: `withdraw_creator_fees()` signed by `series.admin`; see `predict_client::withdraw_creator_fees_ix`.
pub fn handle_withdraw_creator_fees(ctx: Context<WithdrawCreatorFees>) -> Result<()> {
    let amount = ctx.accounts.fee_account.amount;
    ensure(amount > 0, PredictError::NothingToWithdraw, || {
        format!(
            "fee_account={} amount=0, expected a positive balance",
            ctx.accounts.fee_account.key()
        )
    })?;
    ctx.accounts.transfer_to_destination(amount)?;
    emit!(CreatorFeesWithdrawn {
        series: ctx.accounts.series.key(),
        fee_account: ctx.accounts.fee_account.key(),
        fee_destination: ctx.accounts.fee_destination.key(),
        amount,
    });
    Ok(())
}

impl<'info> WithdrawCreatorFees<'info> {
    fn transfer_to_destination(&self, amount: u64) -> Result<()> {
        let series_key = self.series.key();
        let bump = [self.series.authority_bump];
        let seeds = market_authority_seeds(&series_key, &bump);
        let accounts = Transfer {
            from: self.fee_account.to_account_info(),
            to: self.fee_destination.to_account_info(),
            authority: self.market_authority.to_account_info(),
        };
        let signer: &[&[&[u8]]] = &[&seeds];
        let ctx = CpiContext::new_with_signer(self.token_program.key(), accounts, signer);
        token::transfer(ctx, amount)
    }
}
