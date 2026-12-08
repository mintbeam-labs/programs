//! A dry run of demand mode, with no transaction and no network: the planner's decisions
//! over a scripted demand timeline. The series is wanted, then the visitor leaves, then the
//! demand URL goes down, then demand comes back. The keeper opens the next window only
//! while the series is wanted, and it keeps posting, resolving and closing throughout.
//!
//! Run with `-- --nocapture` to print one JSON line per step.

use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::action_log::MemoryLog;
use mintbeam_keeper::demand_client::ScriptedDemand;
use mintbeam_keeper::demand_poller::DemandPoller;
use mintbeam_keeper::hermes_client::FetchError;
use mintbeam_keeper::open_control::OpenControl;
use mintbeam_keeper::open_gate::SpendingBounds;
use mintbeam_keeper::open_ledger::OpenLedger;
use mintbeam_keeper::round_executor::action_target;
use mintbeam_keeper::round_planner::{plan_series, PlanLimits, RoundAction};
use mintbeam_keeper::round_snapshot::{
    BoundaryFacts, ObservationFacts, RoundFacts, SeriesFacts, SeriesSnapshot,
};
use mintbeam_keeper::wall_clock::{SteppedWallClock, WallClock};
use mintbeam_predict::RoundOutcome;
use serde_json::json;

const LABEL: &str = "BTC/USD:300";
const WINDOW: i64 = 300;
/// A grid start (a multiple of 300 s) on 2026-12-08.
const T: i64 = 1_796_760_000;

fn series() -> SeriesFacts {
    SeriesFacts {
        address: Pubkey::new_unique(),
        feed: Pubkey::new_unique(),
        collateral_mint: Pubkey::new_unique(),
        market_authority: Pubkey::new_unique(),
        window_secs: WINDOW as u32,
        max_open_ahead_secs: 3_600,
        void_grace_secs: 120,
        retention_secs: 420,
    }
}

/// Demand mode's default: one window ahead.
fn limits() -> PlanLimits {
    PlanLimits {
        windows_ahead: 1,
        seed_amount: 100_000_000,
        open_cost: 30_000_000,
        authority_reserve: 890_880,
        post_delay_secs: 2,
    }
}

fn round(start_ts: i64, open: bool, close: bool) -> RoundFacts {
    let observed = |yes: bool| yes.then(Pubkey::new_unique);
    RoundFacts {
        address: Pubkey::new_unique(),
        start_ts,
        end_ts: start_ts + WINDOW,
        open: observed(open),
        close: observed(close),
        outcome: RoundOutcome::Pending,
        resolved_at: 0,
        amm_market_id: start_ts as u64,
        rent_payer: Pubkey::new_unique(),
        keeper_seeded: true,
    }
}

fn resolved(start_ts: i64, resolved_at: i64) -> RoundFacts {
    RoundFacts {
        outcome: RoundOutcome::Up,
        resolved_at,
        ..round(start_ts, true, true)
    }
}

fn boundary(boundary_ts: i64, observed: bool) -> BoundaryFacts {
    let observation = observed.then(|| ObservationFacts {
        address: Pubkey::new_unique(),
        rent_payer: Pubkey::new_unique(),
    });
    BoundaryFacts {
        boundary_ts,
        observation,
        price_update_posted: false,
        encoded_vaa_exists: false,
    }
}

/// A funded series with `rounds` and `boundaries`, and a free market id for every start.
fn chain(rounds: Vec<RoundFacts>, boundaries: Vec<BoundaryFacts>) -> SeriesSnapshot {
    SeriesSnapshot {
        series: series(),
        rounds,
        boundaries,
        free_market_ids: (0..8).map(|i| (T + i * WINDOW, 1_000 + i as u64)).collect(),
        market_authority_lamports: 10_000_000_000,
        keeper_collateral: 10_000_000_000,
        keeper_lamports: 1_664_768_942,
    }
}

fn wanted_until(server_ms: i64, until_ms: i64) -> String {
    let series = json!({ LABEL: { "wantedUntilMs": until_ms } });
    json!({ "serverMs": server_ms, "series": series }).to_string()
}

