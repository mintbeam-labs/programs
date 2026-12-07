//! SPL Token, associated token accounts, system transfers and the compute budget:
//! the plumbing around our programs and the AMM.

use anchor_lang::prelude::Pubkey;
use solana_compute_budget_interface::ComputeBudgetInstruction;
use solana_instruction::Instruction;
use spl_associated_token_account_interface::address::get_associated_token_address;
use spl_associated_token_account_interface::instruction::create_associated_token_account_idempotent;

use super::TOKEN_PROGRAM;

/// Bytes of an SPL Token mint account (`spl_token::state::Mint::LEN`).
pub const MINT_ACCOUNT_LEN: usize = 82;
/// Bytes of an SPL Token account (`spl_token::state::Account::LEN`).
pub const TOKEN_ACCOUNT_LEN: usize = 165;
/// The collateral is a test USDC: 6 decimals like Circle's.
pub const COLLATERAL_DECIMALS: u8 = 6;

/// Associated token account of `owner` for `mint` (owner may be a PDA).
///
/// Example: `token_account_address(&market_authority, &mint)`.
pub fn token_account_address(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    get_associated_token_address(owner, mint)
}

/// Create `owner`'s associated token account if it does not exist; a no-op otherwise.
///
/// Example: `create_token_account_ix(&payer, &AMM_PROTOCOL_DAO, &mint)`.
pub fn create_token_account_ix(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey) -> Instruction {
    create_associated_token_account_idempotent(payer, owner, mint, &TOKEN_PROGRAM)
}

/// System account creation plus `InitializeMint2`, with no freeze authority.
///
/// Example: `create_mint_ixs(&payer, &mint.pubkey(), &payer, rent)`.
pub fn create_mint_ixs(
    payer: &Pubkey,
    mint: &Pubkey,
    mint_authority: &Pubkey,
    lamports: u64,
) -> [Instruction; 2] {
    let create = solana_system_interface::instruction::create_account(
        payer,
        mint,
        lamports,
        MINT_ACCOUNT_LEN as u64,
        &TOKEN_PROGRAM,
    );
    let init = spl_token_interface::instruction::initialize_mint2(
        &TOKEN_PROGRAM,
        mint,
        mint_authority,
        None,
        COLLATERAL_DECIMALS,
    )
    .expect("the legacy token program id is valid");
    [create, init]
}

/// Mint `amount` base units into `destination`, signed by the mint authority.
///
/// Example: `mint_to_ix(&mint, &keeper_usdc, &keeper, 1_000 * 1_000_000)`.
pub fn mint_to_ix(
    mint: &Pubkey,
    destination: &Pubkey,
    authority: &Pubkey,
    amount: u64,
) -> Instruction {
    spl_token_interface::instruction::mint_to(
        &TOKEN_PROGRAM,
        mint,
        destination,
        authority,
        &[],
        amount,
    )
    .expect("the legacy token program id is valid")
}

/// Plain SOL transfer.
///
/// Example: `transfer_ix(&keeper, &market_authority, 30_000_000)`.
pub fn transfer_ix(from: &Pubkey, to: &Pubkey, lamports: u64) -> Instruction {
    solana_system_interface::instruction::transfer(from, to, lamports)
}

/// Compute-unit limit for the whole transaction.
///
/// Example: `compute_limit_ix(800_000)` before `open_round` + the first deposit.
pub fn compute_limit_ix(units: u32) -> Instruction {
    ComputeBudgetInstruction::set_compute_unit_limit(units)
}

/// Token amount of an SPL Token account's data (bytes 64..72), `None` if too short.
///
/// Example: `token_amount(&account.data) == Some(100_000_000)`.
pub fn token_amount(data: &[u8]) -> Option<u64> {
    let bytes: [u8; 8] = data.get(64..72)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_amount_reads_bytes_64_to_72() {
        let mut data = vec![0u8; TOKEN_ACCOUNT_LEN];
        data[64..72].copy_from_slice(&42u64.to_le_bytes());
        assert_eq!(token_amount(&data), Some(42));
        assert_eq!(token_amount(&data[..70]), None);
    }

    #[test]
    fn a_new_mint_is_created_for_the_token_program() {
        let (payer, mint) = (Pubkey::new_unique(), Pubkey::new_unique());
        let [create, init] = create_mint_ixs(&payer, &mint, &payer, 1);
        assert_eq!(create.accounts[1].pubkey, mint);
        assert_eq!(init.program_id, TOKEN_PROGRAM);
    }
}
