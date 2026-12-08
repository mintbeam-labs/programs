//! The opening side of one tick: gathers what the gate reads (demand, the rounds opened in
//! the last day, the payer's balance), asks [`open_allowance`], and writes one JSON line
//! when opening pauses, changes reason or resumes, never one per tick.

use std::cell::RefCell;

use serde_json::json;

use crate::action_log::{ActionEntry, ActionLog};
use crate::demand_poller::DemandPoller;
use crate::open_gate::{open_allowance, GateFacts, OpenPause, SpendingBounds};
use crate::open_ledger::OpenLedger;
use crate::round_planner::OpenAllowance;
use crate::round_snapshot::SeriesSnapshot;

/// Decides each tick's [`OpenAllowance`] for one series.
pub struct OpenControl<'a> {
    /// `None` without a demand URL.
    pub demand: Option<&'a DemandPoller<'a>>,
    pub bounds: SpendingBounds,
    pub ledger: OpenLedger,
    pub log: &'a dyn ActionLog,
    /// `SYMBOL:WINDOW`, for the log line.
    pub series: String,
    /// Kind of the state last logged (`open` or a pause kind); empty before the first tick.
    last_logged: RefCell<String>,
}

impl<'a> OpenControl<'a> {
    /// Example: `OpenControl::new(Some(&poller), bounds, ledger, &log, "BTC/USD:300")`.
    pub fn new(
        demand: Option<&'a DemandPoller<'a>>,
        bounds: SpendingBounds,
        ledger: OpenLedger,
        log: &'a dyn ActionLog,
        series: &str,
    ) -> Self {
        OpenControl {
            demand,
            bounds,
            ledger,
            log,
            series: series.to_string(),
            last_logged: RefCell::new(String::new()),
        }
    }

    /// What this tick may open, given its snapshot and the cost of one open.
    ///
    /// Example: `let allowance = control.allowance(&snapshot, now, limits.open_cost);`
    pub fn allowance(&self, snapshot: &SeriesSnapshot, now: i64, open_cost: u64) -> OpenAllowance {
        self.ledger.note_rounds(snapshot, now);
        let facts = GateFacts {
            demand: self.demand.map(DemandPoller::verdict),
            opened_in_day: self.ledger.opened_in_day(now),
            payer_lamports: snapshot.keeper_lamports,
            open_cost,
        };
        let outcome = open_allowance(&facts, &self.bounds);
        self.log_change(&outcome, now);
        outcome.unwrap_or(OpenAllowance::SETTLE_ONLY)
    }

    fn log_change(&self, outcome: &Result<OpenAllowance, OpenPause>, now: i64) {
        let kind = outcome
            .as_ref()
            .map_or_else(OpenPause::kind, |_| "open".to_string());
        if *self.last_logged.borrow() == kind {
            return;
        }
        self.log.record(&gate_entry(outcome, &self.series, now));
        self.last_logged.replace(kind);
    }
}

/// The log line of a gate outcome: status `open` or `paused`, the reason and its numbers.
///
/// Example: `log.record(&gate_entry(&outcome, "BTC/USD:300", now));`
pub fn gate_entry(
    outcome: &Result<OpenAllowance, OpenPause>,
    series: &str,
    now: i64,
) -> ActionEntry {
    let (status, detail, measured) = match outcome {
        Ok(allowance) => (
            "open",
            "opening allowed".to_string(),
            json!({ "opens_allowed": allowance.opens }),
        ),
        Err(pause) => ("paused", pause.describe(), pause.measured()),
    };
    ActionEntry {
        chain_time: now,
        action: "open_gate",
        series: series.to_string(),
        status,
        detail: Some(detail),
        measured: Some(measured),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    use crate::action_log::MemoryLog;
    use crate::round_snapshot::SeriesFacts;

    const FLOOR: u64 = 250_000_000;
    const OPEN_COST: u64 = 30_000_000;

    fn snapshot(keeper_lamports: u64) -> SeriesSnapshot {
        let series = SeriesFacts {
            address: Pubkey::new_unique(),
            feed: Pubkey::new_unique(),
            collateral_mint: Pubkey::new_unique(),
            market_authority: Pubkey::new_unique(),
            window_secs: 300,
            max_open_ahead_secs: 3_600,
            void_grace_secs: 120,
            retention_secs: 420,
        };
        SeriesSnapshot {
            series,
            rounds: vec![],
            boundaries: vec![],
            free_market_ids: vec![],
            market_authority_lamports: 0,
            keeper_collateral: 0,
            keeper_lamports,
        }
    }

    fn control<'a>(log: &'a MemoryLog, max: u32, ledger: OpenLedger) -> OpenControl<'a> {
        let bounds = SpendingBounds {
            max_opens_per_day: max,
            balance_floor_lamports: FLOOR,
        };
        OpenControl::new(None, bounds, ledger, log, "BTC/USD:300")
    }

    fn statuses(log: &MemoryLog) -> Vec<(&'static str, String)> {
        let entries = log.entries.borrow();
        let line = |e: &ActionEntry| (e.status, e.detail.clone().unwrap_or_default());
        entries.iter().map(line).collect()
    }

    #[test]
    fn the_floor_pauses_once_and_the_resume_is_logged_once() {
        let log = MemoryLog::default();
        let control = control(&log, 24, OpenLedger::default());
        let rich = snapshot(FLOOR + 2 * OPEN_COST);
        assert_eq!(control.allowance(&rich, 1_000, OPEN_COST).opens, 2);
        let poor = snapshot(FLOOR + OPEN_COST - 1);
        assert_eq!(
            control.allowance(&poor, 1_002, OPEN_COST),
            OpenAllowance::SETTLE_ONLY
        );
        control.allowance(&poor, 1_004, OPEN_COST);
        control.allowance(&rich, 1_006, OPEN_COST);
        let lines = statuses(&log);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0].0, "open");
        assert_eq!(lines[1].0, "paused");
        assert!(
            lines[1].1.contains("payer holds 279999999 lamports"),
            "{}",
            lines[1].1
        );
        assert_eq!(lines[2].0, "open");
    }

    #[test]
    fn the_daily_cap_counts_rounds_from_the_ledger() {
        let log = MemoryLog::default();
        let ledger = OpenLedger::with_starts(vec![900, 1_200]);
        let control = control(&log, 2, ledger);
        let allowance = control.allowance(&snapshot(10 * FLOOR), 1_000, OPEN_COST);
        assert_eq!(allowance, OpenAllowance::SETTLE_ONLY);
        let entry = &log.entries.borrow()[0];
        assert_eq!((entry.action, entry.status), ("open_gate", "paused"));
        assert_eq!(entry.measured.as_ref().unwrap()["opened_in_day"], 2);
    }
}
