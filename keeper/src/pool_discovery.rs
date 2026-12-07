//! Derive before scanning, authenticate every candidate, select maximum real paired
//! liquidity. Searches are bounded to one explicit paired mint (default wrapped SOL).
use crate::{
    chain::SolanaRpc,
    pool_addresses::derived_candidates,
    pool_snapshot::{fetch_pool, FoundPool},
};
use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::pool_source::{pump_swap::PUMP_SWAP_ID, raydium_cpmm::CPMM_ID, PoolLayout};

#[derive(Debug)]
pub struct PoolSearch {
    pub pools: Vec<FoundPool>,
    /// A blocked public scan means results are partial, not proof that no other pool exists.
    pub warnings: Vec<String>,
}

/// Find and rank authenticated pools, retaining failed-scan diagnostics.
/// Example: `find_pools(rpc, &mint, &wrapped_sol, &[])?.pools.first()`.
pub fn find_pools(
    rpc: &dyn SolanaRpc,
    token: &Pubkey,
    paired: &Pubkey,
    extra: &[(PoolLayout, Pubkey)],
) -> Result<PoolSearch, String> {
    let mut candidates: Vec<(PoolLayout, Pubkey)> = derived_candidates(token, paired);
    candidates.extend_from_slice(extra);
    let mut search = PoolSearch {
        pools: vec![],
        warnings: vec![],
    };
    evaluate_candidates(rpc, token, paired, &candidates, &mut search);
    let discovered: Vec<(PoolLayout, Pubkey)> = scan_candidates(rpc, token, &mut search.warnings);
    evaluate_candidates(rpc, token, paired, &discovered, &mut search);
    search
        .pools
        .sort_by_key(|pool| (std::cmp::Reverse(pool.reserves.liquidity), pool.pool));
    Ok(search)
}

fn evaluate_candidates(
    rpc: &dyn SolanaRpc,
    token: &Pubkey,
    paired: &Pubkey,
    candidates: &[(PoolLayout, Pubkey)],
    search: &mut PoolSearch,
) {
    let keys: Vec<Pubkey> = candidates.iter().map(|(_, key)| *key).collect();
    let present = present_keys(rpc, &keys, &mut search.warnings);
    for ((layout, address), exists) in candidates.iter().zip(present) {
        if !exists || search.pools.iter().any(|pool| pool.pool == *address) {
            continue;
        }
        accept_candidate(rpc, [*token, *paired], *layout, address, search);
    }
}

fn present_keys(rpc: &dyn SolanaRpc, keys: &[Pubkey], warnings: &mut Vec<String>) -> Vec<bool> {
    match rpc.accounts(keys) {
        Ok(present) => present.iter().map(Option::is_some).collect(),
        Err(error) => {
            warnings.push(error.to_string());
            vec![]
        }
    }
}

fn accept_candidate(
    rpc: &dyn SolanaRpc,
    pair: [Pubkey; 2],
    layout: PoolLayout,
    address: &Pubkey,
    search: &mut PoolSearch,
) {
    match fetch_pool(rpc, layout, address, &pair[0], &pair[1]) {
        Ok(Some(pool)) => search.pools.push(pool),
        Ok(None) => {}
        Err(error) => search.warnings.push(format!("{address}: {error}")),
    }
}

fn scan_candidates(
    rpc: &dyn SolanaRpc,
    token: &Pubkey,
    warnings: &mut Vec<String>,
) -> Vec<(PoolLayout, Pubkey)> {
    let mut candidates: Vec<(PoolLayout, Pubkey)> = vec![];
    for (layout, program, offset) in [
        (PoolLayout::PumpSwap, PUMP_SWAP_ID, 43),
        (PoolLayout::PumpSwap, PUMP_SWAP_ID, 75),
        (PoolLayout::RaydiumCpmm, CPMM_ID, 168),
        (PoolLayout::RaydiumCpmm, CPMM_ID, 200),
    ] {
        match rpc.program_accounts(&program, offset, token) {
            Ok(keys) => candidates.extend(keys.into_iter().map(|key| (layout, key))),
            Err(error) => warnings.push(format!("partial discovery: {error}")),
        }
    }
    candidates
}
