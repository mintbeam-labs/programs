//! Carries out one planned action: builds its transactions, sends them, and logs one
//! JSON line per transaction. Never decides anything: a failure is logged and the next
//! plan, read from chain again, decides whether to retry.

use anchor_lang::prelude::Pubkey;
use serde_json::json;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::action_log::{ActionEntry, ActionLog};
use crate::boundary_fetch::fetch_boundary_update;
use crate::chain::sender::TransactionSender;
use crate::chain::SolanaRpc;
use crate::hermes_client::HermesClient;
use crate::hermes_throttle::PostThrottle;
use crate::instructions::predict::{amm_market_addresses, AmmMarketAddresses};
use crate::instructions::wormhole::{close_encoded_vaa_ix, encoded_vaa_space};
use crate::posting_keys::{posting_keypair, PostingRole};
use crate::pyth_posting::{posting_transactions, PostingKeys};
use crate::round_planner::RoundAction;
use crate::round_snapshot::SeriesSnapshot;
use crate::round_transactions::{
    capture_instruction, close_instruction, fund_authority_instruction,
    mint_collateral_instructions, open_and_seed_instructions, reclaim_instructions,
    resolve_instruction, seed_instructions, SeriesContext,
};

/// Everything an action needs besides the plan itself.
pub struct RoundExecutor<'a> {
    pub ctx: &'a SeriesContext,
    pub keeper: &'a Keypair,
    pub rpc: &'a dyn SolanaRpc,
    pub sender: &'a TransactionSender<'a>,
    pub hermes: &'a dyn HermesClient,
    pub throttle: &'a PostThrottle,
    pub log: &'a dyn ActionLog,
    pub seed_amount: u64,
}

/// A planned action's log name and the round or boundary it is about.
///
/// Example: `action_target(&RoundAction::Resolve { start_ts: 1_200 }) == ("resolve", Some(1_200), None)`.
pub fn action_target(action: &RoundAction) -> (&'static str, Option<i64>, Option<i64>) {
    match action {
        RoundAction::FundMarketAuthority { .. } => ("fund_market_authority", None, None),
        RoundAction::MintCollateral { .. } => ("mint_collateral", None, None),
        RoundAction::OpenRound { start_ts, .. } => ("open_round", Some(*start_ts), None),
        RoundAction::SeedRound { start_ts } => ("seed_round", Some(*start_ts), None),
        RoundAction::PostPrice { boundary_ts } => ("post_price", None, Some(*boundary_ts)),
        RoundAction::Capture { start_ts, .. } => ("capture", Some(*start_ts), None),
        RoundAction::ReclaimPosting { boundary_ts, .. } => {
            ("reclaim_posting", None, Some(*boundary_ts))
        }
        RoundAction::Resolve { start_ts } => ("resolve", Some(*start_ts), None),
        RoundAction::CloseRound { start_ts } => ("close_round", Some(*start_ts), None),
    }
}

