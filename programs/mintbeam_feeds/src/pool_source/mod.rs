//! Authenticated DEX layouts. Spot is marginal reserve price, not an executable swap quote.
pub mod bytes;
pub mod pump_curve;
pub mod pump_swap;
pub mod raydium_cpmm;
pub mod reserves;
pub mod tokens;

use crate::{errors::FeedsError, guard::ensure};
use anchor_lang::prelude::*;

/// Layout is a compiled-in trust root, never a caller-selected program address.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub enum PoolLayout {
    PumpCurve,
    PumpSwap,
    RaydiumCpmm,
}

/// Immutable registration references; re-pointing preserves the mint and floor.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub struct DexFeedConfig {
    pub pool: Pubkey,
    pub layout: PoolLayout,
    pub paired_mint: Pubkey,
    pub token_decimals: u8,
    pub paired_decimals: u8,
    pub major_feed: Pubkey,
    /// Real spendable paired base units, excluding synthetic reserves and owed fees.
    pub min_paired_reserve: u64,
}

/// Decoder output in the DEX's native orientation.
#[derive(Clone, Debug)]
pub struct PoolSnapshot {
    pub mints: [Pubkey; 2],
    pub vaults: [Pubkey; 2],
    pub embedded: Option<[u64; 2]>,
    pub virtual_quote: i128,
    pub fees: [u64; 2],
    pub real_quote: Option<u64>,
    pub net_fees: bool,
}

/// Small project-owned boundary around DEX account layouts.
pub trait PoolDecoder {
    fn owner(&self) -> Pubkey;
    fn decode(&self, address: &Pubkey, token: &Pubkey, bytes: &[u8]) -> Result<PoolSnapshot>;
}

/// Select the layout's trust root. Example: `pool_decoder(PoolLayout::PumpCurve).owner()`.
pub fn pool_decoder(layout: PoolLayout) -> &'static dyn PoolDecoder {
    match layout {
        PoolLayout::PumpCurve => &pump_curve::PumpCurveDecoder,
        PoolLayout::PumpSwap => &pump_swap::PumpSwapDecoder,
        PoolLayout::RaydiumCpmm => &raydium_cpmm::RaydiumCpmmDecoder,
    }
}

/// Authenticate before interpreting bytes. Example: `decode_pool(layout, &pool, &owner, &mint, bytes)?`.
pub fn decode_pool(
    layout: PoolLayout,
    address: &Pubkey,
    owner: &Pubkey,
    token: &Pubkey,
    bytes: &[u8],
) -> Result<PoolSnapshot> {
    let decoder: &dyn PoolDecoder = pool_decoder(layout);
    ensure(
        *owner == decoder.owner(),
        FeedsError::WrongSourceOwner,
        || format!("pool={address} owner={owner}, expected {}", decoder.owner()),
    )?;
    decoder.decode(address, token, bytes)
}
