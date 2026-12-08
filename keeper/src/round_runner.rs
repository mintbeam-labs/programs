//! The round loop: read the chain, plan, execute, wait, repeat. Each tick starts from
//! a fresh snapshot, so a failed or interrupted action is simply planned again.

use std::time::Duration;

use crate::action_log::{ActionEntry, ActionLog};
use crate::chain::{ChainClock, RpcError, Waiter};
use crate::open_control::OpenControl;
use crate::round_executor::RoundExecutor;
use crate::round_planner::{plan_series, PlanLimits, RoundAction};
use crate::round_snapshot::SnapshotReader;

/// Pause between ticks with nothing to do; a boundary is posted within this of its due time.
pub const IDLE_TICK: Duration = Duration::from_secs(2);
/// Pause after an RPC error, so a struggling node is not hammered.
pub const ERROR_BACKOFF: Duration = Duration::from_secs(5);

/// One series' loop.
pub struct RoundRunner<'a> {
    pub executor: RoundExecutor<'a>,
    pub reader: SnapshotReader<'a>,
    pub clock: &'a dyn ChainClock,
    pub waiter: &'a dyn Waiter,
    pub log: &'a dyn ActionLog,
    pub limits: PlanLimits,
    /// Demand and the spending bounds: how much each tick may open.
    pub opening: OpenControl<'a>,
}

