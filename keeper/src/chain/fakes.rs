//! Named fakes of the chain interfaces, for tests: an in-memory cluster, a clock set
//! by hand and a waiter that never sleeps. No network.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use solana_hash::Hash;
use solana_transaction::Transaction;

use super::{
    ChainAccount, ChainClock, RecentBlockhash, RpcError, SignatureState, Simulation, SolanaRpc,
    TransactionMeta, Waiter,
};

/// Rent per byte the fake charges, including the 128-byte header (devnet, 2026-12-07).
pub const FAKE_RENT_PER_BYTE: u64 = 2_575;

/// Last valid block height of every blockhash the fake hands out.
pub const FAKE_LAST_VALID_BLOCK_HEIGHT: u64 = 1_000;

/// An in-memory cluster: accounts set by the test, every sent transaction recorded.
/// Sends succeed and finalize unless a refusal was queued with
/// [`FakeSolanaRpc::refuse_next_send`] or sends were told to vanish with
/// [`FakeSolanaRpc::drop_sends_at_height`].
#[derive(Default)]
pub struct FakeSolanaRpc {
    accounts: RefCell<HashMap<Pubkey, ChainAccount>>,
    sent: RefCell<Vec<Transaction>>,
    refusals: RefCell<VecDeque<String>>,
    genesis: RefCell<String>,
    fee_payer_cost: Cell<u64>,
    /// When set, sent transactions never land and the chain is at this height.
    dropped_at_height: Cell<Option<u64>>,
    program_search_failure: RefCell<Option<String>>,
    /// What `simulate_transaction` answers; `None` refuses the call.
    simulation: RefCell<Option<Simulation>>,
    simulated: RefCell<Vec<Transaction>>,
    /// Accounts the next accepted send creates, as a landed transaction would.
    created_on_send: RefCell<Vec<(Pubkey, ChainAccount)>>,
    /// Errors the next accepted sends land with, in order.
    failed_landings: RefCell<VecDeque<String>>,
    /// Signatures that landed and failed, with their error.
    landed_failed: RefCell<HashMap<String, String>>,
}

impl FakeSolanaRpc {
    fn allow_program_search(&self) -> Result<(), RpcError> {
        if let Some(detail) = self.program_search_failure.borrow().clone() {
            return Err(RpcError {
                method: "getProgramAccounts".into(),
                detail,
            });
        }
        Ok(())
    }

    /// Model a public RPC refusing filtered scans. Example: `rpc.refuse_program_search("HTTP 429")`.
    pub fn refuse_program_search(&self, reason: &str) {
        self.program_search_failure
            .replace(Some(reason.to_string()));
    }
    /// Example: `rpc.put(address, ChainAccount { lamports, owner, data })`.
    pub fn put(&self, address: Pubkey, account: ChainAccount) {
        self.accounts.borrow_mut().insert(address, account);
    }

    /// Example: `rpc.set_genesis(DEVNET_GENESIS)`.
    pub fn set_genesis(&self, hash: &str) {
        *self.genesis.borrow_mut() = hash.to_string();
    }

    /// The next send fails with `detail`, as a preflight refusal would.
    ///
    /// Example: `rpc.refuse_next_send("custom program error: 0x1772")`.
    pub fn refuse_next_send(&self, detail: &str) {
        self.refusals.borrow_mut().push_back(detail.to_string());
    }

    /// Transactions sent so far, in order.
    ///
    /// Example: `assert_eq!(rpc.sent().len(), 1);`
    pub fn sent(&self) -> Vec<Transaction> {
        self.sent.borrow().clone()
    }

    /// Sent transactions never land; the chain reports block height `height`.
    ///
    /// Example: `rpc.drop_sends_at_height(FAKE_LAST_VALID_BLOCK_HEIGHT + 1)`.
    pub fn drop_sends_at_height(&self, height: u64) {
        self.dropped_at_height.set(Some(height));
    }

    /// The next accepted send creates `account` at `address`.
    ///
    /// Example: `rpc.create_on_send(feed, registered_feed_account)`.
    pub fn create_on_send(&self, address: Pubkey, account: ChainAccount) {
        self.created_on_send.borrow_mut().push((address, account));
    }

    /// Every later simulation answers `simulation`.
    ///
    /// Example: `rpc.set_simulation(Simulation { compute_units: 40_000, ..Default::default() })`.
    pub fn set_simulation(&self, simulation: Simulation) {
        self.simulation.replace(Some(simulation));
    }

    /// Transactions simulated so far, in order; they never count as sent.
    ///
    /// Example: `assert_eq!(rpc.simulated().len(), 1);`
    pub fn simulated(&self) -> Vec<Transaction> {
        self.simulated.borrow().clone()
    }

    /// The next accepted send lands and fails with `detail`, as one sent past preflight
    /// would: the fee payer is charged its fee all the same.
    ///
    /// Example: `rpc.fail_next_landing("custom program error: 0x1772")`.
    pub fn fail_next_landing(&self, detail: &str) {
        self.failed_landings
            .borrow_mut()
            .push_back(detail.to_string());
    }

    /// Lamports the fee payer loses per finalized transaction (default 0).
    ///
    /// Example: `rpc.set_fee_payer_cost(5_000)`.
    pub fn set_fee_payer_cost(&self, lamports: u64) {
        self.fee_payer_cost.set(lamports);
    }
}

impl SolanaRpc for FakeSolanaRpc {
    fn program_accounts(
        &self,
        program: &Pubkey,
        offset: usize,
        mint: &Pubkey,
    ) -> Result<Vec<Pubkey>, RpcError> {
        self.allow_program_search()?;
        let accounts = self.accounts.borrow();
        Ok(accounts
            .iter()
            .filter(|(_, account)| {
                account.owner == *program
                    && account.data.get(offset..offset + 32) == Some(mint.as_ref())
            })
            .map(|(key, _)| *key)
            .collect())
    }
    fn genesis_hash(&self) -> Result<String, RpcError> {
        Ok(self.genesis.borrow().clone())
    }

