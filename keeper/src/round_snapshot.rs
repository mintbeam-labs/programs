//! One series' chain state as the planner sees it, read in two `getMultipleAccounts`
//! batches: rounds on the grid around `now`, the observation and posting accounts of
//! their boundaries, the market authority's balance, the keeper's collateral and the
//! keeper's own balance.

use std::collections::BTreeSet;

use anchor_lang::prelude::Pubkey;
use anchor_lang::AccountDeserialize;
use mintbeam_feeds::PriceObservation;
use mintbeam_predict::{RoundOutcome, RoundSeries, RoundWindow};
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::chain::{ChainAccount, RpcError, SolanaRpc};
use crate::instructions::amm::lp_position_address;
use crate::instructions::feeds::observation_address;
use crate::instructions::predict::{amm_market_addresses, round_address};
use crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use crate::instructions::token::{token_account_address, token_amount};
use crate::posting_keys::{market_id_candidate, posting_keypair, PostingRole};

/// Market ids tried per round before giving up for this tick (ids are global in pm-AMM,
/// so anyone may take one; ours are derived from the keeper's secret to be unguessable).
pub const MARKET_ID_ATTEMPTS: u64 = 3;
/// Extra windows scanned behind `now`, so rounds left by a stopped keeper still close.
pub const LOOKBACK_EXTRA_WINDOWS: i64 = 24;

/// The series account's fields the loop needs, plus derived addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesFacts {
    pub address: Pubkey,
    pub feed: Pubkey,
    pub collateral_mint: Pubkey,
    pub market_authority: Pubkey,
    pub window_secs: u32,
    pub max_open_ahead_secs: u32,
    pub void_grace_secs: u32,
    pub retention_secs: u32,
}

/// A round that exists on chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundFacts {
    pub address: Pubkey,
    pub start_ts: i64,
    pub end_ts: i64,
    pub open: Option<Pubkey>,
    pub close: Option<Pubkey>,
    pub outcome: RoundOutcome,
    pub resolved_at: i64,
    pub amm_market_id: u64,
    pub rent_payer: Pubkey,
    /// The keeper's LP position exists in this round's market.
    pub keeper_seeded: bool,
}

/// A recorded observation account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservationFacts {
    pub address: Pubkey,
    pub rent_payer: Pubkey,
}

/// What exists on chain for one boundary timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundaryFacts {
    pub boundary_ts: i64,
    pub observation: Option<ObservationFacts>,
    /// This keeper's price update for the boundary exists (owned by the Pyth receiver).
    pub price_update_posted: bool,
    /// This keeper's encoded VAA for the boundary exists (owned by the Wormhole receiver).
    pub encoded_vaa_exists: bool,
}

/// Everything the planner reads for one series.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesSnapshot {
    pub series: SeriesFacts,
    pub rounds: Vec<RoundFacts>,
    pub boundaries: Vec<BoundaryFacts>,
    /// First market id not taken, per grid start without a round.
    pub free_market_ids: Vec<(i64, u64)>,
    pub market_authority_lamports: u64,
    pub keeper_collateral: u64,
    /// The keeper's own balance: it pays every open, so the balance floor reads it here.
    pub keeper_lamports: u64,
}

impl SeriesSnapshot {
    /// Example: `snapshot.round(1_200).map(|r| r.outcome)`.
    pub fn round(&self, start_ts: i64) -> Option<&RoundFacts> {
        self.rounds.iter().find(|r| r.start_ts == start_ts)
    }

    /// Example: `snapshot.free_market_id(1_200) == Some(market_id_candidate(&keeper, &series, 1_200, 0))`.
    pub fn free_market_id(&self, start_ts: i64) -> Option<u64> {
        let found = self
            .free_market_ids
            .iter()
            .find(|(start, _)| *start == start_ts);
        found.map(|(_, id)| *id)
    }

    /// Example: `snapshot.boundary(900).and_then(|b| b.observation)`.
    pub fn boundary(&self, boundary_ts: i64) -> Option<&BoundaryFacts> {
        self.boundaries
            .iter()
            .find(|b| b.boundary_ts == boundary_ts)
    }
}

/// Grid starts scanned at `now`: back far enough to close finished rounds, ahead
/// to the rounds the loop opens.
///
/// Example: `scan_starts(&series, 1_000, 2).contains(&1_500)`.
pub fn scan_starts(series: &SeriesFacts, now: i64, windows_ahead: u32) -> Vec<i64> {
    let window = i64::from(series.window_secs);
    let settle = window + i64::from(series.void_grace_secs) + i64::from(series.retention_secs);
    let behind = settle.div_euclid(window) + 1 + LOOKBACK_EXTRA_WINDOWS;
    let current = now.div_euclid(window) * window;
    let ahead = i64::from(windows_ahead);
    (-behind..=ahead).map(|i| current + i * window).collect()
}