impl RoundRunner<'_> {
    /// Read, plan and execute once; returns the actions it carried out.
    ///
    /// Example: `let done = runner.tick()?;`
    pub fn tick(&self) -> Result<Vec<RoundAction>, RpcError> {
        let now = self.clock.unix_now()?;
        let snapshot = self.reader.read(&self.executor.ctx.facts, now)?;
        let allowance = self
            .opening
            .allowance(&snapshot, now, self.limits.open_cost);
        let actions = plan_series(&snapshot, now, &self.limits, allowance);
        for action in &actions {
            self.executor.execute(action, &snapshot, now);
        }
        Ok(actions)
    }

    /// Tick until the chain clock passes `stop_at` (forever when `None`).
    ///
    /// Example: `runner.run(Some(clock.unix_now()? + 1_800));`
    pub fn run(&self, stop_at: Option<i64>) {
        loop {
            match self.clock.unix_now() {
                Ok(now) if stop_at.is_some_and(|stop| now >= stop) => return,
                Ok(_) => self.tick_and_pause(),
                Err(error) => self.report_rpc_error(&error),
            }
        }
    }

    fn tick_and_pause(&self) {
        match self.tick() {
            Ok(actions) if actions.is_empty() => self.waiter.wait(IDLE_TICK),
            // Something changed: look again at once, the next step may already be due.
            Ok(_) => self.waiter.wait(Duration::from_millis(200)),
            Err(error) => self.report_rpc_error(&error),
        }
    }

    fn report_rpc_error(&self, error: &RpcError) {
        let entry = ActionEntry {
            action: "read_chain",
            series: self.executor.ctx.label.clone(),
            status: "failed",
            detail: Some(error.to_string()),
            ..Default::default()
        };
        self.log.record(&entry);
        self.waiter.wait(ERROR_BACKOFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;
    use solana_keypair::Keypair;
    use solana_signer::Signer;

    use crate::action_log::MemoryLog;
    use crate::chain::fakes::{FakeSolanaRpc, FixedClock, NoWait};
    use crate::chain::sender::TransactionSender;
    use crate::chain::ChainAccount;
    use crate::feed_id::FeedId;
    use crate::hermes_client::FixtureHermes;
    use crate::hermes_throttle::PostThrottle;
    use crate::open_gate::SpendingBounds;
    use crate::open_ledger::OpenLedger;
    use crate::round_snapshot::SeriesFacts;
    use crate::round_transactions::SeriesContext;

    const OPEN_COST: u64 = 30_000_000;
    const FLOOR: u64 = 250_000_000;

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
            pyth_feed_id: FeedId([1; 32]),
            limits: crate::config::FEED_LIMITS,
        }
    }

    fn limits() -> PlanLimits {
        PlanLimits {
            windows_ahead: 2,
            seed_amount: 1_000_000,
            open_cost: OPEN_COST,
            authority_reserve: 890_880,
            post_delay_secs: 2,
        }
    }

    /// The fakes one runner needs, owned by the test; the keeper holds `payer_lamports`.
    struct Rig {
        keeper: Keypair,
        rpc: FakeSolanaRpc,
        log: MemoryLog,
        ctx: SeriesContext,
        hermes: FixtureHermes,
        throttle: PostThrottle,
    }

    impl Rig {
        fn with_payer(payer_lamports: u64) -> Self {
            let (keeper, rpc) = (Keypair::new(), FakeSolanaRpc::default());
            let wallet = ChainAccount {
                lamports: payer_lamports,
                owner: Pubkey::default(),
                data: vec![],
            };
            rpc.put(keeper.pubkey(), wallet);
            Rig {
                ctx: context(&keeper),
                keeper,
                rpc,
                log: MemoryLog::default(),
                hermes: FixtureHermes::default(),
                throttle: PostThrottle::default(),
            }
        }

        /// Build a runner at chain time `now` under `bounds` and hand it to `check`.
        fn run_with(&self, now: i64, bounds: SpendingBounds, check: impl FnOnce(&RoundRunner)) {
            let sender = TransactionSender::new(&self.rpc, &NoWait, &self.keeper);
            let executor = RoundExecutor {
                ctx: &self.ctx,
                keeper: &self.keeper,
                rpc: &self.rpc,
                sender: &sender,
                hermes: &self.hermes,
                throttle: &self.throttle,
                log: &self.log,
                seed_amount: 1_000_000,
            };
            let reader = SnapshotReader {
                rpc: &self.rpc,
                keeper: &self.keeper,
                windows_ahead: 2,
            };
            let ledger = OpenLedger::default();
            let opening = OpenControl::new(None, bounds, ledger, &self.log, &self.ctx.label);
            let clock = FixedClock::at(now);
            let runner = RoundRunner {
                executor,
                reader,
                clock: &clock,
                waiter: &NoWait,
                log: &self.log,
                limits: limits(),
                opening,
            };
            check(&runner);
        }

        fn logged(&self) -> Vec<(&'static str, &'static str)> {
            let entries = self.log.entries.borrow();
            entries.iter().map(|e| (e.action, e.status)).collect()
        }
    }

    fn bounds() -> SpendingBounds {
        SpendingBounds {
            max_opens_per_day: 24,
            balance_floor_lamports: FLOOR,
        }
    }

    /// One tick on an empty chain: fund the authority, mint collateral, open two rounds.
    #[test]
    fn a_tick_on_an_empty_series_funds_mints_and_opens_ahead() {
        let rig = Rig::with_payer(10_000_000_000);
        rig.run_with(1_000, bounds(), |runner| {
            let actions = runner.tick().unwrap();
            assert_eq!(actions.len(), 4, "{actions:?}");
        });
        let names: Vec<&str> = rig.logged().iter().map(|(action, _)| *action).collect();
        let expected = [
            "open_gate",
            "fund_market_authority",
            "mint_collateral",
            "open_round",
            "open_round",
        ];
        assert_eq!(names, expected);
        assert_eq!(rig.rpc.sent().len(), 4);
    }

    #[test]
    fn a_payer_at_the_floor_opens_nothing_and_says_why_once() {
        let rig = Rig::with_payer(FLOOR + OPEN_COST - 1);
        rig.run_with(1_000, bounds(), |runner| {
            assert!(runner.tick().unwrap().is_empty());
            assert!(runner.tick().unwrap().is_empty());
        });
        assert_eq!(rig.logged(), vec![("open_gate", "paused")]);
        assert!(rig.rpc.sent().is_empty());
    }

    #[test]
    fn the_daily_cap_limits_a_tick_to_what_is_left() {
        let rig = Rig::with_payer(10_000_000_000);
        let one = SpendingBounds {
            max_opens_per_day: 1,
            ..bounds()
        };
        rig.run_with(1_000, one, |runner| {
            let opens = runner.tick().unwrap();
            let count = opens
                .iter()
                .filter(|a| matches!(a, RoundAction::OpenRound { .. }))
                .count();
            assert_eq!(count, 1, "{opens:?}");
        });
    }

    #[test]
    fn the_loop_stops_once_the_chain_clock_passes_the_stop_time() {
        let rig = Rig::with_payer(10_000_000_000);
        rig.run_with(2_000, bounds(), |runner| runner.run(Some(1_999)));
        assert!(rig.rpc.sent().is_empty(), "no tick ran after the stop time");
    }
}
