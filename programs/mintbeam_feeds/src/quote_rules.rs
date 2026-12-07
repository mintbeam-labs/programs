//! Pure acceptance rules for oracle prices. No accounts, no clock: callers pass `now`.
//!
//! The boundary rule comes from the oracle research of 2026-12-06 (Pyth
//! `PriceFeedMessage` semantics): the price for boundary T is the update whose
//! interval contains T, `prev_publish_time < T <= publish_time`. At most one update
//! per feed satisfies it, so whoever submits the observation cannot choose a price.

use anchor_lang::prelude::*;

use crate::constants::{BPS_DENOMINATOR, MAX_BOUNDARY_LAG_LIMIT_SECS, MAX_PRICE_AGE_LIMIT_SECS};
use crate::errors::FeedsError;
use crate::guard::ensure;
use crate::state::{FeedLimits, ObservedPrice};

/// Example: `check_positive_price(9_700_000_000_000)` is `Ok(())`; `check_positive_price(0)` fails.
pub fn check_positive_price(price: i64) -> Result<()> {
    ensure(price > 0, FeedsError::NonPositivePrice, || {
        format!("price={price}, expected > 0")
    })
}

/// Example: `check_not_in_future(100, 100)` is `Ok(())`; `check_not_in_future(101, 100)` fails.
pub fn check_not_in_future(publish_time: i64, now: i64) -> Result<()> {
    ensure(publish_time <= now, FeedsError::PublishTimeInFuture, || {
        format!("publish_time={publish_time} now={now}, expected publish_time <= now")
    })
}

/// Example: `check_fresh(90, 100, 10)` is `Ok(())`; `check_fresh(89, 100, 10)` fails.
pub fn check_fresh(publish_time: i64, now: i64, max_age_secs: u32) -> Result<()> {
    let age = now.saturating_sub(publish_time);
    ensure(
        age <= i64::from(max_age_secs),
        FeedsError::StalePrice,
        || {
            format!(
                "age={age}s (publish_time={publish_time} now={now}), expected <= {max_age_secs}s"
            )
        },
    )
}

/// Unique-update rule for boundary T: `prev_publish_time < T <= publish_time` and
/// `publish_time - T <= max_lag_secs`.
///
/// Example: `check_boundary_interval(300, 299, 301, 5)` is `Ok(())`;
/// `check_boundary_interval(300, 300, 301, 5)` fails because 300 is not after `prev`.
pub fn check_boundary_interval(
    boundary: i64,
    prev: i64,
    publish: i64,
    max_lag_secs: u32,
) -> Result<()> {
    ensure(
        prev < boundary && boundary <= publish,
        FeedsError::BoundaryOutsideUpdateInterval,
        || {
            format!("prev_publish_time={prev} boundary={boundary} publish_time={publish}, expected prev < boundary <= publish")
        },
    )?;
    let lag = publish - boundary;
    ensure(
        lag <= i64::from(max_lag_secs),
        FeedsError::BoundaryLagTooLarge,
        || format!("publish_time - boundary = {lag}s, expected <= {max_lag_secs}s"),
    )
}

/// Confidence bound `conf * 10_000 <= price * max_bps`, in integers. Needs `price > 0`.
///
/// Example: with `max_bps = 50` (0.5%), price 10_000 accepts conf 50 and rejects conf 51.
pub fn check_confidence(price: i64, conf: u64, max_bps: u16) -> Result<()> {
    check_positive_price(price)?;
    let scaled_conf = u128::from(conf) * u128::from(BPS_DENOMINATOR);
    let allowed = price.unsigned_abs() as u128 * u128::from(max_bps);
    ensure(
        scaled_conf <= allowed,
        FeedsError::ConfidenceTooWide,
        || format!("conf={conf} price={price}, expected conf <= price * {max_bps} / 10000"),
    )
}

/// All checks for a current read (`read_price`).
///
/// Example: `validate_for_read(&observed, &limits, clock.unix_timestamp)?;`
pub fn validate_for_read(observed: &ObservedPrice, limits: &FeedLimits, now: i64) -> Result<()> {
    check_positive_price(observed.price)?;
    check_not_in_future(observed.publish_time, now)?;
    check_fresh(observed.publish_time, now, limits.max_price_age_secs)?;
    check_confidence(observed.price, observed.conf, limits.max_confidence_bps)
}

/// All checks for a boundary observation (`record_observation`). An update that fails
/// confidence counts as missing: callers must not search onward for another one.
///
/// Example: `validate_for_boundary(&observed, &limits, round.start_ts, now)?;`
pub fn validate_for_boundary(
    observed: &ObservedPrice,
    limits: &FeedLimits,
    boundary: i64,
    now: i64,
) -> Result<()> {
    check_positive_price(observed.price)?;
    check_not_in_future(observed.publish_time, now)?;
    check_boundary_interval(
        boundary,
        observed.prev_publish_time,
        observed.publish_time,
        limits.max_boundary_lag_secs,
    )?;
    check_confidence(observed.price, observed.conf, limits.max_confidence_bps)
}

