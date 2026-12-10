//! Official Pump IDL migrate seeds and Raydium cp-swap initialize/config seeds;
//! decoder headers pin the corresponding upstream commits.
use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::pool_source::{
    pump_curve::PUMP_ID, pump_swap::PUMP_SWAP_ID, raydium_cpmm::CPMM_ID, PoolLayout,
};

/// Canonical graduated pool, index zero and pump's mint-specific creator.
/// Example: `canonical_pump_pool(&mint, &wrapped_sol)`.
pub fn canonical_pump_pool(token: &Pubkey, paired: &Pubkey) -> Pubkey {
    let authority: Pubkey =
        Pubkey::find_program_address(&[b"pool-authority", token.as_ref()], &PUMP_ID).0;
    let seeds: &[&[u8]] = &[
        b"pool",
        &0u16.to_le_bytes(),
        authority.as_ref(),
        token.as_ref(),
        paired.as_ref(),
    ];
    Pubkey::find_program_address(seeds, &PUMP_SWAP_ID).0
}

/// Canonical CPMM pool for a config; other pools can use random signed addresses.
/// Example: `cpmm_pool(&mint, &wrapped_sol, 0)`.
pub fn cpmm_pool(token: &Pubkey, paired: &Pubkey, index: u16) -> Pubkey {
    let config: Pubkey =
        Pubkey::find_program_address(&[b"amm_config", &index.to_be_bytes()], &CPMM_ID).0;
    let (first, second): (&Pubkey, &Pubkey) = if token < paired {
        (token, paired)
    } else {
        (paired, token)
    };
    Pubkey::find_program_address(
        &[b"pool", config.as_ref(), first.as_ref(), second.as_ref()],
        &CPMM_ID,
    )
    .0
}

/// Derive first; search afterwards catches arbitrary-address and noncanonical pools.
/// Example: `derived_candidates(&mint, &paired)`.
pub fn derived_candidates(token: &Pubkey, paired: &Pubkey) -> Vec<(PoolLayout, Pubkey)> {
    let mut candidates: Vec<(PoolLayout, Pubkey)> = vec![
        (
            PoolLayout::PumpCurve,
            mintbeam_feeds::pool_source::pump_curve::curve_address(token),
        ),
        (PoolLayout::PumpSwap, canonical_pump_pool(token, paired)),
    ];
    candidates
        .extend((0..8).map(|index| (PoolLayout::RaydiumCpmm, cpmm_pool(token, paired, index))));
    candidates
}

/// Pyth SDK getPriceFeedAccountForProgram: shard u16 LE plus feed id.
/// Example: `push_price_address(&WRAPPED_SOL)?` selects the public shard zero.
pub fn push_price_address(paired: &Pubkey) -> Result<Pubkey, String> {
    let source = mintbeam_feeds::asset_binding::major_source(paired)
        .ok_or_else(|| format!("paired={paired}, expected supported SOL or USDC major"))?;
    Ok(push_price_address_of(&source.feed_id))
}

/// The shard-zero push account of any Pyth feed id (how fresh it is varies by feed).
/// Example: `push_price_address_of(&FeedId::from_hex(BTC)?.0)`.
pub fn push_price_address_of(feed_id: &[u8; 32]) -> Pubkey {
    Pubkey::find_program_address(
        &[&0u16.to_le_bytes(), feed_id],
        &pyth_solana_receiver_sdk::PYTH_PUSH_ORACLE_ID,
    )
    .0
}
