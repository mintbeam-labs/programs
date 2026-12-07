//! A deployed Mintbeam setup shared by the integration tests: one BTC/USD feed, a
//! 300 s series, a funded market authority PDA, the fee accounts the pm-AMM
//! requires for swaps and the series' fixed creator-fee destination. The feed reads either the mock oracle (FIXTURE prices,
//! `Deployment::new`) or the real Pyth receiver (`Deployment::new_pyth`).

use anchor_lang::prelude::Pubkey;
use litesvm_token::{get_spl_account, CreateAssociatedTokenAccount, CreateMint, MintTo};
use solana_keypair::Keypair;
use solana_signer::Signer;

use mintbeam_feeds::{PriceObservation, PriceSource, PriceSourceKind};
use mintbeam_predict::pm_amm::accounts::Market;
use mintbeam_predict::{CapturedObservation, RoundBoundary, RoundWindow, SeriesParams};
use mock_oracle::MockPriceUpdate;

use crate::amm_client::{deposit_liquidity_ix, TraderAccounts};
use crate::assertions::{expect_ok, log_compute};
use crate::env::{TestEnv, TxFailure, TxReport};
use crate::feeds_client::*;
use crate::fixtures::*;
use crate::predict_client::*;
use crate::pyth_receiver::install_pyth_receiver;

pub const WINDOW_SECS: u32 = 300;
pub const VOID_GRACE_SECS: u32 = 120;
pub const MAX_OPEN_AHEAD_SECS: u32 = 3_600;
/// The smallest retention the series accepts: `WINDOW_SECS + VOID_GRACE_SECS`.
pub const RETENTION_SECS: u32 = 420;
/// LiteSVM charges 5,000 lamports per signature, like the network's base fee.
pub const BASE_FEE: u64 = 5_000;
/// First aligned window after genesis: 1_796_567_100 = 5_988_557 × 300.
pub const FIRST_START: i64 = 1_796_567_100;
/// The market authority PDA gets this much SOL to pay AMM account rent.
pub const AUTHORITY_FUNDING: u64 = 2_000_000_000;
pub const USDC: u64 = 1_000_000;
/// FIXTURE confidence of 10 USD on a 97,000 USD price (about 0.01%, inside 0.5%).
pub const NARROW_CONF: u64 = 1_000_000_000;

pub struct Deployment {
    pub env: TestEnv,
    pub keeper: Keypair,
    pub mint: Pubkey,
    pub feed: Pubkey,
    /// Account passed to capture: the mock price account, or the `PriceUpdateV2`
    /// the keeper posted last (set it before each capture on a Pyth deployment).
    pub price_source: Pubkey,
    pub series: Pubkey,
    pub market_authority: Pubkey,
    pub creator_fee_account: Pubkey,
    pub dao_fee_account: Pubkey,
    /// Collateral account of a treasury key, fixed on the series for creator fees.
    pub fee_destination: Pubkey,
}

impl Deployment {
    /// BTC/USD on the mock oracle (FIXTURE prices).
    pub fn new() -> Self {
        let mut env = TestEnv::new();
        let (feed, mock_feed) = register_mock_feed(&mut env, "BTC/USD", BTC_USD_FEED_ID);
        Self::with_feed(env, feed, mock_feed)
    }

    /// BTC/USD read from the real Pyth receiver (loaded from mainnet dumps).
    /// `price_source` is unset until the first update is posted.
    ///
    /// Example: `let mut d = Deployment::new_pyth(); d.price_source = posted.pubkey();`
    pub fn new_pyth() -> Self {
        let mut env = TestEnv::new();
        install_pyth_receiver(&mut env);
        let feed = register_pyth_feed(&mut env, "BTC/USD", BTC_USD_FEED_ID);
        Self::with_feed(env, feed, Pubkey::default())
    }

