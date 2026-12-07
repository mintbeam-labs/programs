//! Trusted mint-to-oracle bindings. Symbols are display labels, never proof of asset.
//! Pyth catalogue ids and canonical mainnet mints, checked 2026-12-07.
use crate::state::{PriceSource, PriceSourceKind};
use anchor_lang::prelude::*;

pub const WRAPPED_SOL: Pubkey = pubkey!("So11111111111111111111111111111111111111112");
pub const USDC: Pubkey = pubkey!("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
pub const SOL_USD: [u8; 32] = [
    0xef, 0x0d, 0x8b, 0x6f, 0xda, 0x2c, 0xeb, 0xa4, 0x1d, 0xa1, 0x5d, 0x40, 0x95, 0xd1, 0xda, 0x39,
    0x2a, 0x0d, 0x2f, 0x8e, 0xd0, 0xc6, 0xc7, 0xbc, 0x0f, 0x4c, 0xfa, 0xc8, 0xc2, 0x80, 0xb5, 0x6d,
];
pub const USDC_USD: [u8; 32] = [
    0xea, 0xa0, 0x20, 0xc6, 0x1c, 0xc4, 0x79, 0x71, 0x28, 0x13, 0x46, 0x1c, 0xe1, 0x53, 0x89, 0x4a,
    0x96, 0xa6, 0xc0, 0x0b, 0x21, 0xed, 0x0c, 0xfc, 0x27, 0x98, 0xd1, 0xf9, 0xa9, 0xe9, 0xc9, 0x4a,
];

/// Bind only audited oracle/mint pairs; unknown majors remain usable but cannot back DEX feeds.
/// Example: `asset_mint(&sol_source) == WRAPPED_SOL`.
pub fn asset_mint(source: &PriceSource) -> Pubkey {
    if source.kind != PriceSourceKind::PythPull {
        return Pubkey::default();
    }
    match source.feed_id {
        SOL_USD => WRAPPED_SOL,
        USDC_USD => USDC,
        _ => Pubkey::default(),
    }
}

/// Reverse the audited major binding for read-only clients. Example: `major_source(&WRAPPED_SOL)`.
pub fn major_source(mint: &Pubkey) -> Option<PriceSource> {
    let feed_id: [u8; 32] = match *mint {
        WRAPPED_SOL => SOL_USD,
        USDC => USDC_USD,
        _ => return None,
    };
    Some(PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_uses_verified_oracle_id_not_display_symbol() {
        let mut source = PriceSource {
            kind: PriceSourceKind::PythPull,
            feed_id: SOL_USD,
        };
        assert_eq!(asset_mint(&source), WRAPPED_SOL);
        source.feed_id = USDC_USD;
        assert_eq!(asset_mint(&source), USDC);
        source.kind = PriceSourceKind::MockOracle;
        assert_eq!(asset_mint(&source), Pubkey::default());
        assert_eq!(major_source(&WRAPPED_SOL).unwrap().feed_id, SOL_USD);
        assert!(major_source(&Pubkey::default()).is_none());
        source.kind = PriceSourceKind::PythPull;
        source.feed_id = [7; 32];
        assert_eq!(asset_mint(&source), Pubkey::default());
    }
}
