//! Events logged through `emit!` ("Program data:" lines). They are the off-chain
//! record of accounts this program closes, and of creator fees paid out.

use anchor_lang::prelude::*;

use crate::state::{CapturedObservation, RoundOutcome};

/// A round's final facts, logged by `close_round` before any account is closed.
#[event]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundClosed {
    pub series: Pubkey,
    pub round: Pubkey,
    pub feed: Pubkey,
    pub start_ts: i64,
    pub end_ts: i64,
    pub amm_market: Pubkey,
    pub amm_market_id: u64,
    pub open: Option<CapturedObservation>,
    pub close: Option<CapturedObservation>,
    pub outcome: RoundOutcome,
    pub resolved_at: i64,
    pub closed_at: i64,
    /// Receives the round account's lamports when the instruction ends.
    pub rent_payer: Pubkey,
    pub rent_returned: u64,
}

/// Creator fees moved from a market-authority token account to the series destination.
#[event]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatorFeesWithdrawn {
    pub series: Pubkey,
    pub fee_account: Pubkey,
    pub fee_destination: Pubkey,
    pub amount: u64,
}
