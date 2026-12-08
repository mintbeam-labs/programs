//! The executor against the named fakes: which transactions each action sends, with
//! which signers, and what it logs, including the retry and refusal paths.

use super::*;
use mintbeam_predict::{RoundBoundary, RoundOutcome};

use crate::action_log::MemoryLog;
use crate::chain::fakes::{FakeSolanaRpc, NoWait};
use crate::chain::ChainAccount;
use crate::feed_id::FeedId;
use crate::hermes_client::FixtureHermes;
use crate::round_snapshot::{BoundaryFacts, RoundFacts, SeriesFacts};

const BOUNDARY: i64 = 1_796_591_400;
const BTC_FIXTURE: &str = include_str!("../../tests/fixtures/pyth/btc_usd_1796591400.json");
const BTC_FEED_ID: &str = "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43";

fn context(keeper: &Keypair) -> SeriesContext {
    SeriesContext {
        label: "BTC/USD:300".into(),
        facts: SeriesFacts {
            address: Pubkey::new_unique(),
            feed: Pubkey::new_unique(),
            collateral_mint: Pubkey::new_unique(),
            market_authority: Pubkey::new_unique(),
            window_secs: 300,
            max_open_ahead_secs: 3_600,
            void_grace_secs: 120,
            retention_secs: 420,
        },
        keeper: keeper.pubkey(),
        keeper_collateral: Pubkey::new_unique(),
        pyth_feed_id: FeedId::from_hex(BTC_FEED_ID).unwrap(),
        limits: crate::config::FEED_LIMITS,
    }
}

fn round(start_ts: i64) -> RoundFacts {
    RoundFacts {
        address: Pubkey::new_unique(),
        start_ts,
        end_ts: start_ts + 300,
        open: None,
        close: None,
        outcome: RoundOutcome::Pending,
        resolved_at: 0,
        amm_market_id: 7,
        rent_payer: Pubkey::new_unique(),
        keeper_seeded: true,
    }
}

fn snapshot(ctx: &SeriesContext, encoded_vaa_exists: bool) -> SeriesSnapshot {
    let boundary = BoundaryFacts {
        boundary_ts: BOUNDARY,
        observation: None,
        price_update_posted: false,
        encoded_vaa_exists,
    };
    SeriesSnapshot {
        series: ctx.facts.clone(),
        rounds: vec![round(BOUNDARY)],
        boundaries: vec![boundary],
        free_market_ids: vec![],
        market_authority_lamports: 0,
        keeper_collateral: 0,
        keeper_lamports: 0,
    }
}

/// The fakes one executor needs, owned by the test.
struct Rig {
    keeper: Keypair,
    ctx: SeriesContext,
    rpc: FakeSolanaRpc,
    hermes: FixtureHermes,
    throttle: PostThrottle,
    log: MemoryLog,
}

impl Rig {
    fn new() -> Self {
        let keeper = Keypair::new();
        Rig {
            ctx: context(&keeper),
            keeper,
            rpc: FakeSolanaRpc::default(),
            hermes: FixtureHermes::default().with(BOUNDARY, BTC_FIXTURE),
            throttle: PostThrottle::default(),
            log: MemoryLog::default(),
        }
    }

    fn run(&self, action: &RoundAction, encoded_vaa_exists: bool, now: i64) {
        let sender = TransactionSender::new(&self.rpc, &NoWait, &self.keeper);
        let executor = RoundExecutor {
            ctx: &self.ctx,
            keeper: &self.keeper,
            rpc: &self.rpc,
            sender: &sender,
            hermes: &self.hermes,
            throttle: &self.throttle,
            log: &self.log,
            seed_amount: 100_000_000,
        };
        executor.execute(action, &snapshot(&self.ctx, encoded_vaa_exists), now);
    }

    fn logged(&self) -> Vec<(&'static str, &'static str)> {
        self.log
            .entries
            .borrow()
            .iter()
            .map(|e| (e.action, e.status))
            .collect()
    }

    fn signers_of(&self, index: usize) -> Vec<Pubkey> {
        let sent = self.rpc.sent();
        let message = &sent[index].message;
        let count = usize::from(message.header.num_required_signatures);
        message.account_keys[..count].to_vec()
    }

    fn posting_key(&self, role: PostingRole) -> Pubkey {
        posting_keypair(&self.keeper, role, &self.ctx.facts.feed, BOUNDARY).pubkey()
    }
}