fn names(actions: &[RoundAction]) -> Vec<String> {
    let name = |action: &RoundAction| {
        let (name, round, boundary) = action_target(action);
        let at = round.or(boundary).map(|ts| format!("@T+{}", ts - T));
        format!("{name}{}", at.unwrap_or_default())
    };
    actions.iter().map(name).collect()
}

/// One step: move both clocks to chain time `now`, plan, print and return the names.
fn step(
    opening: &OpenControl,
    wall: &SteppedWallClock,
    snapshot: &SeriesSnapshot,
    now: i64,
) -> Vec<String> {
    wall.advance(now * 1_000 - wall.unix_ms());
    let allowance = opening.allowance(snapshot, now, limits().open_cost);
    let planned = names(&plan_series(snapshot, now, &limits(), allowance));
    let line = json!({ "chain_time": format!("T+{}", now - T), "opens_allowed": allowance.opens, "planned": planned });
    println!("{line}");
    planned
}

#[test]
fn rounds_open_only_while_wanted_and_settling_never_stops() {
    let at = |offset: i64| (T + offset) * 1_000;
    let client = ScriptedDemand::default()
        .then_body(&wanted_until(at(100), at(250)))
        .then_body(&json!({ "serverMs": at(302), "series": {} }).to_string())
        .then_error(FetchError::Transport("connection refused".into()))
        .then_body(&wanted_until(at(730), at(1_200)));
    let wall = SteppedWallClock::at(at(0));
    let poller = DemandPoller::new(&client, &wall, LABEL);
    let log = MemoryLog::default();
    let bounds = SpendingBounds {
        max_opens_per_day: 24,
        balance_floor_lamports: 250_000_000,
    };
    let opening = OpenControl::new(Some(&poller), bounds, OpenLedger::default(), &log, LABEL);

    // Wanted at T+100, inside the window of T: only the next window, T+300, can open.
    let running = chain(vec![round(T, true, false)], vec![boundary(T, true)]);
    let planned = step(&opening, &wall, &running, T + 100);
    assert_eq!(planned, vec!["open_round@T+300"]);

    // T+302, the visitor has left: no open of T+600, but the boundary at T+300 is posted
    // for both the round that ends there and the one that starts there.
    let left = chain(
        vec![round(T, true, false), round(T + 300, false, false)],
        vec![boundary(T + 300, false)],
    );
    let planned = step(&opening, &wall, &left, T + 302);
    assert_eq!(planned, vec!["post_price@T+300"]);

    // T+610, the demand URL is down: no open of T+900, but the close of T+300 is posted.
    let down = chain(
        vec![resolved(T, T + 305), round(T + 300, true, false)],
        vec![boundary(T + 600, false)],
    );
    let planned = step(&opening, &wall, &down, T + 610);
    assert_eq!(planned, vec!["post_price@T+600"]);

    // T+730, wanted again: T+900 opens, T+300 resolves, and T closes (retention over).
    let back = chain(
        vec![resolved(T, T + 305), round(T + 300, true, true)],
        vec![boundary(T + 600, true)],
    );
    let planned = step(&opening, &wall, &back, T + 730);
    let expected = ["open_round@T+900", "resolve@T+300", "close_round@T+0"];
    assert_eq!(planned, expected);

    let gate: Vec<String> = log
        .entries
        .borrow()
        .iter()
        .map(|entry| {
            format!(
                "{} {}",
                entry.status,
                entry.detail.clone().unwrap_or_default()
            )
        })
        .collect();
    for line in &gate {
        println!("{}", json!({ "open_gate": line }));
    }
    assert_eq!(gate.len(), 4, "one line per change: {gate:?}");
    assert!(gate[1].starts_with("paused not opening: the demand answer does not name this series"));
    assert!(gate[2].starts_with("paused not opening: demand URL unreachable: connection refused"));
    assert!(gate[3].starts_with("open"));
    assert_eq!(
        client.requests.get(),
        4,
        "one GET per step, all 15 s or more apart"
    );
}