/// Decode a series account (owner and discriminator checked by Anchor).
///
/// Example: `series_facts(address, &account)?`.
pub fn series_facts(address: Pubkey, account: &ChainAccount) -> Result<SeriesFacts, String> {
    if account.owner != mintbeam_predict::ID {
        return Err(format!(
            "series {address} is owned by {}, expected {}",
            account.owner,
            mintbeam_predict::ID
        ));
    }
    let series = RoundSeries::try_deserialize(&mut &account.data[..])
        .map_err(|e| format!("series {address}: {e}, expected a RoundSeries account"))?;
    Ok(SeriesFacts {
        address,
        feed: series.feed,
        collateral_mint: series.collateral_mint,
        market_authority: crate::instructions::predict::market_authority_address(&address),
        window_secs: series.window_secs,
        max_open_ahead_secs: series.max_open_ahead_secs,
        void_grace_secs: series.void_grace_secs,
        retention_secs: series.retention_secs,
    })
}

/// A round account's facts, or `None` when the account is not a round of ours.
///
/// Example: `round_facts(address, &account)`.
pub fn round_facts(address: Pubkey, account: &ChainAccount) -> Option<RoundFacts> {
    if account.owner != mintbeam_predict::ID {
        return None;
    }
    let round = RoundWindow::try_deserialize(&mut &account.data[..]).ok()?;
    Some(RoundFacts {
        address,
        start_ts: round.start_ts,
        end_ts: round.end_ts,
        open: round.open.map(|c| c.observation),
        close: round.close.map(|c| c.observation),
        outcome: round.outcome,
        resolved_at: round.resolved_at,
        amm_market_id: round.amm_market_id,
        rent_payer: round.rent_payer,
        keeper_seeded: false,
    })
}

/// An observation account's facts, or `None` when it is not one.
///
/// Example: `observation_facts(address, &account)`.
pub fn observation_facts(address: Pubkey, account: &ChainAccount) -> Option<ObservationFacts> {
    if account.owner != mintbeam_feeds::ID {
        return None;
    }
    let observation = PriceObservation::try_deserialize(&mut &account.data[..]).ok()?;
    let rent_payer = observation.rent_payer;
    Some(ObservationFacts {
        address,
        rent_payer,
    })
}

/// Reads snapshots of one series for one keeper.
pub struct SnapshotReader<'a> {
    pub rpc: &'a dyn SolanaRpc,
    pub keeper: &'a Keypair,
    pub windows_ahead: u32,
}

impl SnapshotReader<'_> {
    /// Example: `reader.read(&series_facts, clock.unix_now()?)?`.
    pub fn read(&self, series: &SeriesFacts, now: i64) -> Result<SeriesSnapshot, RpcError> {
        let starts = scan_starts(series, now, self.windows_ahead);
        let plan = AddressPlan::new(series, &starts, self.keeper);
        let accounts = self.rpc.accounts(&plan.addresses())?;
        let mut snapshot = plan.decode(series.clone(), &accounts);
        self.mark_seeded(&mut snapshot)?;
        Ok(snapshot)
    }

    fn mark_seeded(&self, snapshot: &mut SeriesSnapshot) -> Result<(), RpcError> {
        let keeper = self.keeper.pubkey();
        let positions: Vec<Pubkey> = snapshot
            .rounds
            .iter()
            .map(|r| lp_position_address(&amm_market_addresses(r.amm_market_id).market, &keeper))
            .collect();
        let found = self.rpc.accounts(&positions)?;
        for (round, position) in snapshot.rounds.iter_mut().zip(found) {
            round.keeper_seeded = position.is_some();
        }
        Ok(())
    }
}

/// The addresses of one snapshot, in a fixed order, and how to decode the reply.
struct AddressPlan {
    starts: Vec<i64>,
    boundaries: Vec<i64>,
    /// Per boundary: observation, price update, encoded VAA.
    boundary_addresses: Vec<[Pubkey; 3]>,
    rounds: Vec<Pubkey>,
    /// Per start: the market of each attempt.
    markets: Vec<Vec<(u64, Pubkey)>>,
    /// Market authority, keeper collateral account, keeper.
    singles: [Pubkey; 3],
}

