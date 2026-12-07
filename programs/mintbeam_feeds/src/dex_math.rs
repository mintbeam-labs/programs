//! USD spot = paired/base * 10^(base_decimals-paired_decimals) * major USD.
//! Output exponent -12 retains 10,000 units at $0.00000001 and fits prices up to
//! $9,223,372. Price rounds DOWN; propagated major confidence rounds UP.
//! Confidence describes only the major oracle's uncertainty, never manipulation/slippage.
use crate::{
    errors::FeedsError, guard::ensure, pool_source::reserves::PoolReserves, state::ObservedPrice,
};
use anchor_lang::prelude::*;

pub const DEX_EXPONENT: i32 = -12;

/// Multiply a pool ratio by an accepted major quote. Example: `usd_spot(reserves, 6, 9, major)?`.
pub fn usd_spot(
    reserves: PoolReserves,
    token_decimals: u8,
    paired_decimals: u8,
    major: ObservedPrice,
) -> Result<ObservedPrice> {
    crate::quote_rules::check_positive_price(major.price)?;
    let shift: i64 = i64::from(major.expo) + i64::from(token_decimals)
        - i64::from(paired_decimals)
        - i64::from(DEX_EXPONENT);
    let price: u128 = scaled_ratio(major.price as u64, reserves, shift, false)?;
    let conf: u128 = scaled_ratio(major.conf, reserves, shift, true)?;
    checked_observed(price, conf, major)
}

fn checked_observed(price: u128, conf: u128, major: ObservedPrice) -> Result<ObservedPrice> {
    ensure(
        price > 0 && price <= i64::MAX as u128 && conf <= u64::MAX as u128,
        FeedsError::ArithmeticOverflow,
        || {
            format!("price={price} conf={conf} expo={DEX_EXPONENT}, expected positive i64 price and u64 confidence")
        },
    )?;
    Ok(ObservedPrice {
        price: price as i64,
        conf: conf as u64,
        expo: DEX_EXPONENT,
        ..major
    })
}

fn scaled_ratio(value: u64, reserves: PoolReserves, shift: i64, ceil: bool) -> Result<u128> {
    check_scale(reserves.token, shift)?;
    let numerator: u128 = u128::from(value) * u128::from(reserves.paired);
    let denominator: u128 = u128::from(reserves.token);
    let (whole, remainder): (u128, bool) = scale_parts(numerator, denominator, shift)?;
    whole
        .checked_add(u128::from(ceil && remainder))
        .ok_or_else(|| {
            crate::guard::log_rejection(&format!(
                "whole={whole} ceil={ceil}, expected rounded result fits u128"
            ));
            error!(FeedsError::ArithmeticOverflow)
        })
}

fn check_scale(denominator: u64, shift: i64) -> Result<()> {
    ensure(
        denominator > 0 && (-38..=38).contains(&shift),
        FeedsError::ArithmeticOverflow,
        || {
            format!(
                "denominator={} shift={shift}, expected denominator > 0 and shift -38..=38",
                denominator
            )
        },
    )
}

fn scale_parts(numerator: u128, denominator: u128, shift: i64) -> Result<(u128, bool)> {
    if shift >= 0 {
        return decimal_expand(numerator, denominator, shift as u32);
    }
    let factor: u128 = 10u128.pow((-shift) as u32);
    Ok((
        numerator / denominator / factor,
        numerator % denominator != 0 || numerator / denominator % factor != 0,
    ))
}

// Long division keeps the remainder below a u64 denominator: no reserve*10^n overflow.
fn decimal_expand(numerator: u128, denominator: u128, digits: u32) -> Result<(u128, bool)> {
    let mut whole: u128 = numerator / denominator;
    let mut remainder: u128 = numerator % denominator;
    for _ in 0..digits {
        remainder *= 10;
        whole = whole.checked_mul(10).and_then(|n| n.checked_add(remainder / denominator)).ok_or_else(|| {
            crate::guard::log_rejection(&format!("numerator={numerator} denominator={denominator} digits={digits}, expected scaled result fits u128"));
            error!(FeedsError::ArithmeticOverflow)
        })?;
        remainder %= denominator;
    }
    Ok((whole, remainder != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn major(price: i64, expo: i32) -> ObservedPrice {
        ObservedPrice {
            price,
            conf: 1,
            expo,
            publish_time: 10,
            prev_publish_time: 9,
        }
    }
    fn ratio(token: u64, paired: u64) -> PoolReserves {
        PoolReserves {
            token,
            paired,
            liquidity: paired,
        }
    }
    #[test]
    fn preserves_microcent_and_high_value_precision() {
        assert_eq!(
            usd_spot(ratio(100_000_000, 1), 9, 9, major(1, 0))
                .unwrap()
                .price,
            10_000
        );
        assert_eq!(
            usd_spot(ratio(1, 1), 9, 9, major(50_000_12345678, -8))
                .unwrap()
                .price,
            50_000_123456780000
        );
    }
    #[test]
    fn rounds_price_down_and_major_confidence_up() {
        let result: ObservedPrice = usd_spot(ratio(3, 1), 6, 9, major(1, 0)).unwrap();
        assert_eq!(
            (result.price, result.conf, result.expo),
            (333_333_333, 333_333_334, -12)
        );
        assert_eq!(scaled_ratio(19, ratio(2, 1), -1, false).unwrap(), 0);
        assert_eq!(scaled_ratio(19, ratio(2, 1), -1, true).unwrap(), 1);
    }
    #[test]
    fn overflow_and_zero_denominator_are_errors_not_panics() {
        assert!(usd_spot(ratio(1, u64::MAX), 18, 0, major(i64::MAX, 0)).is_err());
        assert!(scaled_ratio(1, ratio(0, 1), 0, false).is_err());
        assert!(scaled_ratio(1, ratio(1, 1), i64::MAX, false).is_err());
        assert_eq!(
            decimal_expand(u128::MAX, u64::MAX as u128, 0).unwrap().0,
            u128::MAX / u64::MAX as u128
        );
    }
}
