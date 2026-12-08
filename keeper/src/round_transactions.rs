//! The instructions of each round action, built from a series context and the chain
//! snapshot the action was planned from. Pure: no network, no signing.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::FeedLimits;
use mintbeam_predict::RoundBoundary;
use solana_instruction::Instruction;

use crate::feed_id::FeedId;
use crate::instructions::amm::deposit_liquidity_ix;
use crate::instructions::predict::{
    amm_market_addresses, capture_ix, close_round_ix, open_round_ix, resolve_round_ix,
    round_address, CaptureKeys, CloseRoundKeys, ObservationToClose, OpenRoundKeys,
};
use crate::instructions::pyth_receiver::reclaim_rent_ix;
use crate::instructions::token::{
    compute_limit_ix, create_token_account_ix, mint_to_ix, transfer_ix,
};
use crate::instructions::wormhole::close_encoded_vaa_ix;
use crate::round_snapshot::{RoundFacts, SeriesFacts, SeriesSnapshot};

/// Compute budget of `open_round` (about 170k units) plus the first deposit (about 430k).
pub const OPEN_AND_SEED_UNITS: u32 = 1_000_000;
/// Compute budget of a first deposit alone.
pub const SEED_UNITS: u32 = 600_000;

/// What the keeper knows about one series it runs.
#[derive(Clone, Debug)]
pub struct SeriesContext {
    /// `SYMBOL:WINDOW`, for logs.
    pub label: String,
    pub facts: SeriesFacts,
    pub keeper: Pubkey,
    pub keeper_collateral: Pubkey,
    /// The Pyth feed id and limits pinned in the series' `FeedConfig`.
    pub pyth_feed_id: FeedId,
    pub limits: FeedLimits,
}

/// Example: `fund_authority_instruction(&ctx, 30_000_000)`.
pub fn fund_authority_instruction(ctx: &SeriesContext, lamports: u64) -> Instruction {
    transfer_ix(&ctx.keeper, &ctx.facts.market_authority, lamports)
}

/// Create the keeper's collateral account if needed, then mint `amount` into it.
///
/// Example: `mint_collateral_instructions(&ctx, 200_000_000)`.
pub fn mint_collateral_instructions(ctx: &SeriesContext, amount: u64) -> Vec<Instruction> {
    let mint = ctx.facts.collateral_mint;
    vec![
        create_token_account_ix(&ctx.keeper, &ctx.keeper, &mint),
        mint_to_ix(&mint, &ctx.keeper_collateral, &ctx.keeper, amount),
    ]
}

/// `open_round` and the first liquidity deposit, atomically: a round never exists
/// without the keeper's liquidity unless someone else opened it.
///
/// Example: `open_and_seed_instructions(&ctx, 1_200, market_id, 100_000_000)`.
pub fn open_and_seed_instructions(
    ctx: &SeriesContext,
    start_ts: i64,
    market_id: u64,
    seed: u64,
) -> Vec<Instruction> {
    let keys = OpenRoundKeys {
        keeper: ctx.keeper,
        series: ctx.facts.address,
        feed: ctx.facts.feed,
        collateral_mint: ctx.facts.collateral_mint,
        market_authority: ctx.facts.market_authority,
    };
    vec![
        compute_limit_ix(OPEN_AND_SEED_UNITS),
        open_round_ix(&keys, start_ts, market_id),
        deposit_instruction(ctx, market_id, seed),
    ]
}

/// Example: `seed_instructions(&ctx, &round, 100_000_000)`.
pub fn seed_instructions(ctx: &SeriesContext, round: &RoundFacts, seed: u64) -> Vec<Instruction> {
    vec![
        compute_limit_ix(SEED_UNITS),
        deposit_instruction(ctx, round.amm_market_id, seed),
    ]
}

fn deposit_instruction(ctx: &SeriesContext, market_id: u64, seed: u64) -> Instruction {
    let amm = amm_market_addresses(market_id);
    deposit_liquidity_ix(
        &ctx.keeper,
        &amm,
        &ctx.facts.collateral_mint,
        &ctx.keeper_collateral,
        seed,
    )
}

/// Capture `boundary` of the round at `start_ts`, reading `price_source` if the
/// observation does not exist yet.
///
/// Example: `capture_instruction(&ctx, 1_200, RoundBoundary::Open, price_update)`.
pub fn capture_instruction(
    ctx: &SeriesContext,
    start_ts: i64,
    boundary: RoundBoundary,
    price_source: Pubkey,
) -> Instruction {
    let keys = CaptureKeys {
        payer: ctx.keeper,
        series: ctx.facts.address,
        market_authority: ctx.facts.market_authority,
        round: round_address(&ctx.facts.address, start_ts),
        feed: ctx.facts.feed,
        price_source,
    };
    let window = i64::from(ctx.facts.window_secs);
    let boundary_ts = match boundary {
        RoundBoundary::Open => start_ts,
        RoundBoundary::Close => start_ts + window,
    };
    capture_ix(&keys, boundary, boundary_ts)
}

/// Example: `resolve_instruction(&ctx, &round)`.
pub fn resolve_instruction(ctx: &SeriesContext, round: &RoundFacts) -> Instruction {
    let market = amm_market_addresses(round.amm_market_id).market;
    resolve_round_ix(
        &ctx.facts.address,
        &round.address,
        &ctx.facts.market_authority,
        &market,
    )
}

