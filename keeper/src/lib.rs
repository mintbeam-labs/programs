//! Mintbeam keeper, read side only. It never sends transactions.
//!
//! Given a Pyth feed id and a round boundary `T`, [`fetch_boundary_update`] asks
//! Hermes (through the [`HermesClient`] interface) for the signed update at `T`,
//! splits the signed payload, and applies the same boundary rule the
//! `mintbeam_feeds` program applies (`prev_publish_time < T <= publish_time`, lag
//! and confidence limits), so a bad update fails here instead of on-chain.

pub mod action_log;
pub mod boundary_fetch;
pub mod chain;
pub mod cluster_guard;
pub mod config;
pub mod deployment_file;
pub mod feed_id;
pub mod hermes_client;
pub mod hermes_response;
pub mod hermes_throttle;
pub mod instructions;
pub mod posting_keys;
pub mod pyth_posting;
pub mod round_executor;
pub mod round_planner;
pub mod round_runner;
pub mod round_snapshot;
pub mod round_transactions;
pub mod setup;
pub mod setup_runner;
pub mod signed_payload;

pub use boundary_fetch::{fetch_boundary_update, BoundaryUpdate, Refusal};
pub use feed_id::FeedId;
pub use hermes_client::{ApiKey, FetchError, HermesClient, HttpHermesClient};
pub use hermes_response::{parse_hermes_response, HermesUpdate, ParsedPrice};
/// The receiver's `post_update` takes this type; re-exported so callers do not
/// depend on `pythnet-sdk` directly.
pub use pythnet_sdk::wire::v1::MerklePriceUpdate;
pub use signed_payload::{price_message, split_signed_payload, SignedPayload};