#[test]
fn a_price_is_posted_in_two_transactions_signed_by_the_derived_keys() {
    let rig = Rig::new();
    rig.run(
        &RoundAction::PostPrice {
            boundary_ts: BOUNDARY,
        },
        false,
        BOUNDARY + 3,
    );
    assert_eq!(
        rig.logged(),
        vec![("post_price_verify_vaa", "ok"), ("post_price", "ok")]
    );
    let keeper = rig.keeper.pubkey();
    assert_eq!(
        rig.signers_of(0),
        vec![keeper, rig.posting_key(PostingRole::EncodedVaa)]
    );
    assert_eq!(
        rig.signers_of(1),
        vec![keeper, rig.posting_key(PostingRole::PriceUpdate)]
    );
}

#[test]
fn a_leftover_encoded_vaa_is_discarded_before_posting_again() {
    let rig = Rig::new();
    rig.run(
        &RoundAction::PostPrice {
            boundary_ts: BOUNDARY,
        },
        true,
        BOUNDARY + 3,
    );
    let expected = vec![
        ("discard_encoded_vaa", "ok"),
        ("post_price_verify_vaa", "ok"),
        ("post_price", "ok"),
    ];
    assert_eq!(rig.logged(), expected);
}

#[test]
fn a_failed_verify_transaction_stops_the_posting() {
    let rig = Rig::new();
    rig.rpc.refuse_next_send("blockhash not found");
    rig.run(
        &RoundAction::PostPrice {
            boundary_ts: BOUNDARY,
        },
        false,
        BOUNDARY + 3,
    );
    assert_eq!(rig.logged(), vec![("post_price_verify_vaa", "failed")]);
    assert!(rig.rpc.sent().is_empty());
}

#[test]
fn a_missing_update_is_logged_once_then_throttled() {
    let rig = Rig::new();
    let later = BOUNDARY + 300;
    rig.run(
        &RoundAction::PostPrice { boundary_ts: later },
        false,
        later + 2,
    );
    rig.run(
        &RoundAction::PostPrice { boundary_ts: later },
        false,
        later + 3,
    );
    assert_eq!(rig.logged(), vec![("post_price", "skipped")]);
    assert_eq!(
        rig.hermes.requests.get(),
        1,
        "the second tick did not ask Hermes"
    );
    rig.run(
        &RoundAction::PostPrice { boundary_ts: later },
        false,
        later + 5,
    );
    assert_eq!(
        rig.hermes.requests.get(),
        2,
        "asked again after the 404 delay"
    );
}

#[test]
fn a_capture_reads_the_keepers_price_update_for_that_boundary() {
    let rig = Rig::new();
    let action = RoundAction::Capture {
        start_ts: BOUNDARY,
        boundary: RoundBoundary::Open,
    };
    rig.run(&action, false, BOUNDARY + 5);
    assert_eq!(rig.logged(), vec![("capture", "ok")]);
    let keys = &rig.rpc.sent()[0].message.account_keys;
    assert!(keys.contains(&rig.posting_key(PostingRole::PriceUpdate)));
}

#[test]
fn an_action_on_a_round_missing_from_the_snapshot_is_skipped_without_sending() {
    let rig = Rig::new();
    rig.run(&RoundAction::Resolve { start_ts: 42 }, false, BOUNDARY);
    assert_eq!(rig.logged(), vec![("resolve", "skipped")]);
    assert!(rig.rpc.sent().is_empty());
}

#[test]
fn an_open_logs_the_lamports_held_by_the_six_amm_accounts() {
    let rig = Rig::new();
    let amm = amm_market_addresses(7);
    for (i, address) in amm_account_list(&amm).into_iter().enumerate() {
        rig.rpc.put(
            address,
            ChainAccount {
                lamports: 1_000 * (i as u64 + 1),
                owner: Pubkey::new_unique(),
                data: vec![],
            },
        );
    }
    rig.run(
        &RoundAction::OpenRound {
            start_ts: BOUNDARY + 300,
            market_id: 7,
        },
        false,
        BOUNDARY,
    );
    let entries = rig.log.entries.borrow();
    let measured = entries[0]
        .measured
        .as_ref()
        .expect("measured after an open");
    assert_eq!(measured["amm_accounts_lamports"], 21_000);
    assert_eq!(measured["each"]["no_metadata"], 6_000);
}

#[test]
fn every_action_has_a_log_name_and_target() {
    let (name, round, boundary) = action_target(&RoundAction::PostPrice { boundary_ts: 9 });
    assert_eq!((name, round, boundary), ("post_price", None, Some(9)));
    let close = action_target(&RoundAction::CloseRound { start_ts: 3 });
    assert_eq!(close, ("close_round", Some(3), None));
}