/// `close_round` with every captured observation, as the program requires. An
/// observation already closed is passed anyway (the program skips it); its payer is
/// then a placeholder.
///
/// Example: `close_instruction(&ctx, &round, &snapshot)`.
pub fn close_instruction(
    ctx: &SeriesContext,
    round: &RoundFacts,
    snapshot: &SeriesSnapshot,
) -> Instruction {
    let to_close = |captured: Option<Pubkey>, boundary_ts: i64| {
        let observation = captured?;
        let facts = snapshot.boundary(boundary_ts).and_then(|b| b.observation);
        let rent_payer = facts.map_or(ctx.keeper, |f| f.rent_payer);
        Some(ObservationToClose {
            observation,
            rent_payer,
        })
    };
    close_round_ix(&CloseRoundKeys {
        series: ctx.facts.address,
        round: round.address,
        rent_payer: round.rent_payer,
        open: to_close(round.open, round.start_ts),
        close: to_close(round.close, round.end_ts),
    })
}

/// Reclaim the price update and close the encoded VAA a posting left, as present.
///
/// Example: `reclaim_instructions(&keeper, Some(price_update), None)`.
pub fn reclaim_instructions(
    keeper: &Pubkey,
    price_update: Option<Pubkey>,
    encoded_vaa: Option<Pubkey>,
) -> Vec<Instruction> {
    let reclaim = price_update.map(|account| reclaim_rent_ix(keeper, &account));
    let close = encoded_vaa.map(|account| close_encoded_vaa_ix(keeper, &account));
    reclaim.into_iter().chain(close).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mintbeam_predict::RoundOutcome;

    use crate::round_snapshot::{BoundaryFacts, ObservationFacts};

    fn context() -> SeriesContext {
        let address = Pubkey::new_unique();
        SeriesContext {
            label: "BTC/USD:300".into(),
            facts: SeriesFacts {
                address,
                feed: Pubkey::new_unique(),
                collateral_mint: Pubkey::new_unique(),
                market_authority: Pubkey::new_unique(),
                window_secs: 300,
                max_open_ahead_secs: 3_600,
                void_grace_secs: 120,
                retention_secs: 420,
            },
            keeper: Pubkey::new_unique(),
            keeper_collateral: Pubkey::new_unique(),
            pyth_feed_id: FeedId([1; 32]),
            limits: crate::config::FEED_LIMITS,
        }
    }

    fn round(ctx: &SeriesContext) -> RoundFacts {
        RoundFacts {
            address: round_address(&ctx.facts.address, 1_200),
            start_ts: 1_200,
            end_ts: 1_500,
            open: Some(Pubkey::new_unique()),
            close: None,
            outcome: RoundOutcome::Void,
            resolved_at: 1_621,
            amm_market_id: 9,
            rent_payer: ctx.keeper,
            keeper_seeded: true,
        }
    }

    fn mentions(instruction: &Instruction, account: &Pubkey) -> bool {
        instruction
            .accounts
            .iter()
            .any(|meta| meta.pubkey == *account)
    }

    #[test]
    fn open_and_seed_share_one_transaction_with_a_raised_compute_limit() {
        let ctx = context();
        let instructions = open_and_seed_instructions(&ctx, 1_200, 9, 100_000_000);
        assert_eq!(instructions.len(), 3);
        assert_eq!(instructions[1].program_id, mintbeam_predict::ID);
        let market = amm_market_addresses(9).market;
        assert!(mentions(&instructions[1], &market) && mentions(&instructions[2], &market));
        assert!(mentions(&instructions[2], &ctx.keeper_collateral));
    }

    #[test]
    fn a_close_capture_targets_the_round_end() {
        let ctx = context();
        let price_update = Pubkey::new_unique();
        let capture = capture_instruction(&ctx, 1_200, RoundBoundary::Close, price_update);
        let observation = crate::instructions::feeds::observation_address(&ctx.facts.feed, 1_500);
        assert!(
            mentions(&capture, &observation),
            "the close observation sits at start + window"
        );
        assert!(mentions(&capture, &price_update));
    }

    #[test]
    fn close_passes_each_captured_observation_with_its_payer() {
        let ctx = context();
        let round = round(&ctx);
        let payer = Pubkey::new_unique();
        let facts = ObservationFacts {
            address: round.open.unwrap(),
            rent_payer: payer,
        };
        let boundary = BoundaryFacts {
            boundary_ts: 1_200,
            observation: Some(facts),
            price_update_posted: false,
            encoded_vaa_exists: false,
        };
        let snapshot = SeriesSnapshot {
            series: ctx.facts.clone(),
            rounds: vec![round.clone()],
            boundaries: vec![boundary],
            free_market_ids: vec![],
            market_authority_lamports: 0,
            keeper_collateral: 0,
            keeper_lamports: 0,
        };
        let close = close_instruction(&ctx, &round, &snapshot);
        assert!(mentions(&close, &round.open.unwrap()) && mentions(&close, &payer));
    }

    #[test]
    fn reclaim_builds_only_what_is_present() {
        let keeper = Pubkey::new_unique();
        assert_eq!(reclaim_instructions(&keeper, None, None).len(), 0);
        let both = reclaim_instructions(
            &keeper,
            Some(Pubkey::new_unique()),
            Some(Pubkey::new_unique()),
        );
        assert_eq!(both[0].program_id, pyth_solana_receiver_sdk::ID);
        assert_eq!(
            both[1].program_id,
            crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID
        );
    }

    #[test]
    fn collateral_minting_creates_the_account_first() {
        let ctx = context();
        let instructions = mint_collateral_instructions(&ctx, 5);
        assert_eq!(instructions.len(), 2);
        assert!(mentions(&instructions[1], &ctx.keeper_collateral));
        assert!(mentions(
            &fund_authority_instruction(&ctx, 1),
            &ctx.facts.market_authority
        ));
    }
}