    fn accounts(&self, addresses: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError> {
        let accounts = self.accounts.borrow();
        Ok(addresses.iter().map(|a| accounts.get(a).cloned()).collect())
    }

    fn rent_minimum(&self, data_len: usize) -> Result<u64, RpcError> {
        Ok((128 + data_len as u64) * FAKE_RENT_PER_BYTE)
    }

    fn latest_blockhash(&self) -> Result<RecentBlockhash, RpcError> {
        Ok(RecentBlockhash {
            hash: Hash::new_from_array([7; 32]),
            last_valid_block_height: FAKE_LAST_VALID_BLOCK_HEIGHT,
        })
    }

    fn block_height(&self) -> Result<u64, RpcError> {
        Ok(self.dropped_at_height.get().unwrap_or(1))
    }

    fn send_transaction(&self, transaction: &Transaction) -> Result<String, RpcError> {
        if let Some(detail) = self.refusals.borrow_mut().pop_front() {
            let method = "sendTransaction".to_string();
            return Err(RpcError { method, detail });
        }
        self.sent.borrow_mut().push(transaction.clone());
        let signature = transaction.signatures[0].to_string();
        if let Some(detail) = self.failed_landings.borrow_mut().pop_front() {
            self.landed_failed
                .borrow_mut()
                .insert(signature.clone(), detail);
            return Ok(signature);
        }
        let created: Vec<(Pubkey, ChainAccount)> = self.created_on_send.take();
        self.accounts.borrow_mut().extend(created);
        Ok(signature)
    }

    fn signature_state(&self, signature: &str) -> Result<SignatureState, RpcError> {
        if let Some(detail) = self.landed_failed.borrow().get(signature) {
            return Ok(SignatureState::Failed(detail.clone()));
        }
        match self.dropped_at_height.get() {
            Some(_) => Ok(SignatureState::Pending),
            None => Ok(SignatureState::Finalized),
        }
    }

    fn transaction_meta(&self, signature: &str) -> Result<Option<TransactionMeta>, RpcError> {
        let sent = self.sent.borrow();
        let found = sent
            .iter()
            .find(|tx| tx.signatures[0].to_string() == signature);
        Ok(found.map(|tx| self.meta_of(tx)))
    }

    fn simulate_transaction(&self, transaction: &Transaction) -> Result<Simulation, RpcError> {
        self.simulated.borrow_mut().push(transaction.clone());
        self.simulation.borrow().clone().ok_or_else(|| RpcError {
            method: "simulateTransaction".into(),
            detail: "the fake has no simulation set, expected set_simulation first".into(),
        })
    }
}

impl FakeSolanaRpc {
    fn meta_of(&self, transaction: &Transaction) -> TransactionMeta {
        let keys = transaction.message.account_keys.clone();
        let pre: Vec<u64> = keys.iter().map(|_| 1_000_000_000).collect();
        let mut post = pre.clone();
        post[0] -= self.fee_payer_cost.get();
        TransactionMeta {
            return_data: None,
            fee: self.fee_payer_cost.get(),
            compute_units: 1_000,
            account_keys: keys,
            pre_balances: pre,
            post_balances: post,
        }
    }
}

/// A clock the test sets.
pub struct FixedClock(pub Cell<i64>);

impl FixedClock {
    /// Example: `let clock = FixedClock::at(1_796_591_400);`
    pub fn at(unix_now: i64) -> Self {
        FixedClock(Cell::new(unix_now))
    }
}

impl ChainClock for FixedClock {
    fn unix_now(&self) -> Result<i64, RpcError> {
        Ok(self.0.get())
    }
}

/// A waiter that returns at once.
pub struct NoWait;

impl Waiter for NoWait {
    fn wait(&self, _duration: Duration) {}
}

/// FIXTURE data: a fully verified `PriceUpdateV2` account of the Pyth receiver holding
/// `price` (expo −8) for `feed_id` at `publish_time`. Hand-built, not a signed update.
///
/// Example: `rpc.put(account, fixture_price_update(btc, 9_700_000_000_000, now - 5));`
pub fn fixture_price_update(feed_id: [u8; 32], price: i64, publish_time: i64) -> ChainAccount {
    use anchor_lang::AccountSerialize;
    use pyth_solana_receiver_sdk::price_update::{PriceUpdateV2, VerificationLevel};
    let update = PriceUpdateV2 {
        write_authority: Pubkey::new_unique(),
        verification_level: VerificationLevel::Full,
        price_message: fixture_price_message(feed_id, price, publish_time),
        posted_slot: 1,
    };
    let mut data = Vec::new();
    update
        .try_serialize(&mut data)
        .expect("serialize PriceUpdateV2");
    ChainAccount {
        lamports: 1_000_000,
        owner: pyth_solana_receiver_sdk::ID,
        data,
    }
}

/// The message of [`fixture_price_update`]: confidence 1/10,000 of the price, EMA equal.
fn fixture_price_message(
    feed_id: [u8; 32],
    price: i64,
    publish_time: i64,
) -> pyth_solana_receiver_sdk::price_update::PriceFeedMessage {
    pyth_solana_receiver_sdk::price_update::PriceFeedMessage {
        feed_id,
        price,
        conf: price.unsigned_abs() / 10_000,
        exponent: -8,
        publish_time,
        prev_publish_time: publish_time - 1,
        ema_price: price,
        ema_conf: price.unsigned_abs() / 10_000,
    }
}
