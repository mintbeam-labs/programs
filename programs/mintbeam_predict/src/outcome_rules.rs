//! Pure resolution rules.
//!
//! Each AMM market asks: "Will the closing price recorded by Mintbeam be strictly
//! above the opening price?" The pm-AMM is binary and has no refund for standalone
//! markets (`resolve_market` accepts only Yes or No), so YES needs a proven Up;
//! Down, Tie and Void (missing observation) all resolve NO. `RoundWindow.outcome`
//! keeps the distinction for the UI.

use core::cmp::Ordering;

use anchor_lang::prelude::*;
use mintbeam_feeds::guard::ensure;
use mintbeam_feeds::price_math::{compare_prices, ScaledPrice};
use mintbeam_feeds::ObservedPrice;

use crate::errors::PredictError;
use crate::state::RoundOutcome;

/// Side to report to the AMM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinningSide {
    Yes,
    No,
}

/// Up, Down or Tie from two observed prices, compared exactly across exponents.
///
/// Example: open 97_000.00 and close 97_000.01 (both expo -2) give `RoundOutcome::Up`.
pub fn outcome_from_prices(open: &ObservedPrice, close: &ObservedPrice) -> Result<RoundOutcome> {
    let ordering = compare_prices(ScaledPrice::from(close), ScaledPrice::from(open))?;
    Ok(match ordering {
        Ordering::Greater => RoundOutcome::Up,
        Ordering::Less => RoundOutcome::Down,
        Ordering::Equal => RoundOutcome::Tie,
    })
}

/// Final outcome, or an error when it is too early to tell.
/// Both observations decide; a missing one makes the round Void once the capture
/// deadline has passed.
///
/// Example: `settle_outcome(Some(&open), Some(&close), now, end_ts, deadline)`.
pub fn settle_outcome(
    open: Option<&ObservedPrice>,
    close: Option<&ObservedPrice>,
    now: i64,
    end_ts: i64,
    deadline: i64,
) -> Result<RoundOutcome> {
    ensure(now >= end_ts, PredictError::RoundNotEnded, || {
        format!("now={now} end_ts={end_ts}, expected now >= end_ts")
    })?;
    if let (Some(open), Some(close)) = (open, close) {
        return outcome_from_prices(open, close);
    }
    ensure(now > deadline, PredictError::ObservationPending, || {
        format!("open present={} close present={} now={now} deadline={deadline}, expected both or now > deadline", open.is_some(), close.is_some())
    })?;
    Ok(RoundOutcome::Void)
}

/// YES only for a proven Up.
///
/// Example: `winning_side_for(RoundOutcome::Tie) == Ok(WinningSide::No)`.
pub fn winning_side_for(outcome: RoundOutcome) -> Result<WinningSide> {
    match outcome {
        RoundOutcome::Up => Ok(WinningSide::Yes),
        RoundOutcome::Down | RoundOutcome::Tie | RoundOutcome::Void => Ok(WinningSide::No),
        RoundOutcome::Pending => {
            msg!("outcome={outcome:?}: expected Up, Down, Tie or Void");
            err!(PredictError::OutcomeNotFinal)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(mantissa: i64, expo: i32) -> ObservedPrice {
        ObservedPrice {
            price: mantissa,
            conf: 0,
            expo,
            publish_time: 1,
            prev_publish_time: 0,
        }
    }

    #[test]
    fn higher_close_is_up() {
        assert_eq!(
            outcome_from_prices(&price(9_700_000, -2), &price(9_700_001, -2)).unwrap(),
            RoundOutcome::Up
        );
    }

    #[test]
    fn lower_close_is_down() {
        assert_eq!(
            outcome_from_prices(&price(9_700_000, -2), &price(9_699_999, -2)).unwrap(),
            RoundOutcome::Down
        );
    }

    #[test]
    fn equal_value_with_other_exponent_is_tie() {
        assert_eq!(
            outcome_from_prices(&price(970, -1), &price(9_700, -2)).unwrap(),
            RoundOutcome::Tie
        );
    }

    #[test]
    fn settle_refuses_before_the_end() {
        let (open, close) = (price(1, 0), price(2, 0));
        let result = settle_outcome(Some(&open), Some(&close), 899, 900, 1_020);
        assert_eq!(result.unwrap_err(), PredictError::RoundNotEnded.into());
    }

    #[test]
    fn settle_with_both_observations_needs_no_grace() {
        let (open, close) = (price(1, 0), price(2, 0));
        assert_eq!(
            settle_outcome(Some(&open), Some(&close), 900, 900, 1_020).unwrap(),
            RoundOutcome::Up
        );
    }

    #[test]
    fn settle_waits_for_a_missing_observation_until_the_deadline() {
        let open = price(1, 0);
        let result = settle_outcome(Some(&open), None, 1_020, 900, 1_020);
        assert_eq!(result.unwrap_err(), PredictError::ObservationPending.into());
    }

    #[test]
    fn settle_voids_after_the_deadline() {
        let close = price(1, 0);
        assert_eq!(
            settle_outcome(None, Some(&close), 1_021, 900, 1_020).unwrap(),
            RoundOutcome::Void
        );
        assert_eq!(
            settle_outcome(None, None, 1_021, 900, 1_020).unwrap(),
            RoundOutcome::Void
        );
    }

    #[test]
    fn only_up_resolves_yes() {
        assert_eq!(
            winning_side_for(RoundOutcome::Up).unwrap(),
            WinningSide::Yes
        );
        for outcome in [RoundOutcome::Down, RoundOutcome::Tie, RoundOutcome::Void] {
            assert_eq!(winning_side_for(outcome).unwrap(), WinningSide::No);
        }
    }

    #[test]
    fn pending_has_no_side() {
        assert_eq!(
            winning_side_for(RoundOutcome::Pending).unwrap_err(),
            PredictError::OutcomeNotFinal.into()
        );
    }
}
