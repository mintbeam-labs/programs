//! `publish-mainnet-prices` end to end: the guards of `crate::publish_guard`, then one tick
//! per slot of `--every-secs`, on a fixed grid from the first tick. Ticks run one at a time:
//! a publication still in flight when its next slot comes makes that slot pass unused
//! (an `overrun` line says how many), so publications never overlap or queue up. Every
//! publication prints one JSON line with its cost and `tick_ms`, its duration; other
//! outcomes print a line only when they change (idle, capped…).

use std::time::Duration;

use serde_json::{json, Value};

use crate::chain::Waiter;
use crate::publish_args::PublishArgs;
use crate::publish_tick::{tick, TickDeps};

/// Ticks until `--once` ends the run or a tick must stop it; `emit` gets every printed line.
///
/// Example: `run_publisher(&deps, &args, &ThreadWaiter, &mut |line| println!("{line}"))?`.
pub fn run_publisher(
    deps: &TickDeps,
    args: &PublishArgs,
    waiter: &dyn Waiter,
    emit: &mut dyn FnMut(&Value),
) -> Result<(), String> {
    let mut last_event = String::new();
    let mut slot_ms = deps.wall.unix_ms();
    loop {
        let now_ms = timed_tick(deps, args, slot_ms, &mut last_event, emit)?;
        if args.once {
            return Ok(());
        }
        slot_ms = wait_for_next_slot(waiter, emit, slot_ms, now_ms, args.every_secs);
    }
}

/// Waits for the next free slot of the grid and returns it; slots a long tick ran over
/// pass unused, said in an `overrun` line, so publications never overlap or queue up.
fn wait_for_next_slot(
    waiter: &dyn Waiter,
    emit: &mut dyn FnMut(&Value),
    slot_ms: i64,
    now_ms: i64,
    every_secs: i64,
) -> i64 {
    let (next_ms, skipped) = next_slot(slot_ms, now_ms, every_secs);
    if skipped > 0 {
        emit(&json!({"event": "overrun", "tick_ms": now_ms - slot_ms,
            "skipped_ticks": skipped, "every_secs": every_secs}));
    }
    let pause_ms = u64::try_from(next_ms - now_ms).unwrap_or(0);
    waiter.wait(Duration::from_millis(pause_ms));
    next_ms
}

/// One tick, its line stamped with how long it took; returns the time it ended.
fn timed_tick(
    deps: &TickDeps,
    args: &PublishArgs,
    slot_ms: i64,
    last_event: &mut String,
    emit: &mut dyn FnMut(&Value),
) -> Result<i64, String> {
    let mut line = tick(deps, args)?;
    let now_ms = deps.wall.unix_ms();
    line["tick_ms"] = json!(now_ms - slot_ms);
    let event = line["event"].as_str().unwrap_or_default().to_string();
    if args.once || is_publication(&event) || event != *last_event {
        emit(&line);
    }
    *last_event = event;
    Ok(now_ms)
}

fn is_publication(event: &str) -> bool {
    matches!(event, "published" | "failed")
}

/// The first slot of the grid `slot_ms + k × every_secs` not yet begun at `now_ms`, and how
/// many slots began while the tick ran: those are skipped, never run late.
///
/// Example: `next_slot(0, 20_000, 15) == (30_000, 1)`.
pub fn next_slot(slot_ms: i64, now_ms: i64, every_secs: i64) -> (i64, u64) {
    let every_ms = every_secs * 1_000;
    let passed = (now_ms - slot_ms - 1).max(0) / every_ms;
    let next_ms = slot_ms + (passed + 1) * every_ms;
    (next_ms, u64::try_from(passed).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_tick_waits_for_its_next_slot() {
        assert_eq!(next_slot(0, 4_000, 15), (15_000, 0));
        assert_eq!(
            next_slot(0, 15_000, 15),
            (15_000, 0),
            "ended right at the slot"
        );
    }

    #[test]
    fn slots_passed_during_a_long_tick_are_skipped_not_queued() {
        assert_eq!(next_slot(0, 20_000, 15), (30_000, 1));
        assert_eq!(next_slot(0, 47_000, 15), (60_000, 3));
    }

    #[test]
    fn only_publications_print_every_time() {
        assert!(is_publication("published") && is_publication("failed"));
        assert!(!is_publication("idle") && !is_publication("capped"));
    }
}