impl RoundExecutor<'_> {
    /// Example: `executor.execute(&action, &snapshot, now);`
    pub fn execute(&self, action: &RoundAction, snapshot: &SeriesSnapshot, now: i64) {
        let entry = self.entry(action, now);
        match action {
            RoundAction::PostPrice { boundary_ts } => {
                self.post_price(entry, *boundary_ts, snapshot, now)
            }
            RoundAction::OpenRound { market_id, .. } => self.open_round(entry, action, *market_id),
            _ => self.send_simple(entry, action, snapshot),
        }
    }

    fn entry(&self, action: &RoundAction, now: i64) -> ActionEntry {
        let (name, round_start, boundary_ts) = action_target(action);
        let round = round_start.map(|start| {
            crate::instructions::predict::round_address(&self.ctx.facts.address, start).to_string()
        });
        ActionEntry {
            chain_time: now,
            action: name,
            series: self.ctx.label.clone(),
            round_start,
            round,
            boundary_ts,
            status: "planned",
            ..Default::default()
        }
    }

    /// Every action but the posting and the open: one transaction, keeper signs alone.
    fn send_simple(&self, entry: ActionEntry, action: &RoundAction, snapshot: &SeriesSnapshot) {
        let Some(instructions) = self.instructions_of(action, snapshot) else {
            let detail =
                format!("{action:?}: round missing from the snapshot, expected it on chain");
            return self.log.record(&ActionEntry {
                status: "skipped",
                detail: Some(detail),
                ..entry
            });
        };
        self.send_logged(entry, &instructions, &[]);
    }

    fn instructions_of(
        &self,
        action: &RoundAction,
        snapshot: &SeriesSnapshot,
    ) -> Option<Vec<Instruction>> {
        let ctx = self.ctx;
        Some(match action {
            RoundAction::FundMarketAuthority { lamports } => {
                vec![fund_authority_instruction(ctx, *lamports)]
            }
            RoundAction::MintCollateral { amount } => mint_collateral_instructions(ctx, *amount),
            RoundAction::SeedRound { start_ts } => {
                seed_instructions(ctx, snapshot.round(*start_ts)?, self.seed_amount)
            }
            RoundAction::Capture { start_ts, boundary } => {
                let boundary_ts = boundary_timestamp(snapshot.round(*start_ts)?, *boundary);
                vec![capture_instruction(
                    ctx,
                    *start_ts,
                    *boundary,
                    self.price_update(boundary_ts),
                )]
            }
            RoundAction::ReclaimPosting {
                boundary_ts,
                price_update,
                encoded_vaa,
            } => {
                let (pu, vaa) = self.posting_addresses(*boundary_ts);
                reclaim_instructions(
                    &ctx.keeper,
                    price_update.then_some(pu),
                    encoded_vaa.then_some(vaa),
                )
            }
            RoundAction::Resolve { start_ts } => {
                vec![resolve_instruction(ctx, snapshot.round(*start_ts)?)]
            }
            RoundAction::CloseRound { start_ts } => {
                vec![close_instruction(ctx, snapshot.round(*start_ts)?, snapshot)]
            }
            RoundAction::PostPrice { .. } | RoundAction::OpenRound { .. } => return None,
        })
    }

    /// `open_round` plus the first deposit; then the lamports the six AMM accounts hold.
    fn open_round(&self, entry: ActionEntry, action: &RoundAction, market_id: u64) {
        let RoundAction::OpenRound { start_ts, .. } = action else {
            return;
        };
        let instructions =
            open_and_seed_instructions(self.ctx, *start_ts, market_id, self.seed_amount);
        let mut entry = self.send_entry(entry, &instructions, &[]);
        if entry.status == "ok" {
            entry.measured = self.amm_account_lamports(market_id);
        }
        self.log.record(&entry);
    }

    fn amm_account_lamports(&self, market_id: u64) -> Option<serde_json::Value> {
        let addresses = amm_account_list(&amm_market_addresses(market_id));
        let accounts = self.rpc.accounts(&addresses).ok()?;
        let held: Vec<u64> = accounts
            .iter()
            .map(|a| a.as_ref().map_or(0, |a| a.lamports))
            .collect();
        let names = [
            "market",
            "yes_mint",
            "no_mint",
            "vault",
            "yes_metadata",
            "no_metadata",
        ];
        let each: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .zip(&held)
            .map(|(n, l)| (n.to_string(), json!(l)))
            .collect();
        Some(
            json!({ "amm_market_id": market_id, "amm_accounts_lamports": held.iter().sum::<u64>(), "each": each }),
        )
    }

    /// Fetch, pre-check and post the boundary's signed update, in two transactions.
    fn post_price(
        &self,
        entry: ActionEntry,
        boundary_ts: i64,
        snapshot: &SeriesSnapshot,
        now: i64,
    ) {
        let feed = self.ctx.facts.feed;
        if !self.throttle.allows(&feed, boundary_ts, now) {
            return;
        }
        let fetched = fetch_boundary_update(
            self.hermes,
            &self.ctx.pyth_feed_id,
            boundary_ts,
            &self.ctx.limits,
            now,
        );
        let update = match fetched {
            Ok(update) => update,
            Err(refusal) => {
                self.throttle
                    .note_refusal(&feed, boundary_ts, &refusal, now);
                let detail = Some(format!("{refusal:?}"));
                return self.log.record(&ActionEntry {
                    status: "skipped",
                    detail,
                    ..entry
                });
            }
        };
        if snapshot
            .boundary(boundary_ts)
            .is_some_and(|b| b.encoded_vaa_exists)
            && !self.discard_vaa(&entry, boundary_ts)
        {
            return;
        }
        self.post_update(
            entry,
            boundary_ts,
            &update.signed.vaa,
            &update.merkle_update,
        );
    }

    /// A leftover encoded VAA of an earlier attempt blocks a new one at the same address.
    fn discard_vaa(&self, entry: &ActionEntry, boundary_ts: i64) -> bool {
        let (_, vaa) = self.posting_addresses(boundary_ts);
        let discard = ActionEntry {
            action: "discard_encoded_vaa",
            ..entry.clone()
        };
        self.send_logged(
            discard,
            &[close_encoded_vaa_ix(&self.ctx.keeper, &vaa)],
            &[],
        ) == "ok"
    }

    fn post_update(
        &self,
        entry: ActionEntry,
        boundary_ts: i64,
        vaa: &[u8],
        update: &pythnet_sdk::wire::v1::MerklePriceUpdate,
    ) {
        let encoded = posting_keypair(
            self.keeper,
            PostingRole::EncodedVaa,
            &self.ctx.facts.feed,
            boundary_ts,
        );
        let price_update = posting_keypair(
            self.keeper,
            PostingRole::PriceUpdate,
            &self.ctx.facts.feed,
            boundary_ts,
        );
        let keys = PostingKeys {
            payer: self.ctx.keeper,
            encoded_vaa: encoded.pubkey(),
            price_update: price_update.pubkey(),
        };
        let built = self
            .rpc
            .rent_minimum(encoded_vaa_space(vaa.len()))
            .map_err(|e| e.to_string())
            .and_then(|rent| posting_transactions(&keys, vaa, update, rent));
        let posting = match built {
            Ok(posting) => posting,
            Err(detail) => {
                return self.log.record(&ActionEntry {
                    status: "failed",
                    detail: Some(detail),
                    ..entry
                })
            }
        };
        let verify = ActionEntry {
            action: "post_price_verify_vaa",
            ..entry.clone()
        };
        if self.send_logged(verify, &posting.verify, &[&encoded]) == "ok" {
            self.send_logged(entry, &posting.post, &[&price_update]);
        }
    }

    fn send_entry(
        &self,
        entry: ActionEntry,
        instructions: &[Instruction],
        extra: &[&Keypair],
    ) -> ActionEntry {
        let watched = [self.ctx.keeper, self.ctx.facts.market_authority];
        entry.with_send(&self.sender.send(instructions, extra, &watched))
    }

    /// Send, log, and return the status written.
    fn send_logged(
        &self,
        entry: ActionEntry,
        instructions: &[Instruction],
        extra: &[&Keypair],
    ) -> &'static str {
        let entry = self.send_entry(entry, instructions, extra);
        self.log.record(&entry);
        entry.status
    }

    fn price_update(&self, boundary_ts: i64) -> Pubkey {
        self.posting_addresses(boundary_ts).0
    }

    /// (price update, encoded VAA) of this keeper's posting for `boundary_ts`.
    fn posting_addresses(&self, boundary_ts: i64) -> (Pubkey, Pubkey) {
        let key =
            |role| posting_keypair(self.keeper, role, &self.ctx.facts.feed, boundary_ts).pubkey();
        (key(PostingRole::PriceUpdate), key(PostingRole::EncodedVaa))
    }
}

/// The six accounts `open_round` makes the AMM create, in log order.
///
/// Example: `amm_account_list(&amm_market_addresses(7)).len() == 6`.
pub fn amm_account_list(amm: &AmmMarketAddresses) -> Vec<Pubkey> {
    vec![
        amm.market,
        amm.yes_mint,
        amm.no_mint,
        amm.vault,
        amm.yes_metadata,
        amm.no_metadata,
    ]
}

fn boundary_timestamp(
    round: &crate::round_snapshot::RoundFacts,
    boundary: mintbeam_predict::RoundBoundary,
) -> i64 {
    match boundary {
        mintbeam_predict::RoundBoundary::Open => round.start_ts,
        mintbeam_predict::RoundBoundary::Close => round.end_ts,
    }
}

#[cfg(test)]
#[path = "round_executor_tests.rs"]
mod tests;
