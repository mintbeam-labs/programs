//! The round loop's decisions: a pure function of one series' chain state and the
//! chain clock, returning the next actions. Nothing here touches the network, so a
//! crashed keeper, a restarted one and a second one running beside it all decide the
//! same thing from the same chain.

use mintbeam_predict::{RoundBoundary, RoundOutcome};

use crate::round_snapshot::{BoundaryFacts, RoundFacts, SeriesSnapshot};

/// pm-AMM `MIN_DURATION_SECS`: a market must end more than this after it is created.
pub const AMM_MIN_DURATION_SECS: i64 = 300;

/// One step for the executor. Every step is safe to repeat: the program refuses a
/// second open, post or capture, and the next plan sees what the first one did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoundAction {
    /// Top up the market authority PDA, which pays the AMM accounts of each open.
    FundMarketAuthority {
        lamports: u64,
    },
    /// Mint test collateral to the keeper for the first deposits.
    MintCollateral {
        amount: u64,
    },
    /// `open_round` plus the first liquidity deposit, in one transaction.
    OpenRound {
        start_ts: i64,
        market_id: u64,
    },
    /// First deposit into a round that exists without the keeper's liquidity.
    SeedRound {
        start_ts: i64,
    },
    /// Fetch the signed update for the boundary and post it through the Pyth receiver.
    PostPrice {
        boundary_ts: i64,
    },
    /// Store the boundary's observation in the round.
    Capture {
        start_ts: i64,
        boundary: RoundBoundary,
    },
    /// Close what a posting left behind once nobody needs it.
    ReclaimPosting {
        boundary_ts: i64,
        price_update: bool,
        encoded_vaa: bool,
    },
    Resolve {
        start_ts: i64,
    },
    CloseRound {
        start_ts: i64,
    },
}

/// Knobs of the loop that the chain does not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanLimits {
    /// Windows kept open ahead of the current one.
    pub windows_ahead: u32,
    /// First deposit of each market, in collateral base units.
    pub seed_amount: u64,
    /// Lamports the market authority pays per open (AMM rent plus Metaplex fees).
    pub open_cost: u64,
    /// Lamports the market authority must keep (rent-exempt minimum of an empty account).
    pub authority_reserve: u64,
    /// Seconds after a boundary before asking Hermes, so the update exists.
    pub post_delay_secs: i64,
}

/// How far one tick may grow the series: at most `opens` new rounds, and whether it may
/// seed rounds that lack the keeper's deposit. Demand and the spending bounds decide it
/// (`open_gate`); settling what exists (post, capture, resolve, close, reclaim) never
/// depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenAllowance {
    pub opens: u32,
    pub seeds: bool,
}

impl OpenAllowance {
    /// No limit: every window ahead the program accepts is opened.
    pub const UNLIMITED: OpenAllowance = OpenAllowance {
        opens: u32::MAX,
        seeds: true,
    };
    /// Nothing new, settle only.
    pub const SETTLE_ONLY: OpenAllowance = OpenAllowance {
        opens: 0,
        seeds: false,
    };
}

/// Every action for one series at chain time `now`, in execution order.
///
/// Example: `plan_series(&snapshot, clock.unix_now()?, &limits, OpenAllowance::UNLIMITED)`.
pub fn plan_series(
    snapshot: &SeriesSnapshot,
    now: i64,
    limits: &PlanLimits,
    allowance: OpenAllowance,
) -> Vec<RoundAction> {
    let mut actions = plan_growth(snapshot, now, limits, allowance);
    actions.extend(plan_boundaries(snapshot, now, limits.post_delay_secs));
    actions.extend(plan_resolutions(snapshot, now));
    actions.extend(plan_closes(snapshot, now));
    actions
}

/// Opens and seeds within `allowance`, preceded by the funding and collateral they need.
fn plan_growth(
    snapshot: &SeriesSnapshot,
    now: i64,
    limits: &PlanLimits,
    allowance: OpenAllowance,
) -> Vec<RoundAction> {
    let mut opens = plan_opens(snapshot, now, limits.windows_ahead);
    opens.truncate(usize::try_from(allowance.opens).unwrap_or(usize::MAX));
    let seeds = match allowance.seeds {
        true => plan_seeds(snapshot, now),
        false => Vec::new(),
    };
    let deposits = (opens.len() + seeds.len()) as u64;
    let mut actions: Vec<RoundAction> = authority_top_up(snapshot, opens.len() as u64, limits)
        .into_iter()
        .chain(collateral_top_up(snapshot, deposits, limits))
        .collect();
    actions.extend(opens);
    actions.extend(seeds);
    actions
}

/// Grid starts of the next `windows_ahead` rounds after `now`.
///
/// Example: `upcoming_starts(1_000, 300, 2) == vec![1_200, 1_500]`.
pub fn upcoming_starts(now: i64, window_secs: u32, windows_ahead: u32) -> Vec<i64> {
    let window = i64::from(window_secs);
    let first = (now.div_euclid(window) + 1) * window;
    (0..i64::from(windows_ahead))
        .map(|i| first + i * window)
        .collect()
}

/// The program's open rule: in the future, within `max_open_ahead`, and the AMM's
/// minimum duration.
///
/// Example: `may_open(1_200, 1_500, 1_000, 3_600)`.
pub fn may_open(start_ts: i64, end_ts: i64, now: i64, max_open_ahead_secs: u32) -> bool {
    start_ts > now
        && start_ts - now <= i64::from(max_open_ahead_secs)
        && end_ts > now + AMM_MIN_DURATION_SECS
}

