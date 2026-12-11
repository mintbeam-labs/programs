//! Mintbeam keeper: sets up the test collateral, the feeds and the series, then runs
//! the round loop: open rounds ahead with a first deposit, post each boundary's signed
//! Pyth price, capture, resolve (Void when the price is missing) and close.
//!
//! Every decision is a pure function of chain state and the chain clock
//! ([`round_planner`], [`setup`]); the cluster and Hermes sit behind interfaces this
//! crate owns ([`chain::SolanaRpc`], [`HermesClient`]) with named fakes for tests.
//! [`fetch_boundary_update`] applies the `mintbeam_feeds` boundary rule before posting,
//! so a bad update fails here instead of on chain.

pub mod action_log;
pub mod boundary_fetch;
pub mod chain;
pub mod cli_args;
pub mod cluster_guard;
pub mod config;
pub mod demand_answer;
pub mod demand_client;
pub mod demand_poller;
pub mod deployment_file;
pub mod dex_cli;
pub mod dex_cli_args;
pub mod dex_deployment;
pub mod dex_price_read;
pub mod dex_register;
pub mod feed_id;
pub mod feeds_program;
pub mod hermes_client;
pub mod hermes_response;
pub mod hermes_throttle;
pub mod instructions;
pub mod keeper_session;
pub mod keypair_file;
pub mod mainnet_deployment;
pub mod mainnet_guard;
pub mod mainnet_majors;
pub mod mainnet_majors_args;
pub mod mainnet_majors_cli;
pub mod major_price_state;
pub mod open_control;
pub mod open_gate;
pub mod open_ledger;
pub mod posting_keys;
pub mod price_publisher;
pub mod publish_args;
pub mod publish_cli;
pub mod publish_guard;
pub mod publish_plan;
pub mod publish_tick;
pub mod pyth_posting;
pub mod round_executor;
pub mod round_planner;
pub mod round_runner;
pub mod round_snapshot;
pub mod round_transactions;
pub mod setup;
pub mod setup_runner;
pub mod signed_payload;
pub mod spend_ledger;
pub mod vaa_rotation;
pub mod wall_clock;

pub use boundary_fetch::{fetch_boundary_update, BoundaryUpdate, Refusal};
pub use feed_id::FeedId;
pub use hermes_client::{ApiKey, FetchError, HermesClient, HttpHermesClient, LatestHermes};
pub use hermes_response::{
    parse_hermes_batch, parse_hermes_response, HermesBatch, HermesUpdate, ParsedPrice,
};
/// The receiver's `post_update` takes this type; re-exported so callers do not
/// depend on `pythnet-sdk` directly.
pub use pythnet_sdk::wire::v1::MerklePriceUpdate;
pub use signed_payload::{price_message, split_signed_payload, SignedPayload};
pub mod pool_addresses;
pub mod pool_cli;
pub mod pool_cli_args;
pub mod pool_discovery;
pub mod pool_output;
pub mod pool_snapshot;
