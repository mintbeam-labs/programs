//! Source: https://github.com/pump-fun/pump-public-docs
//! e244b35ba70864c029411e81ed1bbd4dee4d2926, idl/pump.json (BondingCurve),
//! docs/PUMP_PROGRAM_README.md: x*y=k over virtual reserves, PDA binds mint.
use super::{bytes::*, PoolDecoder, PoolSnapshot};
use crate::{asset_binding::WRAPPED_SOL, errors::FeedsError, guard::ensure};
use anchor_lang::prelude::*;

pub const PUMP_ID: Pubkey = pubkey!("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");
pub struct PumpCurveDecoder;

/// Curve identity proves the token even though the state contains no base mint.
/// Example: `curve_address(&mint)`.
pub fn curve_address(mint: &Pubkey) -> Pubkey {
    let (address, _bump): (Pubkey, u8) =
        Pubkey::find_program_address(&[b"bonding-curve", mint.as_ref()], &PUMP_ID);
    address
}

impl PoolDecoder for PumpCurveDecoder {
    fn owner(&self) -> Pubkey {
        let program_id: Pubkey = PUMP_ID;
        program_id
    }

    fn decode(&self, address: &Pubkey, token: &Pubkey, bytes: &[u8]) -> Result<PoolSnapshot> {
        discriminator(bytes, [23, 183, 248, 55, 96, 216, 172, 96])?;
        ensure(
            *address == curve_address(token),
            FeedsError::WrongPoolReference,
            || {
                format!(
                    "curve={address} mint={token}, expected {}",
                    curve_address(token)
                )
            },
        )?;
        let complete: u8 = field::<1>(bytes, 48)?[0];
        ensure(complete == 0, FeedsError::PoolMigrated, || {
            format!("complete={complete}, expected 0; re-point migrated pool")
        })?;
        curve_snapshot(token, bytes)
    }
}

fn curve_snapshot(token: &Pubkey, bytes: &[u8]) -> Result<PoolSnapshot> {
    let quote: Pubkey = Pubkey::new_from_array(optional(bytes, 83)?);
    let quote: Pubkey = if quote == Pubkey::default() {
        WRAPPED_SOL
    } else {
        quote
    };
    Ok(PoolSnapshot {
        mints: [*token, quote],
        vaults: [Pubkey::default(); 2],
        embedded: Some([amount(bytes, 8)?, amount(bytes, 16)?]),
        virtual_quote: 0,
        fees: [0; 2],
        real_quote: Some(amount(bytes, 32)?),
        net_fees: false,
    })
}
