//! The deployed Raydium CPMM program (`fixtures/programs/raydium_cpmm.so`) and the two
//! accounts its swap reads besides the pool, so a test can trade the real USELESS/WSOL
//! pool snapshot in the same transaction as a feed read. Dumped read-only from
//! mainnet-beta; origin and hashes are in `fixtures/README.md` and `fixtures/dex/README.md`.

use crate::dex_fixture::{dex_account, CPMM_MINT, CPMM_POOL, CPMM_VAULT_0, CPMM_VAULT_1};
use crate::env::TestEnv;
use crate::fixtures::fixture_program_path;
use anchor_lang::prelude::{pubkey, Pubkey};
use mintbeam_feeds::{asset_binding::WRAPPED_SOL, pool_source::raydium_cpmm::CPMM_ID};
use mintbeam_keeper::instructions::token::{
    create_token_account_ix, token_account_address, transfer_ix,
};
use mintbeam_keeper::instructions::TOKEN_PROGRAM;
use solana_instruction::{AccountMeta, Instruction};

/// The pool's `amm_config`: trade fee 2,500 ppm (0.25%), index 0.
pub const CPMM_CONFIG: Pubkey = pubkey!("D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2");
/// The pool's `observation_key`; every swap writes its oracle ring buffer.
pub const CPMM_OBSERVATION: Pubkey = pubkey!("4UdSz2kMddtX4woMmdgkWg75fdBP8FgYwqfkh4ri7mnD");
/// Anchor discriminator of `swap_base_input`: `sha256("global:swap_base_input")[..8]`.
pub const SWAP_BASE_INPUT: [u8; 8] = [143, 190, 90, 218, 196, 30, 51, 222];
/// Seed of the PDA that owns the pool vaults (`AUTH_SEED` in raydium-cp-swap).
const VAULT_AUTHORITY_SEED: &[u8] = b"vault_and_lp_mint_auth_seed";

/// One side of the USELESS/WSOL pool: the mint traded and the pool vault holding it.
#[derive(Clone, Copy, Debug)]
pub struct CpmmSide {
    pub mint: Pubkey,
    pub vault: Pubkey,
}

/// Vault 0 of the snapshot pool holds wrapped SOL.
pub const SOL_SIDE: CpmmSide = CpmmSide {
    mint: WRAPPED_SOL,
    vault: CPMM_VAULT_0,
};
/// Vault 1 of the snapshot pool holds the USELESS token.
pub const TOKEN_SIDE: CpmmSide = CpmmSide {
    mint: CPMM_MINT,
    vault: CPMM_VAULT_1,
};

/// Load the real CPMM program and the config and observation accounts of the pool.
///
/// Example: `install_raydium_cpmm(&mut fixture.env)` after `DexFixture::new()`.
pub fn install_raydium_cpmm(env: &mut TestEnv) {
    env.add_program_file(CPMM_ID, fixture_program_path("raydium_cpmm"));
    for address in [CPMM_CONFIG, CPMM_OBSERVATION] {
        env.svm
            .set_account(address, dex_account(address))
            .unwrap_or_else(|e| panic!("install {address}: {e:?}"));
    }
}

/// Open `trader`'s WSOL and USELESS token accounts and wrap `lamports` of SOL.
///
/// Example: `env.send(&fund_trader_ixs(&trader, 10 * LAMPORTS_PER_SOL), &[&trader])`.
pub fn fund_trader_ixs(trader: &Pubkey, lamports: u64) -> [Instruction; 4] {
    let wsol: Pubkey = token_account_address(trader, &WRAPPED_SOL);
    let sync = spl_token_interface::instruction::sync_native(&TOKEN_PROGRAM, &wsol)
        .expect("the legacy token program id is valid");
    [
        create_token_account_ix(trader, trader, &WRAPPED_SOL),
        transfer_ix(trader, &wsol, lamports),
        sync,
        create_token_account_ix(trader, trader, &CPMM_MINT),
    ]
}

