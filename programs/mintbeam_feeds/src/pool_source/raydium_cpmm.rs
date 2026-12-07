//! Source: https://github.com/raydium-io/raydium-cp-swap
//! 3d69122790e97cd6aff24e8ba95940793773f58c, programs/cp-swap/src/
//! states/pool.rs (packed PoolState, vault_amount_without_fee, token_price_x32),
//! lib.rs (mainnet id). Spot = vault1_net / vault0_net; exclude protocol, fund,
//! AND creator fees, including creator fees on pools with the flag now disabled.
use super::{bytes::*, reserves::sum_fees, PoolDecoder, PoolSnapshot};
use anchor_lang::prelude::*;

pub const CPMM_ID: Pubkey = pubkey!("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C");
pub struct RaydiumCpmmDecoder;

impl PoolDecoder for RaydiumCpmmDecoder {
    fn owner(&self) -> Pubkey {
        let program_id: Pubkey = CPMM_ID;
        program_id
    }

    fn decode(&self, _address: &Pubkey, _token: &Pubkey, bytes: &[u8]) -> Result<PoolSnapshot> {
        discriminator(bytes, [247, 237, 227, 245, 215, 195, 222, 70])?;
        field::<1>(bytes, 636)?;
        Ok(PoolSnapshot {
            mints: [key(bytes, 168)?, key(bytes, 200)?],
            vaults: [key(bytes, 72)?, key(bytes, 104)?],
            embedded: None,
            virtual_quote: 0,
            real_quote: None,
            net_fees: true,
            fees: [pool_fees(bytes, 0)?, pool_fees(bytes, 8)?],
        })
    }
}

fn pool_fees(bytes: &[u8], side: usize) -> Result<u64> {
    let protocol_and_fund: u64 = sum_fees(amount(bytes, 341 + side)?, amount(bytes, 357 + side)?)?;
    sum_fees(protocol_and_fund, amount(bytes, 397 + side)?)
}
