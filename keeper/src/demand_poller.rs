//! Asks the demand endpoint at most once per [`DEMAND_POLL_INTERVAL_MS`] and answers "is
//! this series wanted now?" from the latest answer. The answer is judged again on the
//! keeper's wall clock at every call, so a deadline passing between two polls stops the
//! opening at once, and a failed poll replaces any earlier answer: no stale "wanted".

use std::cell::RefCell;

use crate::demand_answer::{demand_verdict_at, receive_demand, DemandAnswer, DemandVerdict};
use crate::demand_client::DemandClient;
use crate::wall_clock::WallClock;

/// One small GET per series every 15 s.
pub const DEMAND_POLL_INTERVAL_MS: i64 = 15_000;

/// The latest answer, and the wall-clock time it was asked for.
type Received = (i64, Result<DemandAnswer, DemandVerdict>);

/// Demand for one series.
pub struct DemandPoller<'a> {
    client: &'a dyn DemandClient,
    clock: &'a dyn WallClock,
    label: String,
    latest: RefCell<Option<Received>>,
}

impl<'a> DemandPoller<'a> {
    /// Example: `DemandPoller::new(&client, &SystemWallClock, "BTC/USD:300")`.
    pub fn new(client: &'a dyn DemandClient, clock: &'a dyn WallClock, label: &str) -> Self {
        DemandPoller {
            client,
            clock,
            label: label.to_string(),
            latest: RefCell::new(None),
        }
    }

    /// Poll if the last answer is due for renewal, then judge it now.
    ///
    /// Example: `if poller.verdict().is_wanted() { open… }`.
    pub fn verdict(&self) -> DemandVerdict {
        let now_ms = self.clock.unix_ms();
        if self.poll_due(now_ms) {
            let fetched = self.client.demand_body();
            let received = receive_demand(fetched, &self.label, now_ms);
            self.latest.replace(Some((now_ms, received)));
        }
        let latest = self.latest.borrow();
        let (_, received) = latest.as_ref().expect("polled above when empty");
        demand_verdict_at(received, now_ms)
    }

    /// Due when nothing was asked yet, the interval has passed, or the clock went back.
    fn poll_due(&self, now_ms: i64) -> bool {
        match self.latest.borrow().as_ref() {
            None => true,
            Some((asked_ms, _)) => {
                now_ms < *asked_ms || now_ms - asked_ms >= DEMAND_POLL_INTERVAL_MS
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demand_client::ScriptedDemand;
    use crate::hermes_client::FetchError;
    use crate::wall_clock::SteppedWallClock;

    const LABEL: &str = "BTC/USD:300";
    const START: i64 = 1_796_760_000_000;

    fn wanted_until(server_ms: i64, until_ms: i64) -> String {
        format!(
            r#"{{"serverMs": {server_ms}, "series": {{"{LABEL}": {{"wantedUntilMs": {until_ms}}}}}}}"#
        )
    }

    #[test]
    fn one_request_per_interval_and_the_deadline_is_judged_at_every_call() {
        let client = ScriptedDemand::default().then_body(&wanted_until(START, START + 10_000));
        let clock = SteppedWallClock::at(START);
        let poller = DemandPoller::new(&client, &clock, LABEL);
        assert!(poller.verdict().is_wanted());
        clock.advance(9_999);
        assert!(poller.verdict().is_wanted());
        clock.advance(1);
        assert_eq!(poller.verdict().kind(), "expired", "between two polls");
        assert_eq!(client.requests.get(), 1);
    }

    #[test]
    fn a_failed_poll_replaces_an_earlier_wanted_answer() {
        let client = ScriptedDemand::default()
            .then_body(&wanted_until(START, START + 600_000))
            .then_error(FetchError::Transport("refused".into()));
        let clock = SteppedWallClock::at(START);
        let poller = DemandPoller::new(&client, &clock, LABEL);
        assert!(poller.verdict().is_wanted());
        clock.advance(DEMAND_POLL_INTERVAL_MS);
        assert_eq!(poller.verdict().kind(), "unreachable");
        assert_eq!(client.requests.get(), 2);
    }

    #[test]
    fn a_clock_that_goes_back_asks_again() {
        let client = ScriptedDemand::default()
            .then_body(&wanted_until(START, START + 600_000))
            .then_body(&wanted_until(START - 5_000, START + 600_000));
        let clock = SteppedWallClock::at(START);
        let poller = DemandPoller::new(&client, &clock, LABEL);
        poller.verdict();
        clock.advance(-5_000);
        assert!(poller.verdict().is_wanted());
        assert_eq!(client.requests.get(), 2);
    }
}
