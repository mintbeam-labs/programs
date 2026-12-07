use super::{tokens::vault_amount, PoolSnapshot};
use crate::{errors::FeedsError, guard::ensure};
use anchor_lang::prelude::*;

/// Effective base/paired reserves and real paired liquidity in base units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolReserves {
    pub token: u64,
    pub paired: u64,
    pub liquidity: u64,
}

/// Checked fee accumulation. Example: `sum_fees(2, 3)? == 5`.
pub fn sum_fees(left: u64, right: u64) -> Result<u64> {
    left.checked_add(right).ok_or_else(|| {
        crate::guard::log_rejection(&format!("fees={left}+{right}, expected sum <= u64::MAX"));
        error!(FeedsError::ArithmeticOverflow)
    })
}

/// Load the exact vaults referenced by state, or the curve's embedded reserves.
/// Example: `snapshot_reserves(&snapshot, &vaults, &mint, &paired)?`.
pub fn snapshot_reserves(
    snapshot: &PoolSnapshot,
    vaults: &[AccountInfo],
    token: &Pubkey,
    paired: &Pubkey,
) -> Result<PoolReserves> {
    let amounts: [u64; 2] = match snapshot.embedded {
        Some(amounts) => amounts,
        None => load_vaults(snapshot, vaults)?,
    };
    oriented_reserves(snapshot, amounts, token, paired)
}

fn load_vaults(snapshot: &PoolSnapshot, vaults: &[AccountInfo]) -> Result<[u64; 2]> {
    ensure(vaults.len() == 2, FeedsError::WrongPoolReference, || {
        format!("vault count={}, expected 2 in pool order", vaults.len())
    })?;
    Ok([
        vault_amount(&vaults[0], &snapshot.vaults[0], &snapshot.mints[0])?,
        vault_amount(&vaults[1], &snapshot.vaults[1], &snapshot.mints[1])?,
    ])
}

/// Orient raw reserves and enforce the registered pair. Example: `oriented_reserves(pool, amounts, &a, &b)?`.
pub fn oriented_reserves(
    snapshot: &PoolSnapshot,
    amounts: [u64; 2],
    token: &Pubkey,
    paired: &Pubkey,
) -> Result<PoolReserves> {
    let reverse: bool = check_pair(snapshot.mints, token, paired)?;
    let (pricing, real): ([u64; 2], [u64; 2]) = effective_reserves(snapshot, amounts)?;
    let (base, quote, liquidity): (u64, u64, u64) = if reverse {
        (pricing[1], pricing[0], real[0])
    } else {
        (
            pricing[0],
            pricing[1],
            snapshot.real_quote.unwrap_or(real[1]),
        )
    };
    positive_reserves(base, quote, liquidity)
}

fn positive_reserves(base: u64, quote: u64, liquidity: u64) -> Result<PoolReserves> {
    ensure(base > 0 && quote > 0, FeedsError::EmptyPool, || {
        format!("reserves={base}/{quote}, expected both > 0")
    })?;
    Ok(PoolReserves {
        token: base,
        paired: quote,
        liquidity,
    })
}

fn check_pair(mints: [Pubkey; 2], token: &Pubkey, paired: &Pubkey) -> Result<bool> {
    let reverse: bool = mints == [*paired, *token];
    ensure(
        token != paired && (reverse || mints == [*token, *paired]),
        FeedsError::WrongPoolMints,
        || format!("pool mints={mints:?}, expected {token}/{paired}"),
    )?;
    Ok(reverse)
}

fn effective_reserves(snapshot: &PoolSnapshot, amounts: [u64; 2]) -> Result<([u64; 2], [u64; 2])> {
    let real: [u64; 2] = [
        net(amounts[0], snapshot.fees[0])?,
        net(amounts[1], snapshot.fees[1])?,
    ];
    let mut pricing: [u64; 2] = if snapshot.net_fees { real } else { amounts };
    pricing[1] = adjusted(pricing[1], snapshot.virtual_quote)?;
    Ok((pricing, real))
}

fn net(amount: u64, fees: u64) -> Result<u64> {
    amount.checked_sub(fees).ok_or_else(|| {
        crate::guard::log_rejection(&format!(
            "amount={amount} fees={fees}, expected amount >= fees"
        ));
        error!(FeedsError::ArithmeticOverflow)
    })
}

fn adjusted(amount: u64, adjustment: i128) -> Result<u64> {
    i128::from(amount)
        .checked_add(adjustment)
        .and_then(|sum| u64::try_from(sum).ok())
        .ok_or_else(|| {
            crate::guard::log_rejection(&format!(
                "amount={amount} adjustment={adjustment}, expected sum in u64"
            ));
            error!(FeedsError::ArithmeticOverflow)
        })
}
