//! Instruction builders and addresses for every program the keeper calls. The
//! integration tests in `tests/` build their transactions with the same functions.

use anchor_lang::prelude::{pubkey, Pubkey};

pub mod amm;
pub mod feeds;
pub mod predict;
pub mod push_oracle;
pub mod pyth_receiver;
pub mod token;
pub mod wormhole;

/// The legacy SPL Token program (the AMM's `Program<Token>`).
pub const TOKEN_PROGRAM: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
/// Metaplex Token Metadata, called by the AMM when it creates a market.
pub const METAPLEX_ID: Pubkey = pubkey!("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
/// Rent sysvar, still passed explicitly to the AMM's `initialize_market`.
pub const RENT_SYSVAR: Pubkey = pubkey!("SysvarRent111111111111111111111111111111111");
pub mod dex_feeds;
