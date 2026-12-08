//! Which rounds this keeper opened in the last 24 hours, for the daily open cap.
//!
//! Rounds are counted by their start, which follows their open by at most the open-ahead
//! lead, so the count can only err high: the cap never lets more through. At start-up the
//! ledger is filled from the chain: an AMM market at one of this keeper's secret-derived
//! market ids exists only if the keeper opened that round, and pm-AMM never closes
//! markets. A restart therefore does not reset the cap. Afterwards each tick's snapshot
//! adds the rounds it sees.

use std::cell::RefCell;
use std::collections::BTreeSet;

use solana_keypair::Keypair;

use crate::chain::{RpcError, SolanaRpc};
use crate::round_snapshot::{market_attempts, SeriesFacts, SeriesSnapshot};

/// The rolling window of the cap.
pub const DAY_SECS: i64 = 86_400;

/// Round starts this keeper opened, newest last.
#[derive(Debug, Default)]
pub struct OpenLedger {
    starts: RefCell<BTreeSet<i64>>,
}

impl OpenLedger {
    /// Example: `OpenLedger::with_starts(opened_round_starts(&rpc, &keeper, &facts, now, 1)?)`.
    pub fn with_starts(starts: Vec<i64>) -> Self {
        OpenLedger {
            starts: RefCell::new(starts.into_iter().collect()),
        }
    }

    /// Record the rounds `snapshot` shows and forget those older than a day.
    ///
    /// Example: `ledger.note_rounds(&snapshot, now);`
    pub fn note_rounds(&self, snapshot: &SeriesSnapshot, now: i64) {
        let mut starts = self.starts.borrow_mut();
        starts.extend(snapshot.rounds.iter().map(|round| round.start_ts));
        starts.retain(|start| *start > now - DAY_SECS);
    }

    /// Rounds that start after `now - 24 h`, upcoming ones included.
    ///
    /// Example: `ledger.opened_in_day(now) < bounds.max_opens_per_day`.
    pub fn opened_in_day(&self, now: i64) -> u32 {
        let starts = self.starts.borrow();
        let recent = starts.range(now - DAY_SECS + 1..).count();
        u32::try_from(recent).unwrap_or(u32::MAX)
    }
}

/// Grid starts from a day before `now` to `windows_ahead` windows after it whose round
/// this keeper opened, read from the AMM markets its market ids created.
///
/// Example: `opened_round_starts(&rpc, &keeper, &ctx.facts, clock.unix_now()?, 1)?`.
pub fn opened_round_starts(
    rpc: &dyn SolanaRpc,
    keeper: &Keypair,
    series: &SeriesFacts,
    now: i64,
    windows_ahead: u32,
) -> Result<Vec<i64>, RpcError> {
    let window = i64::from(series.window_secs);
    let first = (now - DAY_SECS).div_euclid(window) + 1;
    let last = now.div_euclid(window) + 1 + i64::from(windows_ahead);
    let starts: Vec<i64> = (first..=last).map(|index| index * window).collect();
    let attempts: Vec<_> = starts
        .iter()
        .map(|start| market_attempts(keeper, &series.address, *start))
        .collect();
    let markets: Vec<_> = attempts.iter().flatten().map(|(_, m)| *m).collect();
    let found = rpc.accounts(&markets)?;
    let per_start = found.chunks(attempts.first().map_or(1, Vec::len).max(1));
    let opened = starts.iter().zip(per_start);
    Ok(opened
        .filter(|(_, markets)| markets.iter().any(Option::is_some))
        .map(|(start, _)| *start)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    use crate::chain::fakes::FakeSolanaRpc;
    use crate::chain::ChainAccount;
    use crate::instructions::predict::amm_market_addresses;
    use crate::posting_keys::market_id_candidate;
    use crate::round_snapshot::RoundFacts;

    const NOW: i64 = 1_796_760_000;

    fn series() -> SeriesFacts {
        SeriesFacts {
            address: Pubkey::new_unique(),
            feed: Pubkey::new_unique(),
            collateral_mint: Pubkey::new_unique(),
            market_authority: Pubkey::new_unique(),
            window_secs: 300,
            max_open_ahead_secs: 3_600,
            void_grace_secs: 120,
            retention_secs: 420,
        }
    }

    fn market_at(rpc: &FakeSolanaRpc, keeper: &Keypair, series: &SeriesFacts, start: i64) {
        let id = market_id_candidate(keeper, &series.address, start, 1);
        let account = ChainAccount {
            lamports: 1,
            owner: mintbeam_predict::pm_amm::ID,
            data: vec![],
        };
        rpc.put(amm_market_addresses(id).market, account);
    }

    #[test]
    fn the_count_covers_starts_after_one_day_ago_including_upcoming_ones() {
        let ledger = OpenLedger::with_starts(vec![NOW - DAY_SECS, NOW - DAY_SECS + 300, NOW + 300]);
        assert_eq!(ledger.opened_in_day(NOW), 2);
        assert_eq!(OpenLedger::default().opened_in_day(NOW), 0);
    }

    #[test]
    fn rounds_seen_on_chain_are_added_and_old_ones_forgotten() {
        let ledger = OpenLedger::with_starts(vec![NOW - 2 * DAY_SECS]);
        let snapshot = SeriesSnapshot {
            series: series(),
            rounds: vec![round_at(NOW + 300), round_at(NOW + 300)],
            boundaries: vec![],
            free_market_ids: vec![],
            market_authority_lamports: 0,
            keeper_collateral: 0,
            keeper_lamports: 0,
        };
        ledger.note_rounds(&snapshot, NOW);
        assert_eq!(ledger.opened_in_day(NOW), 1);
        assert_eq!(ledger.starts.borrow().len(), 1, "the old start is gone");
    }

    #[test]
    fn a_restart_finds_the_rounds_it_opened_from_their_amm_markets() {
        let (rpc, keeper, series) = (FakeSolanaRpc::default(), Keypair::new(), series());
        let grid = NOW - NOW % 300;
        for start in [grid - DAY_SECS, grid - 600, grid + 300] {
            market_at(&rpc, &keeper, &series, start);
        }
        let other_keeper = Keypair::new();
        market_at(&rpc, &other_keeper, &series, grid - 300);
        let found = opened_round_starts(&rpc, &keeper, &series, NOW, 1).unwrap();
        assert_eq!(found, vec![grid - 600, grid + 300]);
    }

    fn round_at(start_ts: i64) -> RoundFacts {
        RoundFacts {
            address: Pubkey::new_unique(),
            start_ts,
            end_ts: start_ts + 300,
            open: None,
            close: None,
            outcome: mintbeam_predict::RoundOutcome::Pending,
            resolved_at: 0,
            amm_market_id: 1,
            rent_payer: Pubkey::new_unique(),
            keeper_seeded: true,
        }
    }
}
