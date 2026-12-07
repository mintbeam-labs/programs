//! Exact comparison of oracle prices that may carry different exponents.
//! Both sides are scaled up to the smaller exponent in `i128`; nothing is rounded.

use core::cmp::Ordering;

use anchor_lang::prelude::*;

use crate::errors::FeedsError;
use crate::guard::ensure;
use crate::state::ObservedPrice;

/// Largest exponent gap accepted. `i64::MAX * 10^18` still fits in `i128`.
pub const MAX_EXPONENT_GAP: i32 = 18;

/// `mantissa * 10^expo`, the shape every oracle in scope uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaledPrice {
    pub mantissa: i64,
    pub expo: i32,
}

impl From<&ObservedPrice> for ScaledPrice {
    fn from(observed: &ObservedPrice) -> Self {
        ScaledPrice {
            mantissa: observed.price,
            expo: observed.expo,
        }
    }
}

/// Mantissa of `price` re-expressed with `target_expo`, which must not exceed `price.expo`.
///
/// Example: `rescale(ScaledPrice { mantissa: 12, expo: -1 }, -3) == Ok(1_200)`.
pub fn rescale(price: ScaledPrice, target_expo: i32) -> Result<i128> {
    let gap = i64::from(price.expo) - i64::from(target_expo);
    ensure(
        (0..=i64::from(MAX_EXPONENT_GAP)).contains(&gap),
        FeedsError::ExponentGapTooLarge,
        || {
            format!(
                "expo={} target={}: expected 0 <= gap <= {MAX_EXPONENT_GAP}",
                price.expo, target_expo
            )
        },
    )?;
    let factor = 10i128.pow(gap as u32);
    i128::from(price.mantissa)
        .checked_mul(factor)
        .ok_or_else(|| error!(FeedsError::ArithmeticOverflow))
}

/// Exact ordering of two prices.
///
/// Example: `compare_prices(ScaledPrice { mantissa: 120, expo: -2 }, ScaledPrice { mantissa: 12, expo: -1 })`
/// is `Ok(Ordering::Equal)`.
pub fn compare_prices(left: ScaledPrice, right: ScaledPrice) -> Result<Ordering> {
    let common = left.expo.min(right.expo);
    Ok(rescale(left, common)?.cmp(&rescale(right, common)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scaled(mantissa: i64, expo: i32) -> ScaledPrice {
        ScaledPrice { mantissa, expo }
    }

    #[test]
    fn rescale_multiplies_by_the_exponent_gap() {
        assert_eq!(rescale(scaled(12, -1), -3).unwrap(), 1_200);
    }

    #[test]
    fn rescale_to_the_same_exponent_is_identity() {
        assert_eq!(rescale(scaled(-7, -8), -8).unwrap(), -7);
    }

    #[test]
    fn rescale_rejects_a_target_above_the_exponent() {
        assert_eq!(
            rescale(scaled(1, -8), -6).unwrap_err(),
            FeedsError::ExponentGapTooLarge.into()
        );
    }

    #[test]
    fn rescale_rejects_a_gap_over_eighteen() {
        assert_eq!(
            rescale(scaled(1, 0), -19).unwrap_err(),
            FeedsError::ExponentGapTooLarge.into()
        );
    }

    #[test]
    fn rescale_handles_the_largest_mantissa_at_the_largest_gap() {
        let expected = i128::from(i64::MAX) * 10i128.pow(18);
        assert_eq!(rescale(scaled(i64::MAX, 0), -18).unwrap(), expected);
    }

    #[test]
    fn compare_prices_sees_equal_values_with_different_exponents() {
        assert_eq!(
            compare_prices(scaled(120, -2), scaled(12, -1)).unwrap(),
            Ordering::Equal
        );
    }

    #[test]
    fn compare_prices_orders_by_value_not_mantissa() {
        // 9.7 (97 at -1) is above 9.69 (969 at -2) although 97 < 969.
        assert_eq!(
            compare_prices(scaled(97, -1), scaled(969, -2)).unwrap(),
            Ordering::Greater
        );
    }

    #[test]
    fn compare_prices_detects_a_one_unit_move_at_minus_eight() {
        let open = scaled(9_700_000_000_000, -8);
        let close = scaled(9_700_000_000_001, -8);
        assert_eq!(compare_prices(open, close).unwrap(), Ordering::Less);
    }

    #[test]
    fn scaled_price_from_observed_price_keeps_mantissa_and_exponent() {
        let observed = ObservedPrice {
            price: 5,
            conf: 1,
            expo: -2,
            publish_time: 3,
            prev_publish_time: 2,
        };
        assert_eq!(ScaledPrice::from(&observed), scaled(5, -2));
    }
}
