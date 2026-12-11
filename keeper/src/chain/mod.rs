//! The keeper's only door to a cluster: the [`SolanaRpc`] and [`ChainClock`] interfaces
//! this project owns, their HTTP implementations, and named fakes for tests.
//!
//! Devnet and mainnet run Alpenglow (devnet since 2026-09-25): `confirmed` and
//! `finalized` describe the same state and `confirmed` is slated for removal, so every
//! read the loop decides on uses `finalized`. Nothing here reads votes or PoH ticks,
//! and blockhash expiry comes from the RPC's last valid block height, not a slot time.

use std::fmt;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use solana_hash::Hash;
use solana_transaction::Transaction;

pub mod clock;
pub mod fakes;
pub mod http_rpc;
pub mod priced_sender;
pub mod sender;
pub mod simulation;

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
    Finalized,
    Failed(String),
}

/// A blockhash and the last block height at which a transaction using it can land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecentBlockhash {
    pub hash: Hash,
    pub last_valid_block_height: u64,
}

/// What a finalized transaction cost, read back from the cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionMeta {
    pub fee: u64,
    pub compute_units: u64,
    pub account_keys: Vec<Pubkey>,
    pub pre_balances: Vec<u64>,
    pub post_balances: Vec<u64>,
    pub return_data: Option<Vec<u8>>,
}

/// What a transaction would do, run against the cluster's state without landing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Simulation {
    /// Slot of the state the simulation ran against.
    pub slot: u64,
    /// The transaction error as the node reports it, `None` when it would succeed.
    pub error: Option<String>,
    pub compute_units: u64,
    /// Raw return data; the cluster trims trailing zero bytes.
    pub return_data: Option<Vec<u8>>,
    pub logs: Vec<String>,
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
    /// Filtered address search. Example: `rpc.program_accounts(&program, 43, &mint)?`.
    fn program_accounts(
        &self,
        program: &Pubkey,
        offset: usize,
        mint: &Pubkey,
    ) -> Result<Vec<Pubkey>, RpcError>;
    /// Example: `rpc.genesis_hash()? == DEVNET_GENESIS`.
    fn genesis_hash(&self) -> Result<String, RpcError>;
    /// One entry per address, `None` for an account that does not exist.
    ///
    /// Example: `let [round, observation] = rpc.accounts(&[a, b])?[..] else { … };`
    fn accounts(&self, addresses: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError>;
    /// Example: `rpc.rent_minimum(165)?` for a token account.
    fn rent_minimum(&self, data_len: usize) -> Result<u64, RpcError>;
    /// Example: `let blockhash = rpc.latest_blockhash()?.hash;`
    fn latest_blockhash(&self) -> Result<RecentBlockhash, RpcError>;
    /// Current finalized block height, to tell when a blockhash has expired.
    ///
    /// Example: `rpc.block_height()? > blockhash.last_valid_block_height`.
    fn block_height(&self) -> Result<u64, RpcError>;
    /// Send a signed transaction (with preflight); returns its signature.
    ///
    /// Example: `let signature = rpc.send_transaction(&tx)?;`
    fn send_transaction(&self, transaction: &Transaction) -> Result<String, RpcError>;
    /// Example: `rpc.signature_state(&signature)? == SignatureState::Finalized`.
    fn signature_state(&self, signature: &str) -> Result<SignatureState, RpcError>;
    /// `None` until the cluster serves the finalized transaction.
    ///
    /// Example: `let meta = rpc.transaction_meta(&signature)?;`
    fn transaction_meta(&self, signature: &str) -> Result<Option<TransactionMeta>, RpcError>;
    /// Run an unsigned transaction on a fresh blockhash without signature checks; it
    /// never lands. The fee payer must exist on the cluster.
    ///
    /// Example: `rpc.simulate_transaction(&Transaction::new_unsigned(message))?.return_data`.
    fn simulate_transaction(&self, transaction: &Transaction) -> Result<Simulation, RpcError>;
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