/// Registration bounds: every limit non-zero and below its ceiling.
///
/// Example: `check_feed_limits(&FeedLimits { max_price_age_secs: 60, max_boundary_lag_secs: 5, max_confidence_bps: 50 })`.
pub fn check_feed_limits(limits: &FeedLimits) -> Result<()> {
    let age_ok = (1..=MAX_PRICE_AGE_LIMIT_SECS).contains(&limits.max_price_age_secs);
    let lag_ok = (1..=MAX_BOUNDARY_LAG_LIMIT_SECS).contains(&limits.max_boundary_lag_secs);
    let conf_ok = (1..=BPS_DENOMINATOR).contains(&limits.max_confidence_bps);
    ensure(
        age_ok && lag_ok && conf_ok,
        FeedsError::InvalidFeedLimits,
        || {
            format!(
            "{limits:?}, expected age 1..={MAX_PRICE_AGE_LIMIT_SECS}, lag 1..={MAX_BOUNDARY_LAG_LIMIT_SECS}, confidence bps 1..={BPS_DENOMINATOR}"
        )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: FeedLimits = FeedLimits {
        max_price_age_secs: 60,
        max_boundary_lag_secs: 5,
        max_confidence_bps: 50,
    };

    fn observed(publish_time: i64, prev_publish_time: i64) -> ObservedPrice {
        ObservedPrice {
            price: 10_000,
            conf: 10,
            expo: -2,
            publish_time,
            prev_publish_time,
        }
    }

    fn err_of(result: Result<()>) -> anchor_lang::error::Error {
        result.unwrap_err()
    }

    #[test]
    fn positive_price_rule() {
        assert!(check_positive_price(1).is_ok());
        assert_eq!(
            err_of(check_positive_price(0)),
            FeedsError::NonPositivePrice.into()
        );
        assert_eq!(
            err_of(check_positive_price(-5)),
            FeedsError::NonPositivePrice.into()
        );
    }

    #[test]
    fn future_publish_time_rule() {
        assert!(check_not_in_future(100, 100).is_ok());
        assert_eq!(
            err_of(check_not_in_future(101, 100)),
            FeedsError::PublishTimeInFuture.into()
        );
    }

    #[test]
    fn freshness_rule_is_inclusive_at_max_age() {
        assert!(check_fresh(90, 100, 10).is_ok());
        assert_eq!(
            err_of(check_fresh(89, 100, 10)),
            FeedsError::StalePrice.into()
        );
    }

    #[test]
    fn boundary_accepts_update_published_exactly_at_the_boundary() {
        assert!(check_boundary_interval(300, 299, 300, 5).is_ok());
    }

    #[test]
    fn boundary_rejects_update_whose_previous_publish_is_the_boundary() {
        // That boundary belongs to the earlier update, which ends the interval at 300.
        let result = check_boundary_interval(300, 300, 302, 5);
        assert_eq!(
            err_of(result),
            FeedsError::BoundaryOutsideUpdateInterval.into()
        );
    }

    #[test]
    fn boundary_rejects_update_published_before_the_boundary() {
        let result = check_boundary_interval(300, 297, 299, 5);
        assert_eq!(
            err_of(result),
            FeedsError::BoundaryOutsideUpdateInterval.into()
        );
    }

    #[test]
    fn boundary_lag_is_inclusive_at_the_limit() {
        assert!(check_boundary_interval(300, 299, 305, 5).is_ok());
        assert_eq!(
            err_of(check_boundary_interval(300, 299, 306, 5)),
            FeedsError::BoundaryLagTooLarge.into()
        );
    }

    #[test]
    fn confidence_bound_at_half_a_percent() {
        assert!(check_confidence(10_000, 50, 50).is_ok());
        assert_eq!(
            err_of(check_confidence(10_000, 51, 50)),
            FeedsError::ConfidenceTooWide.into()
        );
    }

    #[test]
    fn confidence_check_does_not_overflow_on_extreme_values() {
        assert!(check_confidence(i64::MAX, u64::MAX / 10_000, 10_000).is_ok());
        assert_eq!(
            err_of(check_confidence(1, u64::MAX, 10_000)),
            FeedsError::ConfidenceTooWide.into()
        );
    }

    #[test]
    fn validate_for_read_accepts_a_fresh_tight_price() {
        assert!(validate_for_read(&observed(95, 94), &LIMITS, 100).is_ok());
    }

    #[test]
    fn validate_for_read_rejects_a_stale_price() {
        assert_eq!(
            err_of(validate_for_read(&observed(30, 29), &LIMITS, 100)),
            FeedsError::StalePrice.into()
        );
    }

    #[test]
    fn validate_for_boundary_ignores_age_but_applies_the_interval() {
        // Delivered an hour late, still the unique update covering T = 300.
        assert!(validate_for_boundary(&observed(301, 299), &LIMITS, 300, 3_900).is_ok());
        let late = validate_for_boundary(&observed(310, 299), &LIMITS, 300, 3_900);
        assert_eq!(err_of(late), FeedsError::BoundaryLagTooLarge.into());
    }

    #[test]
    fn validate_for_boundary_rejects_wide_confidence() {
        let mut wide = observed(301, 299);
        wide.conf = 51;
        assert_eq!(
            err_of(validate_for_boundary(&wide, &LIMITS, 300, 400)),
            FeedsError::ConfidenceTooWide.into()
        );
    }

    #[test]
    fn feed_limits_bounds() {
        assert!(check_feed_limits(&LIMITS).is_ok());
        let zero_lag = FeedLimits {
            max_boundary_lag_secs: 0,
            ..LIMITS
        };
        assert_eq!(
            err_of(check_feed_limits(&zero_lag)),
            FeedsError::InvalidFeedLimits.into()
        );
        let too_wide = FeedLimits {
            max_confidence_bps: 10_001,
            ..LIMITS
        };
        assert_eq!(
            err_of(check_feed_limits(&too_wide)),
            FeedsError::InvalidFeedLimits.into()
        );
    }
}
