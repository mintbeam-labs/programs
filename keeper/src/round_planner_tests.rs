//! Decisions of the round loop, one rule per test, including the retry cases: a step
//! already done, half done, or done by someone else.

use super::*;
use anchor_lang::prelude::Pubkey;

use crate::round_snapshot::{ObservationFacts, SeriesFacts};

const WINDOW: i64 = 300;
const GRACE: u32 = 120;
const RETENTION: u32 = 420;

fn limits() -> PlanLimits {
    PlanLimits {
        windows_ahead: 2,
        seed_amount: 100_000_000,
        open_cost: 30_000_000,
        authority_reserve: 890_880,
        post_delay_secs: 2,
    }
}

fn series() -> SeriesFacts {
    SeriesFacts {
        address: Pubkey::new_unique(),
        feed: Pubkey::new_unique(),
        collateral_mint: Pubkey::new_unique(),
        market_authority: Pubkey::new_unique(),
        window_secs: WINDOW as u32,
        max_open_ahead_secs: 3_600,
        void_grace_secs: GRACE,
        retention_secs: RETENTION,
    }
}

/// A funded series with no rounds, a free market id for every start and no boundaries.
fn empty_snapshot() -> SeriesSnapshot {
    SeriesSnapshot {
        series: series(),
        rounds: vec![],
        boundaries: vec![],
        free_market_ids: (0..40).map(|i| (i * WINDOW, 1_000 + i as u64)).collect(),
        market_authority_lamports: 10_000_000_000,
        keeper_collateral: 10_000_000_000,
        keeper_lamports: 10_000_000_000,
    }
}

fn round(start_ts: i64) -> RoundFacts {
    RoundFacts {
        address: Pubkey::new_unique(),
        start_ts,
        end_ts: start_ts + WINDOW,
        open: None,
        close: None,
        outcome: RoundOutcome::Pending,
        resolved_at: 0,
        amm_market_id: start_ts as u64,
        rent_payer: Pubkey::new_unique(),
        keeper_seeded: true,
    }
}

fn boundary(boundary_ts: i64) -> BoundaryFacts {
    BoundaryFacts {
        boundary_ts,
        observation: None,
        price_update_posted: false,
        encoded_vaa_exists: false,
    }
}

fn observed(boundary_ts: i64) -> BoundaryFacts {
    let observation = ObservationFacts {
        address: Pubkey::new_unique(),
        rent_payer: Pubkey::new_unique(),
    };
    BoundaryFacts {
        observation: Some(observation),
        ..boundary(boundary_ts)
    }
}

fn with(rounds: Vec<RoundFacts>, boundaries: Vec<BoundaryFacts>) -> SeriesSnapshot {
    SeriesSnapshot {
        rounds,
        boundaries,
        free_market_ids: vec![],
        ..empty_snapshot()
    }
}

fn plan(snapshot: &SeriesSnapshot, now: i64) -> Vec<RoundAction> {
    plan_series(snapshot, now, &limits(), OpenAllowance::UNLIMITED)
}

#[test]
fn upcoming_starts_are_the_next_grid_points() {
    assert_eq!(upcoming_starts(1_000, 300, 2), vec![1_200, 1_500]);
    assert_eq!(upcoming_starts(1_200, 300, 1), vec![1_500]);
}

#[test]
fn may_open_follows_the_program_rule() {
    assert!(may_open(1_200, 1_500, 1_000, 3_600));
    assert!(
        !may_open(1_200, 1_500, 1_200, 3_600),
        "start must be in the future"
    );
    assert!(
        !may_open(9_000, 9_300, 1_000, 3_600),
        "beyond max_open_ahead"
    );
    assert!(
        !may_open(1_200, 1_260, 1_000, 3_600),
        "AMM minimum duration"
    );
}

#[test]
fn an_empty_series_opens_the_next_windows() {
    let actions = plan(&empty_snapshot(), 1_000);
    let opens = vec![
        RoundAction::OpenRound {
            start_ts: 1_200,
            market_id: 1_004,
        },
        RoundAction::OpenRound {
            start_ts: 1_500,
            market_id: 1_005,
        },
    ];
    assert_eq!(actions, opens);
}

#[test]
fn an_open_already_done_is_not_repeated() {
    let snapshot = with(vec![round(1_200), round(1_500)], vec![]);
    assert!(plan(&snapshot, 1_000).is_empty());
}