fn plan_opens(snapshot: &SeriesSnapshot, now: i64, windows_ahead: u32) -> Vec<RoundAction> {
    let window = i64::from(snapshot.series.window_secs);
    upcoming_starts(now, snapshot.series.window_secs, windows_ahead)
        .into_iter()
        .filter(|start| snapshot.round(*start).is_none())
        .filter(|start| {
            may_open(
                *start,
                start + window,
                now,
                snapshot.series.max_open_ahead_secs,
            )
        })
        .filter_map(|start_ts| {
            let market_id = snapshot.free_market_id(start_ts)?;
            Some(RoundAction::OpenRound {
                start_ts,
                market_id,
            })
        })
        .collect()
}

/// Lamports the market authority lacks for `opens` opens, keeping its reserve.
fn authority_top_up(
    snapshot: &SeriesSnapshot,
    opens: u64,
    limits: &PlanLimits,
) -> Option<RoundAction> {
    let needed = limits.authority_reserve + opens * limits.open_cost;
    let held = snapshot.market_authority_lamports;
    (opens > 0 && held < needed).then(|| RoundAction::FundMarketAuthority {
        lamports: needed - held,
    })
}

/// Collateral the keeper lacks for `deposits` first deposits.
fn collateral_top_up(
    snapshot: &SeriesSnapshot,
    deposits: u64,
    limits: &PlanLimits,
) -> Option<RoundAction> {
    let needed = deposits * limits.seed_amount;
    let held = snapshot.keeper_collateral;
    (held < needed).then(|| RoundAction::MintCollateral {
        amount: needed - held,
    })
}

fn plan_seeds(snapshot: &SeriesSnapshot, now: i64) -> Vec<RoundAction> {
    snapshot
        .rounds
        .iter()
        .filter(|r| !r.keeper_seeded && r.outcome == RoundOutcome::Pending && now < r.start_ts)
        .map(|r| RoundAction::SeedRound {
            start_ts: r.start_ts,
        })
        .collect()
}

/// A round still waiting for the observation of `boundary_ts`, within its capture deadline.
fn round_needs(
    round: &RoundFacts,
    boundary_ts: i64,
    now: i64,
    grace: u32,
) -> Option<RoundBoundary> {
    if round.outcome != RoundOutcome::Pending || now > round.end_ts + i64::from(grace) {
        return None;
    }
    if round.start_ts == boundary_ts && round.open.is_none() {
        return Some(RoundBoundary::Open);
    }
    (round.end_ts == boundary_ts && round.close.is_none()).then_some(RoundBoundary::Close)
}

fn plan_boundaries(snapshot: &SeriesSnapshot, now: i64, post_delay_secs: i64) -> Vec<RoundAction> {
    snapshot
        .boundaries
        .iter()
        .filter(|b| now >= b.boundary_ts)
        .flat_map(|b| plan_boundary(snapshot, b, now, post_delay_secs))
        .collect()
}

/// Post, capture or reclaim for one boundary, from what exists on chain.
fn plan_boundary(
    snapshot: &SeriesSnapshot,
    facts: &BoundaryFacts,
    now: i64,
    delay: i64,
) -> Vec<RoundAction> {
    let grace = snapshot.series.void_grace_secs;
    let waiting: Vec<(i64, RoundBoundary)> = snapshot
        .rounds
        .iter()
        .filter_map(|r| round_needs(r, facts.boundary_ts, now, grace).map(|b| (r.start_ts, b)))
        .collect();
    if waiting.is_empty() {
        return reclaim_leftovers(facts).into_iter().collect();
    }
    if facts.observation.is_none() && !facts.price_update_posted {
        let due = now >= facts.boundary_ts + delay;
        return due
            .then_some(RoundAction::PostPrice {
                boundary_ts: facts.boundary_ts,
            })
            .into_iter()
            .collect();
    }
    let captures = waiting
        .into_iter()
        .map(|(start_ts, boundary)| RoundAction::Capture { start_ts, boundary });
    let leftovers = facts.observation.and(reclaim_leftovers(facts));
    captures.chain(leftovers).collect()
}

fn reclaim_leftovers(facts: &BoundaryFacts) -> Option<RoundAction> {
    let any = facts.price_update_posted || facts.encoded_vaa_exists;
    any.then_some(RoundAction::ReclaimPosting {
        boundary_ts: facts.boundary_ts,
        price_update: facts.price_update_posted,
        encoded_vaa: facts.encoded_vaa_exists,
    })
}

/// The program's resolve rule as the keeper waits for it: after the end, once both
/// observations exist, or once the grace has passed (then the round resolves Void).
///
/// Example: `ready_to_resolve(&round, now, 120)`.
pub fn ready_to_resolve(round: &RoundFacts, now: i64, void_grace_secs: u32) -> bool {
    if round.outcome != RoundOutcome::Pending || now < round.end_ts {
        return false;
    }
    let both = round.open.is_some() && round.close.is_some();
    both || now > round.end_ts + i64::from(void_grace_secs)
}

fn plan_resolutions(snapshot: &SeriesSnapshot, now: i64) -> Vec<RoundAction> {
    let grace = snapshot.series.void_grace_secs;
    snapshot
        .rounds
        .iter()
        .filter(|r| ready_to_resolve(r, now, grace))
        .map(|r| RoundAction::Resolve {
            start_ts: r.start_ts,
        })
        .collect()
}

fn plan_closes(snapshot: &SeriesSnapshot, now: i64) -> Vec<RoundAction> {
    let retention = i64::from(snapshot.series.retention_secs);
    snapshot
        .rounds
        .iter()
        .filter(|r| r.outcome != RoundOutcome::Pending && now >= r.resolved_at + retention)
        .map(|r| RoundAction::CloseRound {
            start_ts: r.start_ts,
        })
        .collect()
}

#[cfg(test)]
#[path = "round_planner_tests.rs"]
mod tests;