    fn with_feed(mut env: TestEnv, feed: Pubkey, price_source: Pubkey) -> Self {
        let keeper = env.funded_keypair();
        let mint = create_collateral_mint(&mut env);
        let fee_destination = create_token_account(&mut env, &mint, &Pubkey::new_unique());
        let series = create_series(&mut env, &feed, &mint, &fee_destination, &keeper.pubkey());
        let market_authority = market_authority_address(&series);
        env.fund(&market_authority, AUTHORITY_FUNDING);
        let (creator_fee_account, dao_fee_account) =
            create_fee_accounts(&mut env, &mint, &market_authority);
        Deployment {
            env,
            keeper,
            mint,
            feed,
            price_source,
            series,
            market_authority,
            creator_fee_account,
            dao_fee_account,
            fee_destination,
        }
    }

    pub fn open_keys(&self) -> OpenRoundKeys {
        OpenRoundKeys {
            keeper: self.keeper.pubkey(),
            series: self.series,
            feed: self.feed,
            collateral_mint: self.mint,
            market_authority: self.market_authority,
        }
    }

    pub fn open_round(&mut self, start_ts: i64, market_id: u64) -> Result<TxReport, TxFailure> {
        let ix = open_round_ix(&self.open_keys(), start_ts, market_id);
        let keeper = self.keeper.insecure_clone();
        self.env.send(&[ix], &[&keeper])
    }

    /// FIXTURE price update on the mock oracle.
    pub fn publish_price(
        &mut self,
        price: i64,
        conf: u64,
        publish_time: i64,
        prev_publish_time: i64,
    ) -> Result<TxReport, TxFailure> {
        let update = MockPriceUpdate {
            price,
            conf,
            publish_time,
            prev_publish_time,
        };
        let ix = set_mock_price_ix(&self.env.payer.pubkey(), &self.price_source, update);
        self.env.send(&[ix], &[])
    }

    pub fn capture_keys(&self, start_ts: i64) -> CaptureKeys {
        CaptureKeys {
            payer: self.env.payer.pubkey(),
            series: self.series,
            market_authority: self.market_authority,
            round: round_address(&self.series, start_ts),
            feed: self.feed,
            price_source: self.price_source,
        }
    }

    pub fn capture(
        &mut self,
        start_ts: i64,
        boundary: RoundBoundary,
    ) -> Result<TxReport, TxFailure> {
        let boundary_ts = boundary_time(start_ts, boundary);
        let ix = capture_ix(&self.capture_keys(start_ts), boundary, boundary_ts);
        self.env.send(&[ix], &[])
    }

    /// Happy path for one boundary: the clock moves 2 s past it, the mock oracle
    /// publishes `price` 1 s after it (previous update 1 s before), then capture.
    ///
    /// Example: `d.settle_boundary(FIRST_START, RoundBoundary::Open, BTC_PRICE_97K)?;`
    pub fn settle_boundary(
        &mut self,
        start_ts: i64,
        boundary: RoundBoundary,
        price: i64,
    ) -> Result<TxReport, TxFailure> {
        let boundary_ts = boundary_time(start_ts, boundary);
        self.env.set_time(boundary_ts + 2);
        self.publish_price(price, NARROW_CONF, boundary_ts + 1, boundary_ts - 1)?;
        self.capture(start_ts, boundary)
    }

    pub fn resolve(&mut self, start_ts: i64, market_id: u64) -> Result<TxReport, TxFailure> {
        let round = round_address(&self.series, start_ts);
        let market = amm_market_addresses(market_id).market;
        let ix = resolve_round_ix(&self.series, &round, &self.market_authority, &market);
        self.env.send(&[ix], &[])
    }

    /// `close_round` accounts for the round at `start_ts`, read from the chain: the
    /// round's rent payer, and each captured observation with its rent payer.
    ///
    /// Example: `CloseRoundKeys { open: None, ..d.close_round_keys(FIRST_START) }`.
    pub fn close_round_keys(&self, start_ts: i64) -> CloseRoundKeys {
        let round = self.round(start_ts);
        CloseRoundKeys {
            series: self.series,
            round: round_address(&self.series, start_ts),
            rent_payer: round.rent_payer,
            open: self.observation_to_close(round.open),
            close: self.observation_to_close(round.close),
        }
    }

