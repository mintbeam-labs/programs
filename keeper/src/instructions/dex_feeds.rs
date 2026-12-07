//! Shared DEX instruction builders for clients and LiteSVM.
use super::feeds::{feed_address, read_price_ix};
use anchor_lang::{prelude::Pubkey, system_program, InstructionData, ToAccountMetas};
use mintbeam_feeds::instructions::DexRegistration;
use solana_instruction::{AccountMeta, Instruction};

/// Accounts obtained by discovery, in the DEX's native vault order.
#[derive(Clone, Debug)]
pub struct DexAccounts {
    pub pool: Pubkey,
    pub token: Pubkey,
    pub paired: Pubkey,
    pub major: Pubkey,
    pub vaults: Vec<Pubkey>,
}

/// Build without sending. Example: `register_dex_ix(&authority, &found, params)`.
pub fn register_dex_ix(
    authority: &Pubkey,
    found: &DexAccounts,
    params: DexRegistration,
) -> Instruction {
    let accounts = mintbeam_feeds::accounts::RegisterDexFeed {
        authority: *authority,
        payer: *authority,
        feed: feed_address(authority, &params.symbol),
        pool: found.pool,
        token_mint: found.token,
        paired_mint: found.paired,
        major_feed: found.major,
        system_program: system_program::ID,
    };
    let payload: Vec<u8> = mintbeam_feeds::instruction::RegisterDexFeed { params }.data();
    with_vaults(accounts.to_account_metas(None), &found.vaults, payload)
}

/// Current read through the same CPI/return-data instruction as majors.
/// Example: `read_dex_ix(&feed, &found, &pyth_update)`.
pub fn read_dex_ix(feed: &Pubkey, found: &DexAccounts, major_price: &Pubkey) -> Instruction {
    let mut instruction: Instruction = read_price_ix(feed, &found.pool);
    let keys: Vec<Pubkey> = [found.major, *major_price]
        .into_iter()
        .chain(found.vaults.iter().copied())
        .collect();
    instruction.accounts.extend(
        keys.iter()
            .map(|key| AccountMeta::new_readonly(*key, false)),
    );
    instruction
}

/// Re-point signed only by the existing feed authority. Example: `repoint_dex_ix(&authority, &feed, &new_pool, layout)`.
pub fn repoint_dex_ix(
    authority: &Pubkey,
    feed: &Pubkey,
    found: &DexAccounts,
    layout: mintbeam_feeds::pool_source::PoolLayout,
) -> Instruction {
    let accounts = mintbeam_feeds::accounts::RepointDexFeed {
        authority: *authority,
        feed: *feed,
        pool: found.pool,
        token_mint: found.token,
        paired_mint: found.paired,
        major_feed: found.major,
    };
    let payload: Vec<u8> = mintbeam_feeds::instruction::RepointDexFeed { layout }.data();
    with_vaults(accounts.to_account_metas(None), &found.vaults, payload)
}

fn with_vaults(mut metas: Vec<AccountMeta>, vaults: &[Pubkey], payload: Vec<u8>) -> Instruction {
    metas.extend(
        vaults
            .iter()
            .map(|key| AccountMeta::new_readonly(*key, false)),
    );
    Instruction::new_with_bytes(mintbeam_feeds::ID, &payload, metas)
}
