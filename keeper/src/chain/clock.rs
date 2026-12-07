//! The cluster clock, read from the Clock sysvar through [`SolanaRpc`].

use anchor_lang::prelude::{pubkey, Pubkey};

use super::{ChainClock, RpcError, SolanaRpc};

/// The Clock sysvar account.
pub const CLOCK_SYSVAR: Pubkey = pubkey!("SysvarC1ock11111111111111111111111111111111");
/// `unix_timestamp` sits after slot, epoch_start_timestamp, epoch and leader_schedule_epoch.
const UNIX_TIMESTAMP_OFFSET: usize = 32;

/// Reads `Clock::unix_timestamp` on every call, so decisions use the time the programs see.
pub struct SysvarClock<'a> {
    rpc: &'a dyn SolanaRpc,
}

impl<'a> SysvarClock<'a> {
    /// Example: `let clock = SysvarClock::new(&rpc); let now = clock.unix_now()?;`
    pub fn new(rpc: &'a dyn SolanaRpc) -> Self {
        SysvarClock { rpc }
    }
}

impl ChainClock for SysvarClock<'_> {
    fn unix_now(&self) -> Result<i64, RpcError> {
        let account = self.rpc.accounts(&[CLOCK_SYSVAR])?.pop().flatten();
        let data = account.map(|account| account.data).unwrap_or_default();
        unix_timestamp(&data).ok_or_else(|| RpcError {
            method: "getMultipleAccounts(Clock)".into(),
            detail: format!("clock sysvar of {} bytes, expected at least 40", data.len()),
        })
    }
}

/// `unix_timestamp` from the Clock sysvar's bytes.
///
/// Example: `unix_timestamp(&clock_account.data) == Some(1_796_620_478)`.
pub fn unix_timestamp(data: &[u8]) -> Option<i64> {
    let bytes = data.get(UNIX_TIMESTAMP_OFFSET..UNIX_TIMESTAMP_OFFSET + 8)?;
    Some(i64::from_le_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::FakeSolanaRpc;
    use crate::chain::ChainAccount;

    #[test]
    fn reads_the_timestamp_after_four_u64_fields() {
        let mut data = vec![0u8; 40];
        data[32..40].copy_from_slice(&1_796_620_478i64.to_le_bytes());
        assert_eq!(unix_timestamp(&data), Some(1_796_620_478));
        assert_eq!(unix_timestamp(&data[..39]), None);
    }

    #[test]
    fn the_sysvar_clock_reads_the_cluster_account() {
        let rpc = FakeSolanaRpc::default();
        let mut data = vec![0u8; 40];
        data[32..40].copy_from_slice(&900i64.to_le_bytes());
        let owner = Pubkey::new_unique();
        rpc.put(
            CLOCK_SYSVAR,
            ChainAccount {
                lamports: 1,
                owner,
                data,
            },
        );
        assert_eq!(SysvarClock::new(&rpc).unix_now(), Ok(900));
    }

    #[test]
    fn a_missing_clock_is_an_error_naming_the_size() {
        let rpc = FakeSolanaRpc::default();
        let error = SysvarClock::new(&rpc).unix_now().unwrap_err();
        assert!(error.detail.contains("0 bytes"));
    }
}
