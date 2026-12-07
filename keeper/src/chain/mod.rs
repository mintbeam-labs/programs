//! The keeper's only door to a cluster: the [`SolanaRpc`] and [`ChainClock`] interfaces
//! this project owns, their HTTP implementations, and named fakes for tests.

use std::fmt;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use solana_hash::Hash;
use solana_transaction::Transaction;

pub mod clock;
pub mod fakes;
pub mod http_rpc;
pub mod sender;

/// An account as the keeper needs it: balance, owner and raw data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainAccount {
    pub lamports: u64,
    pub owner: Pubkey,
    pub data: Vec<u8>,
}

/// Where a sent transaction stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureState {
    Pending,
    Confirmed,
    Failed(String),
}

/// What a confirmed transaction cost, read back from the cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionMeta {
    pub fee: u64,
    pub compute_units: u64,
    pub account_keys: Vec<Pubkey>,
    pub pre_balances: Vec<u64>,
    pub post_balances: Vec<u64>,
}

/// A failed RPC call: the method and what went wrong (never a secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    pub method: String,
    pub detail: String,
}

impl fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.method, self.detail)
    }
}

/// JSON-RPC methods the keeper uses. Implemented over HTTP for clusters and by
/// [`fakes::FakeSolanaRpc`] in tests.
pub trait SolanaRpc {
    /// Example: `rpc.genesis_hash()? == DEVNET_GENESIS`.
    fn genesis_hash(&self) -> Result<String, RpcError>;
    /// One entry per address, `None` for an account that does not exist.
    ///
    /// Example: `let [round, observation] = rpc.accounts(&[a, b])?[..] else { … };`
    fn accounts(&self, addresses: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError>;
    /// Example: `rpc.rent_minimum(165)?` for a token account.
    fn rent_minimum(&self, data_len: usize) -> Result<u64, RpcError>;
    /// Example: `let blockhash = rpc.latest_blockhash()?;`
    fn latest_blockhash(&self) -> Result<Hash, RpcError>;
    /// Send a signed transaction (with preflight); returns its signature.
    ///
    /// Example: `let signature = rpc.send_transaction(&tx)?;`
    fn send_transaction(&self, transaction: &Transaction) -> Result<String, RpcError>;
    /// Example: `rpc.signature_state(&signature)? == SignatureState::Confirmed`.
    fn signature_state(&self, signature: &str) -> Result<SignatureState, RpcError>;
    /// `None` until the cluster serves the confirmed transaction.
    ///
    /// Example: `let meta = rpc.transaction_meta(&signature)?;`
    fn transaction_meta(&self, signature: &str) -> Result<Option<TransactionMeta>, RpcError>;
}

/// The cluster's own clock (the programs read `Clock::unix_timestamp`).
pub trait ChainClock {
    /// Example: `let now = clock.unix_now()?;`
    fn unix_now(&self) -> Result<i64, RpcError>;
}

/// Pauses between polls and ticks; tests use a waiter that returns at once.
pub trait Waiter {
    /// Example: `waiter.wait(Duration::from_millis(500));`
    fn wait(&self, duration: Duration);
}

/// The real waiter: the current thread sleeps.
pub struct ThreadWaiter;

impl Waiter for ThreadWaiter {
    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