impl AddressPlan {
    fn new(series: &SeriesFacts, starts: &[i64], keeper: &Keypair) -> Self {
        let window = i64::from(series.window_secs);
        let boundaries: BTreeSet<i64> = starts.iter().flat_map(|s| [*s, s + window]).collect();
        let boundaries: Vec<i64> = boundaries.into_iter().collect();
        let boundary_addresses = boundaries
            .iter()
            .map(|t| posting_addresses(series, keeper, *t))
            .collect();
        let markets = starts
            .iter()
            .map(|s| market_attempts(keeper, &series.address, *s))
            .collect();
        let keeper_collateral = token_account_address(&keeper.pubkey(), &series.collateral_mint);
        AddressPlan {
            starts: starts.to_vec(),
            rounds: starts
                .iter()
                .map(|s| round_address(&series.address, *s))
                .collect(),
            boundary_addresses,
            boundaries,
            markets,
            singles: [series.market_authority, keeper_collateral, keeper.pubkey()],
        }
    }

    fn addresses(&self) -> Vec<Pubkey> {
        let mut all = self.singles.to_vec();
        all.extend(&self.rounds);
        all.extend(self.boundary_addresses.iter().flatten());
        all.extend(self.markets.iter().flatten().map(|(_, market)| *market));
        all
    }

    fn decode(self, series: SeriesFacts, accounts: &[Option<ChainAccount>]) -> SeriesSnapshot {
        let (singles, rest) = accounts.split_at(self.singles.len());
        let (rounds, rest) = rest.split_at(self.rounds.len());
        let (postings, markets) = rest.split_at(self.boundary_addresses.len() * 3);
        SeriesSnapshot {
            rounds: decode_rounds(&self.rounds, rounds),
            boundaries: decode_boundaries(&self.boundaries, &self.boundary_addresses, postings),
            free_market_ids: free_market_ids(&self.starts, rounds, &self.markets, markets),
            market_authority_lamports: singles[0].as_ref().map_or(0, |a| a.lamports),
            keeper_collateral: singles[1]
                .as_ref()
                .and_then(|a| token_amount(&a.data))
                .unwrap_or(0),
            keeper_lamports: singles[2].as_ref().map_or(0, |a| a.lamports),
            series,
        }
    }
}

fn posting_addresses(series: &SeriesFacts, keeper: &Keypair, boundary_ts: i64) -> [Pubkey; 3] {
    let key = |role| posting_keypair(keeper, role, &series.feed, boundary_ts).pubkey();
    [
        observation_address(&series.feed, boundary_ts),
        key(PostingRole::PriceUpdate),
        key(PostingRole::EncodedVaa),
    ]
}

/// The market id of each attempt for the round at `start_ts`, with its AMM market address.
///
/// Example: `market_attempts(&keeper, &series.address, 1_200)[0].1`.
pub(crate) fn market_attempts(
    keeper: &Keypair,
    series: &Pubkey,
    start_ts: i64,
) -> Vec<(u64, Pubkey)> {
    (0..MARKET_ID_ATTEMPTS)
        .map(|attempt| market_id_candidate(keeper, series, start_ts, attempt))
        .map(|id| (id, amm_market_addresses(id).market))
        .collect()
}

fn decode_rounds(addresses: &[Pubkey], accounts: &[Option<ChainAccount>]) -> Vec<RoundFacts> {
    addresses
        .iter()
        .zip(accounts)
        .filter_map(|(address, account)| round_facts(*address, account.as_ref()?))
        .collect()
}

fn decode_boundaries(
    boundaries: &[i64],
    addresses: &[[Pubkey; 3]],
    accounts: &[Option<ChainAccount>],
) -> Vec<BoundaryFacts> {
    let owned_by = |account: &Option<ChainAccount>, owner: Pubkey| {
        account.as_ref().is_some_and(|a| a.owner == owner)
    };
    boundaries
        .iter()
        .zip(addresses)
        .zip(accounts.chunks(3))
        .map(
            |((boundary_ts, [observation, _, _]), found)| BoundaryFacts {
                boundary_ts: *boundary_ts,
                observation: found[0]
                    .as_ref()
                    .and_then(|a| observation_facts(*observation, a)),
                price_update_posted: owned_by(&found[1], pyth_solana_receiver_sdk::ID),
                encoded_vaa_exists: owned_by(&found[2], WORMHOLE_RECEIVER_ID),
            },
        )
        .collect()
}

fn free_market_ids(
    starts: &[i64],
    rounds: &[Option<ChainAccount>],
    attempts: &[Vec<(u64, Pubkey)>],
    markets: &[Option<ChainAccount>],
) -> Vec<(i64, u64)> {
    let per_start = attempts.first().map_or(0, Vec::len);
    starts
        .iter()
        .zip(rounds)
        .zip(attempts.iter().zip(markets.chunks(per_start.max(1))))
        .filter(|((_, round), _)| round.is_none())
        .filter_map(|((start, _), (ids, found))| {
            let free = ids.iter().zip(found).find(|(_, account)| account.is_none());
            free.map(|((id, _), _)| (*start, *id))
        })
        .collect()
}

#[cfg(test)]
#[path = "round_snapshot_tests.rs"]
mod tests;