    /// The observation's recorded rent payer; any account once it is already closed.
    fn observation_to_close(
        &self,
        captured: Option<CapturedObservation>,
    ) -> Option<ObservationToClose> {
        let observation = captured?.observation;
        let rent_payer = match self.env.lamports(&observation) {
            0 => self.env.payer.pubkey(),
            _ => self.env.read::<PriceObservation>(&observation).rent_payer,
        };
        Some(ObservationToClose {
            observation,
            rent_payer,
        })
    }

    /// Permissionless `close_round`, paid by the local payer.
    ///
    /// Example: `expect_ok(d.close_round(FIRST_START), "close_round");`
    pub fn close_round(&mut self, start_ts: i64) -> Result<TxReport, TxFailure> {
        let ix = close_round_ix(&self.close_round_keys(start_ts));
        self.env.send(&[ix], &[])
    }

    /// The admin (the local payer) withdrawing the PDA's creator fee account.
    ///
    /// Example: `WithdrawFeeKeys { fee_destination: other, ..d.withdraw_keys() }`.
    pub fn withdraw_keys(&self) -> WithdrawFeeKeys {
        WithdrawFeeKeys {
            admin: self.env.payer.pubkey(),
            series: self.series,
            fee_account: self.creator_fee_account,
            fee_destination: self.fee_destination,
        }
    }

    pub fn round(&self, start_ts: i64) -> RoundWindow {
        self.env.read(&round_address(&self.series, start_ts))
    }

    pub fn market(&self, market_id: u64) -> Market {
        self.env.read(&amm_market_addresses(market_id).market)
    }

    /// An LP with `amount` collateral deposits all of it into the market.
    pub fn provide_liquidity(
        &mut self,
        market_id: u64,
        amount: u64,
    ) -> Result<TxReport, TxFailure> {
        let lp = self.env.funded_keypair();
        let lp_collateral = self.token_account_with(&lp.pubkey(), amount);
        let amm = amm_market_addresses(market_id);
        let ix = deposit_liquidity_ix(&lp.pubkey(), &amm, &self.mint, &lp_collateral, amount);
        self.env.send(&[ix], &[&lp])
    }

    /// A trader holding `usdc` collateral and empty YES/NO accounts for `market_id`.
    pub fn new_trader(&mut self, market_id: u64, usdc: u64) -> (Keypair, TraderAccounts) {
        let trader = self.env.funded_keypair();
        let amm = amm_market_addresses(market_id);
        let accounts = TraderAccounts {
            trader: trader.pubkey(),
            collateral: self.token_account_with(&trader.pubkey(), usdc),
            yes: create_token_account(&mut self.env, &amm.yes_mint, &trader.pubkey()),
            no: create_token_account(&mut self.env, &amm.no_mint, &trader.pubkey()),
            dao_fee: self.dao_fee_account,
            creator_fee: self.creator_fee_account,
        };
        (trader, accounts)
    }

    /// Collateral token account of `owner`, minted `amount`.
    pub fn token_account_with(&mut self, owner: &Pubkey, amount: u64) -> Pubkey {
        let account = create_token_account(&mut self.env, &self.mint, owner);
        MintTo::new(
            &mut self.env.svm,
            &self.env.payer,
            &self.mint,
            &account,
            amount,
        )
        .send()
        .expect("mint collateral");
        account
    }

    pub fn token_balance(&self, account: &Pubkey) -> u64 {
        get_spl_account::<spl_token_interface::state::Account>(&self.env.svm, account)
            .expect("token account")
            .amount
    }
}

impl Default for Deployment {
    fn default() -> Self {
        Self::new()
    }
}

