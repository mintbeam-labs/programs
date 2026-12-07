//! Pure timing rules of round windows. Callers pass `now`.

use anchor_lang::prelude::*;
use mintbeam_feeds::guard::ensure;

use crate::constants::AMM_MIN_DURATION_SECS;
use crate::errors::PredictError;
use crate::state::RoundOutcome;

/// End of the window that starts at `start_ts`.
///
/// Example: `window_end(1_796_567_100, 300) == Ok(1_796_567_400)`.
pub fn window_end(start_ts: i64, window_secs: u32) -> Result<i64> {
    start_ts
        .checked_add(i64::from(window_secs))
        .ok_or_else(|| error!(PredictError::ArithmeticOverflow))
}

/// Windows sit on a fixed grid: `start_ts` is a positive multiple of the length.
///
/// Example: `check_window_alignment(1_796_567_100, 300)` is `Ok(())`; `…_101` fails.
pub fn check_window_alignment(start_ts: i64, window_secs: u32) -> Result<()> {
    let aligned = window_secs > 0 && start_ts > 0 && start_ts % i64::from(window_secs) == 0;
    ensure(aligned, PredictError::WindowNotAligned, || {
        format!("start_ts={start_ts} window_secs={window_secs}, expected start_ts > 0 and a multiple of window_secs")
    })
}

/// A round is opened before it starts, not too far ahead, and late enough for
/// the AMM rule `end_ts > now + 300`. With a 300 s window that rule is exactly
/// `now < start_ts`.
///
/// Example: `check_open_timing(now, now + 1, now + 301, 3_600)` is `Ok(())`.
pub fn check_open_timing(
    now: i64,
    start_ts: i64,
    end_ts: i64,
    max_open_ahead_secs: u32,
) -> Result<()> {
    ensure(start_ts > now, PredictError::RoundAlreadyStarted, || {
        format!("start_ts={start_ts} now={now}, expected start_ts > now")
    })?;
    let lead = start_ts - now;
    ensure(
        lead <= i64::from(max_open_ahead_secs),
        PredictError::RoundTooFarAhead,
        || format!("start_ts - now = {lead}s, expected <= {max_open_ahead_secs}s"),
    )?;
    let earliest_end = now.saturating_add(AMM_MIN_DURATION_SECS);
    ensure(
        end_ts > earliest_end,
        PredictError::AmmDurationTooShort,
        || format!("end_ts={end_ts} now={now}, expected end_ts > now + {AMM_MIN_DURATION_SECS}"),
    )
}

/// Last second at which observations of a round are accepted.
///
/// Example: `capture_deadline(900, 120) == Ok(1_020)`.
pub fn capture_deadline(end_ts: i64, void_grace_secs: u32) -> Result<i64> {
    end_ts
        .checked_add(i64::from(void_grace_secs))
        .ok_or_else(|| error!(PredictError::ArithmeticOverflow))
}

/// Example: `check_capture_open(1_020, 1_020)` is `Ok(())`; `check_capture_open(1_021, 1_020)` fails.
pub fn check_capture_open(now: i64, deadline: i64) -> Result<()> {
    ensure(now <= deadline, PredictError::CaptureDeadlinePassed, || {
        format!("now={now} deadline={deadline}, expected now <= deadline")
    })
}

/// A round may be closed once it has a final outcome and `retention_secs` have
/// passed since `resolved_at`.
///
/// Example: `check_round_closable(RoundOutcome::Up, 900, 420, 1_320)` is `Ok(())`; at 1_319 it fails.
pub fn check_round_closable(
    outcome: RoundOutcome,
    resolved_at: i64,
    retention_secs: u32,
    now: i64,
) -> Result<()> {
    ensure(
        outcome != RoundOutcome::Pending,
        PredictError::RoundNotResolved,
        || format!("outcome={outcome:?}, expected Up, Down, Tie or Void"),
    )?;
    let closable_at = resolved_at
        .checked_add(i64::from(retention_secs))
        .ok_or_else(|| error!(PredictError::ArithmeticOverflow))?;
    ensure(
        now >= closable_at,
        PredictError::RetentionNotElapsed,
        || {
            format!("now={now} resolved_at={resolved_at} retention_secs={retention_secs}, expected now >= {closable_at}")
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_567_000;

    #[test]
    fn window_end_adds_the_length() {
        assert_eq!(window_end(1_796_567_100, 300).unwrap(), 1_796_567_400);
    }

    #[test]
    fn window_end_detects_overflow() {
        assert_eq!(
            window_end(i64::MAX, 1).unwrap_err(),
            PredictError::ArithmeticOverflow.into()
        );
    }

    #[test]
    fn alignment_accepts_grid_starts_only() {
        assert!(check_window_alignment(1_796_567_100, 300).is_ok());
        assert_eq!(
            check_window_alignment(1_796_567_101, 300).unwrap_err(),
            PredictError::WindowNotAligned.into()
        );
        assert_eq!(
            check_window_alignment(0, 300).unwrap_err(),
            PredictError::WindowNotAligned.into()
        );
    }

    #[test]
    fn five_minute_round_opened_one_second_early_satisfies_the_amm() {
        assert!(check_open_timing(NOW, NOW + 1, NOW + 301, 3_600).is_ok());
    }

    #[test]
    fn five_minute_round_opened_at_its_start_is_refused() {
        let result = check_open_timing(NOW, NOW, NOW + 300, 3_600);
        assert_eq!(
            result.unwrap_err(),
            PredictError::RoundAlreadyStarted.into()
        );
    }

    #[test]
    fn ten_windows_ahead_fits_a_one_hour_lead() {
        let start = NOW + 10 * 300;
        assert!(check_open_timing(NOW, start, start + 300, 3_600).is_ok());
        let too_far = NOW + 13 * 300;
        assert_eq!(
            check_open_timing(NOW, too_far, too_far + 300, 3_600).unwrap_err(),
            PredictError::RoundTooFarAhead.into()
        );
    }

    #[test]
    fn one_minute_window_must_open_more_than_four_minutes_ahead() {
        // end = start + 60 must exceed now + 300, so start > now + 240.
        assert_eq!(
            check_open_timing(NOW, NOW + 240, NOW + 300, 3_600).unwrap_err(),
            PredictError::AmmDurationTooShort.into()
        );
        assert!(check_open_timing(NOW, NOW + 241, NOW + 301, 3_600).is_ok());
    }

    #[test]
    fn capture_deadline_adds_the_grace() {
        assert_eq!(capture_deadline(900, 120).unwrap(), 1_020);
    }

    #[test]
    fn a_round_closes_from_the_retention_second_on() {
        assert!(check_round_closable(RoundOutcome::Void, 900, 420, 1_320).is_ok());
        assert_eq!(
            check_round_closable(RoundOutcome::Up, 900, 420, 1_319).unwrap_err(),
            PredictError::RetentionNotElapsed.into()
        );
    }

    #[test]
    fn a_pending_round_never_closes() {
        assert_eq!(
            check_round_closable(RoundOutcome::Pending, 0, 420, i64::MAX).unwrap_err(),
            PredictError::RoundNotResolved.into()
        );
    }

    #[test]
    fn capture_is_open_through_the_deadline_second() {
        assert!(check_capture_open(1_020, 1_020).is_ok());
        assert_eq!(
            check_capture_open(1_021, 1_020).unwrap_err(),
            PredictError::CaptureDeadlinePassed.into()
        );
    }
}
