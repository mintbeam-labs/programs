//! Source: https://github.com/pump-fun/pump-public-docs
//! e244b35ba70864c029411e81ed1bbd4dee4d2926, idl/pump_amm.json (Pool),
//! docs/VIRTUAL_QUOTE_RESERVES_FEE_ADJUSTMENT.md: quote vault + signed virtual
//! adjustment is the pricing reserve; fees must NOT be subtracted a second time.
use super::{bytes::*, PoolDecoder, PoolSnapshot};
use anchor_lang::prelude::*;

pub const PUMP_SWAP_ID: Pubkey = pubkey!("pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA");
pub struct PumpSwapDecoder;

impl PoolDecoder for PumpSwapDecoder {
    fn owner(&self) -> Pubkey {
        let program_id: Pubkey = PUMP_SWAP_ID;
        program_id
    }

    fn decode(&self, _address: &Pubkey, _token: &Pubkey, bytes: &[u8]) -> Result<PoolSnapshot> {
        discriminator(bytes, [241, 154, 109, 4, 17, 177, 109, 188])?;
        field::<8>(bytes, 203)?;
        let protocol: u64 = u64::from_le_bytes(optional(bytes, 271)?);
        let creator: u64 = u64::from_le_bytes(optional(bytes, 279)?);
        Ok(PoolSnapshot {
            mints: [key(bytes, 43)?, key(bytes, 75)?],
            vaults: [key(bytes, 139)?, key(bytes, 171)?],
            embedded: None,
            virtual_quote: i128::from_le_bytes(optional(bytes, 245)?),
            fees: [0, super::reserves::sum_fees(protocol, creator)?],
            real_quote: None,
            net_fees: false,
        })
    }
}
