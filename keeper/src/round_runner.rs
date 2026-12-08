//! The round loop: read the chain, plan, execute, wait, repeat. Each tick starts from
//! a fresh snapshot, so a failed or interrupted action is simply planned again.

use std::time::Duration;

use crate::action_log::{ActionEntry, ActionLog};
use crate::chain::{ChainClock, RpcError, Waiter};
use crate::round_executor::RoundExecutor;
use crate::round_planner::{plan_series, OpenAllowance, PlanLimits, RoundAction};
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
}

impl RoundRunner<'_> {
    /// Read, plan and execute once; returns the actions it carried out.
    ///
    /// Example: `let done = runner.tick()?;`
    pub fn tick(&self) -> Result<Vec<RoundAction>, RpcError> {
        let now = self.clock.unix_now()?;
        let snapshot = self.reader.read(&self.executor.ctx.facts, now)?;
        let actions = plan_series(&snapshot, now, &self.limits, OpenAllowance::UNLIMITED);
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
    use crate::chain::clock::CLOCK_SYSVAR;
    use crate::chain::fakes::{FakeSolanaRpc, FixedClock, NoWait};
    use crate::chain::sender::TransactionSender;
    use crate::chain::ChainAccount;
    use crate::feed_id::FeedId;
    use crate::hermes_client::FixtureHermes;
    use crate::hermes_throttle::PostThrottle;
    use crate::round_snapshot::SeriesFacts;
    use crate::round_transactions::SeriesContext;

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
            open_cost: 30_000_000,
            authority_reserve: 890_880,
            post_delay_secs: 2,
        }
    }

    /// One tick on an empty chain: fund the authority, mint collateral, open two rounds.
    #[test]
    fn a_tick_on_an_empty_series_funds_mints_and_opens_ahead() {
        let (keeper, rpc, log) = (
            Keypair::new(),
            FakeSolanaRpc::default(),
            MemoryLog::default(),
        );
        let ctx = context(&keeper);
        let (hermes, throttle) = (FixtureHermes::default(), PostThrottle::default());
        let sender = TransactionSender::new(&rpc, &NoWait, &keeper);
        let executor = RoundExecutor {
            ctx: &ctx,
            keeper: &keeper,
            rpc: &rpc,
            sender: &sender,
            hermes: &hermes,
            throttle: &throttle,
            log: &log,
            seed_amount: 1_000_000,
        };
        let reader = SnapshotReader {
            rpc: &rpc,
            keeper: &keeper,
            windows_ahead: 2,
        };
        let clock = FixedClock::at(1_000);
        let runner = RoundRunner {
            executor,
            reader,
            clock: &clock,
            waiter: &NoWait,
            log: &log,
            limits: limits(),
        };
        let actions = runner.tick().unwrap();
        assert_eq!(actions.len(), 4, "{actions:?}");
        let names: Vec<&str> = log.entries.borrow().iter().map(|e| e.action).collect();
        assert_eq!(
            names,
            vec![
                "fund_market_authority",
                "mint_collateral",
                "open_round",
                "open_round"
            ]
        );
        assert_eq!(rpc.sent().len(), 4);
        let _ = (
            CLOCK_SYSVAR,
            ChainAccount {
                lamports: 0,
                owner: Pubkey::default(),
                data: vec![],
            },
        );
    }

    #[test]
    fn the_loop_stops_once_the_chain_clock_passes_the_stop_time() {
        let (keeper, rpc, log) = (
            Keypair::new(),
            FakeSolanaRpc::default(),
            MemoryLog::default(),
        );
        let ctx = context(&keeper);
        let (hermes, throttle) = (FixtureHermes::default(), PostThrottle::default());
        let sender = TransactionSender::new(&rpc, &NoWait, &keeper);
        let executor = RoundExecutor {
            ctx: &ctx,
            keeper: &keeper,
            rpc: &rpc,
            sender: &sender,
            hermes: &hermes,
            throttle: &throttle,
            log: &log,
            seed_amount: 1_000_000,
        };
        let reader = SnapshotReader {
            rpc: &rpc,
            keeper: &keeper,
            windows_ahead: 2,
        };
        let clock = FixedClock::at(2_000);
        let runner = RoundRunner {
            executor,
            reader,
            clock: &clock,
            waiter: &NoWait,
            log: &log,
            limits: limits(),
        };
        runner.run(Some(1_999));
        assert!(rpc.sent().is_empty(), "no tick ran after the stop time");
    }
}
