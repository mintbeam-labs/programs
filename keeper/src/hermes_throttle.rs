//! How soon to ask Hermes again after a refusal. An optimisation only: the decision to
//! post comes from chain state; this just keeps a refused boundary from costing one
//! request per tick (the plan and its rate limits are unknown).

use std::cell::RefCell;
use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::errors::FeedsError;

use crate::boundary_fetch::Refusal;
use crate::hermes_client::FetchError;

/// Seconds before retrying, or `None` when the signed update for this boundary can
/// never pass (it is fixed once published: lag, confidence and interval do not change).
///
/// Example: `retry_after_secs(&refusal) == Some(30)` for HTTP 429.
pub fn retry_after_secs(refusal: &Refusal) -> Option<i64> {
    match refusal {
        Refusal::Fetch(FetchError::Status { code: 429, .. }) => Some(30),
        Refusal::Fetch(FetchError::Status { code: 404, .. }) => Some(3),
        Refusal::Fetch(_) => Some(5),
        Refusal::BoundaryRule {
            error: FeedsError::PublishTimeInFuture,
            ..
        } => Some(2),
        _ => None,
    }
}

/// Per (feed, boundary): the chain time before which Hermes is not asked again.
#[derive(Default)]
pub struct PostThrottle {
    next_try: RefCell<HashMap<(Pubkey, i64), i64>>,
}

impl PostThrottle {
    /// Example: `if throttle.allows(&feed, 1_500, now) { fetch… }`.
    pub fn allows(&self, feed: &Pubkey, boundary_ts: i64, now: i64) -> bool {
        let next = self.next_try.borrow().get(&(*feed, boundary_ts)).copied();
        next.is_none_or(|next| now >= next)
    }

    /// Example: `throttle.note_refusal(&feed, 1_500, &refusal, now)`.
    pub fn note_refusal(&self, feed: &Pubkey, boundary_ts: i64, refusal: &Refusal, now: i64) {
        let next = retry_after_secs(refusal).map_or(i64::MAX, |delay| now + delay);
        self.next_try
            .borrow_mut()
            .insert((*feed, boundary_ts), next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mintbeam_feeds::ObservedPrice;

    fn rule(error: FeedsError) -> Refusal {
        let observed = ObservedPrice {
            price: 1,
            conf: 0,
            expo: 0,
            publish_time: 0,
            prev_publish_time: 0,
        };
        Refusal::BoundaryRule {
            error,
            boundary: 1_500,
            observed,
        }
    }

    #[test]
    fn transient_refusals_retry_and_fixed_ones_do_not() {
        let status = |code| {
            Refusal::Fetch(FetchError::Status {
                code,
                url: String::new(),
            })
        };
        assert_eq!(retry_after_secs(&status(429)), Some(30));
        assert_eq!(retry_after_secs(&status(404)), Some(3));
        assert_eq!(
            retry_after_secs(&rule(FeedsError::PublishTimeInFuture)),
            Some(2)
        );
        assert_eq!(
            retry_after_secs(&rule(FeedsError::BoundaryLagTooLarge)),
            None
        );
    }

    #[test]
    fn the_throttle_holds_a_boundary_until_its_retry_time() {
        let (throttle, feed) = (PostThrottle::default(), Pubkey::new_unique());
        assert!(throttle.allows(&feed, 1_500, 1_502));
        throttle.note_refusal(&feed, 1_500, &rule(FeedsError::PublishTimeInFuture), 1_502);
        assert!(!throttle.allows(&feed, 1_500, 1_503));
        assert!(throttle.allows(&feed, 1_500, 1_504));
        throttle.note_refusal(&feed, 1_500, &rule(FeedsError::ConfidenceTooWide), 1_504);
        assert!(!throttle.allows(&feed, 1_500, 9_999_999));
        assert!(
            throttle.allows(&feed, 1_800, 1_504),
            "other boundaries are not held"
        );
    }
}