#[test]
fn an_open_done_by_someone_else_without_our_deposit_gets_seeded_before_start() {
    let unseeded = RoundFacts {
        keeper_seeded: false,
        ..round(1_200)
    };
    let snapshot = with(vec![unseeded.clone(), round(1_500)], vec![]);
    assert_eq!(
        plan(&snapshot, 1_000),
        vec![RoundAction::SeedRound { start_ts: 1_200 }]
    );
    let started = with(vec![unseeded, round(1_500)], vec![]);
    assert!(plan(&started, 1_250)
        .iter()
        .all(|a| !matches!(a, RoundAction::SeedRound { .. })));
}

#[test]
fn no_free_market_id_means_no_open_this_tick() {
    let snapshot = SeriesSnapshot {
        free_market_ids: vec![],
        ..empty_snapshot()
    };
    assert!(plan(&snapshot, 1_000).is_empty());
}

#[test]
fn opens_are_preceded_by_funding_and_collateral_when_short() {
    let snapshot = SeriesSnapshot {
        market_authority_lamports: 890_880 + 10_000_000,
        keeper_collateral: 50_000_000,
        ..empty_snapshot()
    };
    let actions = plan(&snapshot, 1_000);
    assert_eq!(
        actions[0],
        RoundAction::FundMarketAuthority {
            lamports: 50_000_000
        }
    );
    assert_eq!(
        actions[1],
        RoundAction::MintCollateral {
            amount: 150_000_000
        }
    );
    assert_eq!(actions.len(), 4);
}

#[test]
fn a_boundary_is_posted_once_its_update_can_exist() {
    let snapshot = with(
        vec![round(1_200), round(1_500), round(1_800)],
        vec![boundary(1_500)],
    );
    assert!(!plan(&snapshot, 1_501).contains(&RoundAction::PostPrice { boundary_ts: 1_500 }));
    assert!(plan(&snapshot, 1_502).contains(&RoundAction::PostPrice { boundary_ts: 1_500 }));
}

#[test]
fn a_posted_price_is_captured_by_both_neighbours() {
    let posted = BoundaryFacts {
        price_update_posted: true,
        ..boundary(1_500)
    };
    let snapshot = with(vec![round(1_200), round(1_500), round(1_800)], vec![posted]);
    let actions = plan(&snapshot, 1_503);
    assert!(actions.contains(&RoundAction::Capture {
        start_ts: 1_200,
        boundary: RoundBoundary::Close
    }));
    assert!(actions.contains(&RoundAction::Capture {
        start_ts: 1_500,
        boundary: RoundBoundary::Open
    }));
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RoundAction::PostPrice { .. })));
}

#[test]
fn a_half_done_posting_is_finished_by_posting_again() {
    let half = BoundaryFacts {
        encoded_vaa_exists: true,
        ..boundary(1_500)
    };
    let snapshot = with(vec![round(1_500), round(1_800)], vec![half]);
    assert!(plan(&snapshot, 1_503).contains(&RoundAction::PostPrice { boundary_ts: 1_500 }));
}

#[test]
fn an_observation_recorded_by_someone_else_is_captured_without_posting() {
    let snapshot = with(vec![round(1_500), round(1_800)], vec![observed(1_500)]);
    let actions = plan(&snapshot, 1_503);
    assert_eq!(
        actions,
        vec![RoundAction::Capture {
            start_ts: 1_500,
            boundary: RoundBoundary::Open
        }]
    );
}

#[test]
fn a_capture_already_done_is_not_repeated_and_the_posting_is_reclaimed() {
    let mut done = round(1_500);
    done.open = Some(Pubkey::new_unique());
    let leftover = BoundaryFacts {
        price_update_posted: true,
        ..observed(1_500)
    };
    let snapshot = with(vec![done, round(1_800)], vec![leftover]);
    let reclaim = RoundAction::ReclaimPosting {
        boundary_ts: 1_500,
        price_update: true,
        encoded_vaa: false,
    };
    assert_eq!(plan(&snapshot, 1_503), vec![reclaim]);
}

#[test]
fn captures_come_before_reclaiming_a_posting_still_on_chain() {
    let leftover = BoundaryFacts {
        price_update_posted: true,
        encoded_vaa_exists: true,
        ..observed(1_500)
    };
    let snapshot = with(vec![round(1_500), round(1_800)], vec![leftover]);
    let actions = plan(&snapshot, 1_503);
    assert_eq!(
        actions[0],
        RoundAction::Capture {
            start_ts: 1_500,
            boundary: RoundBoundary::Open
        }
    );
    assert!(matches!(
        actions[1],
        RoundAction::ReclaimPosting {
            price_update: true,
            encoded_vaa: true,
            ..
        }
    ));
}