/// Scheduled timestamp of a boundary of the round starting at `start_ts`.
pub fn boundary_time(start_ts: i64, boundary: RoundBoundary) -> i64 {
    match boundary {
        RoundBoundary::Open => start_ts,
        RoundBoundary::Close => start_ts + i64::from(WINDOW_SECS),
    }
}

/// Register `text` as a feed read from the Pyth receiver; returns the feed config.
///
/// Example: `let feed = register_pyth_feed(&mut env, "BTC/USD", BTC_USD_FEED_ID);`
pub fn register_pyth_feed(env: &mut TestEnv, text: &str, feed_id_hex: &str) -> Pubkey {
    let authority = env.payer.pubkey();
    let source = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id: feed_id(feed_id_hex),
    };
    let ix = register_feed_ix(&authority, symbol(text), source, FIRST_FEED_LIMITS);
    expect_ok(env.send(&[ix], &[]), "register Pyth feed");
    feed_address(&authority, &symbol(text))
}

/// Register `symbol` on the mock oracle; returns (feed config, mock price account).
pub fn register_mock_feed(env: &mut TestEnv, text: &str, feed_id_hex: &str) -> (Pubkey, Pubkey) {
    let authority = env.payer.pubkey();
    let id = feed_id(feed_id_hex);
    let source = PriceSource {
        kind: PriceSourceKind::MockOracle,
        feed_id: id,
    };
    let mock = initialize_mock_feed_ix(&authority, id, PYTH_EXPONENT);
    expect_ok(env.send(&[mock], &[]), "initialize mock feed");
    let register = register_feed_ix(&authority, symbol(text), source, FIRST_FEED_LIMITS);
    log_compute(
        "register_feed",
        &expect_ok(env.send(&[register], &[]), "register_feed"),
    );
    (
        feed_address(&authority, &symbol(text)),
        mock_feed_address(&id),
    )
}

/// The series parameters every test deployment uses, with `keeper`.
///
/// Example: `create_series_ix(&admin, &feed, &mint, &destination, series_params(&keeper))`.
pub fn series_params(keeper: &Pubkey) -> SeriesParams {
    SeriesParams {
        window_secs: WINDOW_SECS,
        initial_price_bps: 0,
        max_open_ahead_secs: MAX_OPEN_AHEAD_SECS,
        void_grace_secs: VOID_GRACE_SECS,
        retention_secs: RETENTION_SECS,
        keeper: *keeper,
    }
}

fn create_series(
    env: &mut TestEnv,
    feed: &Pubkey,
    mint: &Pubkey,
    fee_destination: &Pubkey,
    keeper: &Pubkey,
) -> Pubkey {
    let admin = env.payer.pubkey();
    let ix = create_series_ix(&admin, feed, mint, fee_destination, series_params(keeper));
    log_compute(
        "create_series",
        &expect_ok(env.send(&[ix], &[]), "create_series"),
    );
    series_address(&admin, feed, WINDOW_SECS)
}

/// A 6-decimal SPL mint standing in for USDC (no real USDC is used).
fn create_collateral_mint(env: &mut TestEnv) -> Pubkey {
    CreateMint::new(&mut env.svm, &env.payer)
        .decimals(6)
        .send()
        .expect("create USDC-like mint")
}

/// The AMM's swap needs a creator fee account owned by the market authority and
/// a protocol fee account owned by its `PROTOCOL_DAO`; returns (creator, dao).
fn create_fee_accounts(env: &mut TestEnv, mint: &Pubkey, authority: &Pubkey) -> (Pubkey, Pubkey) {
    let creator = create_token_account(env, mint, authority);
    let dao = create_token_account(env, mint, &AMM_PROTOCOL_DAO);
    (creator, dao)
}

/// Associated token account of `owner` (off-curve owners such as PDAs allowed).
pub fn create_token_account(env: &mut TestEnv, mint: &Pubkey, owner: &Pubkey) -> Pubkey {
    CreateAssociatedTokenAccount::new(&mut env.svm, &env.payer, mint)
        .owner(owner)
        .send()
        .expect("create token account")
}