/// `swap_base_input` of `amount_in` from `input` to `output` through the real pool,
/// with no minimum output (the trader accepts any price).
///
/// Example: `swap_ix(&trader, SOL_SIDE, TOKEN_SIDE, 1_000_000_000)`.
pub fn swap_ix(trader: &Pubkey, input: CpmmSide, output: CpmmSide, amount_in: u64) -> Instruction {
    let mut data: Vec<u8> = SWAP_BASE_INPUT.to_vec();
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    Instruction::new_with_bytes(CPMM_ID, &data, swap_metas(trader, input, output))
}

fn swap_metas(trader: &Pubkey, input: CpmmSide, output: CpmmSide) -> Vec<AccountMeta> {
    vec![
        AccountMeta::new_readonly(*trader, true),
        AccountMeta::new_readonly(vault_authority(), false),
        AccountMeta::new_readonly(CPMM_CONFIG, false),
        AccountMeta::new(CPMM_POOL, false),
        AccountMeta::new(token_account_address(trader, &input.mint), false),
        AccountMeta::new(token_account_address(trader, &output.mint), false),
        AccountMeta::new(input.vault, false),
        AccountMeta::new(output.vault, false),
        AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        AccountMeta::new_readonly(input.mint, false),
        AccountMeta::new_readonly(output.mint, false),
        AccountMeta::new(CPMM_OBSERVATION, false),
    ]
}

/// The CPMM PDA that owns every pool vault. Example: `vault_authority()`.
pub fn vault_authority() -> Pubkey {
    Pubkey::find_program_address(&[VAULT_AUTHORITY_SEED], &CPMM_ID).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn swap_data_is_the_anchor_discriminator_then_amount_and_zero_minimum() {
        let digest = Sha256::digest(b"global:swap_base_input");
        assert_eq!(SWAP_BASE_INPUT, digest[..8]);
        let ix: Instruction = swap_ix(&Pubkey::new_unique(), SOL_SIDE, TOKEN_SIDE, 7);
        assert_eq!(&ix.data[8..16], &7u64.to_le_bytes());
        assert_eq!(&ix.data[16..], &[0u8; 8]);
        assert_eq!((ix.program_id, ix.accounts.len()), (CPMM_ID, 13));
    }

    #[test]
    fn swap_accounts_follow_the_direction() {
        let trader = Pubkey::new_unique();
        let ix: Instruction = swap_ix(&trader, TOKEN_SIDE, SOL_SIDE, 1);
        assert_eq!(ix.accounts[6].pubkey, CPMM_VAULT_1);
        assert_eq!(ix.accounts[7].pubkey, CPMM_VAULT_0);
        let wsol = token_account_address(&trader, &WRAPPED_SOL);
        assert_eq!(ix.accounts[5].pubkey, wsol);
    }

    #[test]
    fn install_loads_the_program_and_both_pool_accounts() {
        let mut env = TestEnv::new();
        install_raydium_cpmm(&mut env);
        assert!(env.svm.get_account(&CPMM_ID).is_some_and(|a| a.executable));
        let config = env.svm.get_account(&CPMM_CONFIG).expect("config");
        assert_eq!((config.owner, config.data.len()), (CPMM_ID, 236));
    }

    #[test]
    fn vault_authority_is_the_owner_of_both_snapshot_vaults() {
        for vault in [CPMM_VAULT_0, CPMM_VAULT_1] {
            let data: Vec<u8> = dex_account(vault).data;
            assert_eq!(&data[32..64], vault_authority().as_ref(), "vault {vault}");
        }
    }

    #[test]
    fn funding_wraps_sol_into_the_trader_wsol_account() {
        let trader = Pubkey::new_unique();
        let [open_wsol, transfer, sync, open_token] = fund_trader_ixs(&trader, 5);
        let wsol: Pubkey = token_account_address(&trader, &WRAPPED_SOL);
        assert_eq!(
            (transfer.accounts[1].pubkey, sync.accounts[0].pubkey),
            (wsol, wsol)
        );
        assert_eq!(open_wsol.accounts[1].pubkey, wsol);
        let token: Pubkey = token_account_address(&trader, &CPMM_MINT);
        assert_eq!(open_token.accounts[1].pubkey, token);
    }
}