#[test]
fn nothing_is_posted_after_the_capture_deadline() {
    let snapshot = with(vec![round(1_200), round(1_800)], vec![boundary(1_500)]);
    let deadline = 1_500 + i64::from(GRACE);
    assert!(plan(&snapshot, deadline).contains(&RoundAction::PostPrice { boundary_ts: 1_500 }));
    let late = plan(&snapshot, deadline + 1);
    assert!(!late.iter().any(|a| matches!(
        a,
        RoundAction::PostPrice { .. } | RoundAction::Capture { .. }
    )));
}

#[test]
fn a_posting_nobody_needs_any_more_is_reclaimed() {
    let stale = BoundaryFacts {
        price_update_posted: true,
        ..boundary(1_500)
    };
    let snapshot = with(vec![], vec![stale]);
    let reclaim = RoundAction::ReclaimPosting {
        boundary_ts: 1_500,
        price_update: true,
        encoded_vaa: false,
    };
    assert!(plan(&snapshot, 9_000).contains(&reclaim));
}

#[test]
fn a_round_resolves_once_both_observations_exist() {
    let mut full = round(1_200);
    full.open = Some(Pubkey::new_unique());
    assert!(
        !ready_to_resolve(&full, 1_550, GRACE),
        "close missing, still inside the grace"
    );
    full.close = Some(Pubkey::new_unique());
    assert!(!ready_to_resolve(&full, 1_499, GRACE), "before the end");
    assert!(ready_to_resolve(&full, 1_500, GRACE));
}

#[test]
fn a_round_without_its_boundary_price_resolves_void_after_the_grace() {
    let mut half = round(1_200);
    half.open = Some(Pubkey::new_unique());
    assert!(!ready_to_resolve(&half, 1_620, GRACE));
    assert!(ready_to_resolve(&half, 1_621, GRACE));
    let snapshot = with(vec![half], vec![]);
    assert!(plan(&snapshot, 1_621).contains(&RoundAction::Resolve { start_ts: 1_200 }));
}

#[test]
fn a_resolution_already_done_is_not_repeated() {
    let resolved = RoundFacts {
        outcome: RoundOutcome::Up,
        resolved_at: 1_500,
        ..round(1_200)
    };
    assert!(!ready_to_resolve(&resolved, 1_600, GRACE));
}

#[test]
fn a_resolved_round_closes_after_retention() {
    let resolved = RoundFacts {
        outcome: RoundOutcome::Void,
        resolved_at: 1_700,
        ..round(1_200)
    };
    let snapshot = with(vec![resolved], vec![]);
    let close = RoundAction::CloseRound { start_ts: 1_200 };
    assert!(!plan(&snapshot, 1_700 + 419).contains(&close));
    assert!(plan(&snapshot, 1_700 + 420).contains(&close));
}

#[test]
fn an_allowance_of_one_opens_only_the_nearest_window_and_funds_only_it() {
    let snapshot = SeriesSnapshot {
        market_authority_lamports: 0,
        keeper_collateral: 0,
        ..empty_snapshot()
    };
    let one = OpenAllowance {
        opens: 1,
        seeds: true,
    };
    let actions = plan_series(&snapshot, 1_000, &limits(), one);
    assert_eq!(
        actions,
        vec![
            RoundAction::FundMarketAuthority {
                lamports: 890_880 + 30_000_000
            },
            RoundAction::MintCollateral {
                amount: 100_000_000
            },
            RoundAction::OpenRound {
                start_ts: 1_200,
                market_id: 1_004
            },
        ]
    );
}

#[test]
fn settle_only_still_posts_and_closes_but_opens_and_seeds_nothing() {
    let unseeded = RoundFacts {
        keeper_seeded: false,
        ..round(1_500)
    };
    let resolved = RoundFacts {
        outcome: RoundOutcome::Up,
        resolved_at: 300,
        ..round(0)
    };
    let snapshot = SeriesSnapshot {
        free_market_ids: empty_snapshot().free_market_ids,
        ..with(vec![resolved, round(900), unseeded], vec![boundary(1_200)])
    };
    let actions = plan_series(&snapshot, 1_210, &limits(), OpenAllowance::SETTLE_ONLY);
    assert!(actions.contains(&RoundAction::PostPrice { boundary_ts: 1_200 }));
    assert!(actions.contains(&RoundAction::CloseRound { start_ts: 0 }));
    assert!(!actions.iter().any(grows), "{actions:?}");
    let open = plan_series(&snapshot, 1_210, &limits(), OpenAllowance::UNLIMITED);
    assert!(open.iter().any(grows), "the same chain grows when allowed");
}

/// An action that adds a round or liquidity, or pays ahead for one.
fn grows(action: &RoundAction) -> bool {
    matches!(
        action,
        RoundAction::OpenRound { .. }
            | RoundAction::SeedRound { .. }
            | RoundAction::FundMarketAuthority { .. }
            | RoundAction::MintCollateral { .. }
    )
}
