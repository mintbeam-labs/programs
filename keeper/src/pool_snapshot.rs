//! Reuse exactly the on-chain decoders and integer math for off-chain previews.
use crate::chain::{ChainAccount, SolanaRpc};
use anchor_lang::prelude::*;
use mintbeam_feeds::pool_source::{
    decode_pool,
    reserves::{snapshot_reserves, PoolReserves},
    tokens::mint_decimals,
    PoolLayout, PoolSnapshot,
};

/// Validated discovery result; all prices are integer mantissa/exponent pairs.
#[derive(Clone, Debug)]
pub struct FoundPool {
    pub layout: PoolLayout,
    pub pool: Pubkey,
    pub token: Pubkey,
    pub paired: Pubkey,
    pub vaults: Vec<Pubkey>,
    pub decimals: [u8; 2],
    pub reserves: PoolReserves,
}

/// Fetch pool and dependencies again in one batch to avoid mixed-slot reserve ratios.
/// Example: `fetch_pool(rpc, layout, &pool, &token, &paired)?`.
pub fn fetch_pool(
    rpc: &dyn SolanaRpc,
    layout: PoolLayout,
    pool: &Pubkey,
    token: &Pubkey,
    paired: &Pubkey,
) -> std::result::Result<Option<FoundPool>, String> {
    let first = rpc.accounts(&[*pool]).map_err(|e| e.to_string())?;
    let Some(Some(account)) = first.first() else {
        return Ok(None);
    };
    let snapshot: PoolSnapshot = decode_pool(layout, pool, &account.owner, token, &account.data)
        .map_err(|e| e.to_string())?;
    let keys: Vec<Pubkey> = snapshot_keys(&snapshot, [*pool, *token, *paired]);
    inspect_batch(rpc, layout, &keys).map(Some)
}

fn snapshot_keys(snapshot: &PoolSnapshot, initial: [Pubkey; 3]) -> Vec<Pubkey> {
    if snapshot.embedded.is_some() {
        return initial.to_vec();
    }
    initial.into_iter().chain(snapshot.vaults).collect()
}

fn inspect_batch(
    rpc: &dyn SolanaRpc,
    layout: PoolLayout,
    keys: &[Pubkey],
) -> std::result::Result<FoundPool, String> {
    let mut accounts: Vec<ChainAccount> = required_accounts(rpc, &keys)?;
    let infos: Vec<AccountInfo> = keys
        .iter()
        .zip(accounts.iter_mut())
        .map(|(key, account)| account_info(key, account))
        .collect();
    inspect_pool(layout, &infos, &keys[1], &keys[2], keys[3..].to_vec())
}

fn inspect_pool(
    layout: PoolLayout,
    infos: &[AccountInfo],
    token: &Pubkey,
    paired: &Pubkey,
    vaults: Vec<Pubkey>,
) -> std::result::Result<FoundPool, String> {
    let snapshot: PoolSnapshot = decode_info(layout, &infos[0], token)?;
    let reserves: PoolReserves =
        snapshot_reserves(&snapshot, &infos[3..], token, paired).map_err(|e| e.to_string())?;
    Ok(FoundPool {
        layout,
        pool: *infos[0].key,
        token: *token,
        paired: *paired,
        vaults,
        decimals: read_mint_pair(&infos[1..3])?,
        reserves,
    })
}

fn decode_info(
    layout: PoolLayout,
    pool: &AccountInfo,
    token: &Pubkey,
) -> std::result::Result<PoolSnapshot, String> {
    let bytes = pool.data.borrow();
    decode_pool(layout, pool.key, pool.owner, token, &bytes).map_err(|e| e.to_string())
}

fn read_mint_pair(infos: &[AccountInfo]) -> std::result::Result<[u8; 2], String> {
    Ok([
        mint_decimals(&infos[0]).map_err(|e| e.to_string())?,
        mint_decimals(&infos[1]).map_err(|e| e.to_string())?,
    ])
}

/// Require every dependency with a precise missing-account error.
/// Example: `required_accounts(rpc, &[pool, vault])?`.
pub fn required_accounts(
    rpc: &dyn SolanaRpc,
    keys: &[Pubkey],
) -> std::result::Result<Vec<ChainAccount>, String> {
    let fetched = rpc.accounts(keys).map_err(|e| e.to_string())?;
    if fetched.len() != keys.len() {
        return Err(format!(
            "RPC returned {} accounts, expected {}",
            fetched.len(),
            keys.len()
        ));
    }
    fetched
        .into_iter()
        .zip(keys)
        .map(|(account, key)| {
            account.ok_or_else(|| format!("account {key} absent, expected pool dependency"))
        })
        .collect()
}

/// Borrow the SDK account representation behind this project-owned adapter.
/// Example: `account_info(&address, &mut account)`.
pub fn account_info<'a>(key: &'a Pubkey, account: &'a mut ChainAccount) -> AccountInfo<'a> {
    AccountInfo::new(
        key,
        false,
        false,
        &mut account.lamports,
        &mut account.data,
        &account.owner,
        false,
    )
}
