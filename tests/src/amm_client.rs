//! Direct calls to the third-party pm-AMM. The LP and trader builders are shared with
//! the keeper (re-exported here); the attacker's direct resolve exists only in tests.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mintbeam_predict::pm_amm;
use mintbeam_predict::pm_amm::client::{accounts as amm_accounts, args as amm_args};
use mintbeam_predict::pm_amm::types::Side;

pub use mintbeam_keeper::instructions::amm::*;

/// `resolve_market` signed by `signer` directly, bypassing Mintbeam.
pub fn direct_resolve_ix(signer: &Pubkey, market: &Pubkey, side: Side) -> Instruction {
    let metas = amm_accounts::ResolveMarket {
        signer: *signer,
        market: *market,
    };
    let data = amm_args::ResolveMarket { winning_side: side }.data();
    Instruction::new_with_bytes(pm_amm::ID, &data, metas.to_account_metas(None))
}
