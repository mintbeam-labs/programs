//! Direct calls to the third-party pm-AMM, as an LP, a trader or an attacker would
//! make them. Built with the client that `declare_program!` generated from its IDL.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mintbeam_predict::pm_amm;
use mintbeam_predict::pm_amm::client::{accounts as amm_accounts, args as amm_args};
use mintbeam_predict::pm_amm::types::{Side, SwapDirection};

use crate::predict_client::AmmMarketAddresses;

const TOKEN_PROGRAM: Pubkey = anchor_lang::pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");

/// LP position PDA `["lp", market, owner]`.
pub fn lp_position_address(market: &Pubkey, owner: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"lp", market.as_ref(), owner.as_ref()], &pm_amm::ID).0
}

pub fn deposit_liquidity_ix(
    lp: &Pubkey,
    amm: &AmmMarketAddresses,
    mint: &Pubkey,
    lp_collateral: &Pubkey,
    amount: u64,
) -> Instruction {
    let accounts = amm_accounts::DepositLiquidity {
        signer: *lp,
        market: amm.market,
        collateral_mint: *mint,
        vault: amm.vault,
        user_collateral: *lp_collateral,
        lp_position: lp_position_address(&amm.market, lp),
        system_program: system_program::ID,
        token_program: TOKEN_PROGRAM,
    };
    let data = amm_args::DepositLiquidity { amount }.data();
    Instruction::new_with_bytes(pm_amm::ID, &data, accounts.to_account_metas(None))
}

/// A trader's three token accounts plus the two fee accounts the AMM requires.
pub struct TraderAccounts {
    pub trader: Pubkey,
    pub collateral: Pubkey,
    pub yes: Pubkey,
    pub no: Pubkey,
    pub dao_fee: Pubkey,
    pub creator_fee: Pubkey,
}

pub fn buy_yes_ix(
    accounts: &TraderAccounts,
    amm: &AmmMarketAddresses,
    mint: &Pubkey,
    usdc_in: u64,
) -> Instruction {
    let data = amm_args::Swap {
        direction: SwapDirection::UsdcToYes,
        amount_in: usdc_in,
        min_output: 1,
    }
    .data();
    let metas = swap_accounts(accounts, amm, mint).to_account_metas(None);
    Instruction::new_with_bytes(pm_amm::ID, &data, metas)
}

/// Swap accounts; `creator_usdc` must belong to the market authority (our PDA).
fn swap_accounts(
    accounts: &TraderAccounts,
    amm: &AmmMarketAddresses,
    mint: &Pubkey,
) -> amm_accounts::Swap {
    amm_accounts::Swap {
        signer: accounts.trader,
        market: amm.market,
        collateral_mint: *mint,
        yes_mint: amm.yes_mint,
        no_mint: amm.no_mint,
        vault: amm.vault,
        user_collateral: accounts.collateral,
        user_yes: accounts.yes,
        user_no: accounts.no,
        dao_usdc: accounts.dao_fee,
        creator_usdc: Some(accounts.creator_fee),
        token_program: TOKEN_PROGRAM,
    }
}

pub fn claim_winnings_ix(
    accounts: &TraderAccounts,
    amm: &AmmMarketAddresses,
    mint: &Pubkey,
    amount: u64,
) -> Instruction {
    let metas = amm_accounts::ClaimWinnings {
        signer: accounts.trader,
        market: amm.market,
        collateral_mint: *mint,
        yes_mint: amm.yes_mint,
        no_mint: amm.no_mint,
        vault: amm.vault,
        user_yes: accounts.yes,
        user_no: accounts.no,
        user_collateral: accounts.collateral,
        token_program: TOKEN_PROGRAM,
    };
    let data = amm_args::ClaimWinnings { amount }.data();
    Instruction::new_with_bytes(pm_amm::ID, &data, metas.to_account_metas(None))
}

/// `resolve_market` signed by `signer` directly, bypassing Mintbeam.
pub fn direct_resolve_ix(signer: &Pubkey, market: &Pubkey, side: Side) -> Instruction {
    let metas = amm_accounts::ResolveMarket {
        signer: *signer,
        market: *market,
    };
    let data = amm_args::ResolveMarket { winning_side: side }.data();
    Instruction::new_with_bytes(pm_amm::ID, &data, metas.to_account_metas(None))
}
