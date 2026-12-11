//! Test support for Mintbeam's integration tests. Prices are either FIXTURE data
//! (mock oracle, hand-built accounts) or REAL signed Pyth updates saved from Hermes
//! (`signed_updates`), posted through the real receiver dumped from mainnet.

pub mod account_dumps;
pub mod amm_client;
pub mod assertions;
pub mod dex_fixture;
pub mod env;
pub mod fake_dex_rpc;
pub mod feeds_client;
pub mod fixtures;
pub mod predict_client;
pub mod push_publication;
pub mod pyth_posting;
pub mod pyth_receiver;
pub mod raydium_swap;
pub mod scenario;
pub mod signed_updates;
pub mod svm_rpc;
pub mod wormhole_vaa;
