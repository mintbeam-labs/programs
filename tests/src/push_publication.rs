//! The saved signed Hermes updates grouped as `publish-mainnet-prices` groups them, and a
//! chain holding what it posts through: the real push oracle (`pythWSns…`, dumped read-only
//! from mainnet), the real receiver and the Wormhole receiver.

use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::config::{Asset, ASSETS};
use mintbeam_keeper::instructions::push_oracle::{price_feed_address, MAJORS_SHARD};
use mintbeam_keeper::publish_plan::{vaa_groups, DueMajor, VaaGroup};
use mintbeam_keeper::{parse_hermes_response, split_signed_payload, SignedPayload};
use pyth_solana_receiver_sdk::PYTH_PUSH_ORACLE_ID;

use crate::env::TestEnv;
use crate::fixtures::{feed_id, fixture_program_path, workspace_root};
use crate::pyth_receiver::install_pyth_receiver;
use crate::signed_updates::REAL_OPEN;

/// A chain with the real receiver, Wormhole receiver and push oracle, at the saved open.
///
/// Example: `let mut env = oracle_env();`
pub fn oracle_env() -> TestEnv {
    let mut env = TestEnv::new();
    install_pyth_receiver(&mut env);
    env.add_program_file(
        PYTH_PUSH_ORACLE_ID,
        fixture_program_path("pyth_push_oracle"),
    );
    env.set_time(REAL_OPEN + 2);
    env
}

/// The saved Hermes answer of `stem` (`btc_usd`, …) at `publish_time`, split for posting.
///
/// Example: `saved_payload("btc_usd", REAL_OPEN)`.
pub fn saved_payload(stem: &str, publish_time: i64) -> SignedPayload {
    let path = workspace_root().join(format!("tests/fixtures/pyth/{stem}_{publish_time}.json"));
    let body = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let response = parse_hermes_response(&body).unwrap();
    split_signed_payload(&response.payload).unwrap()
}

/// `asset` due with no stored update, so the keeper posts whatever Hermes sent.
///
/// Example: `due(asset("BTC/USD")).account`.
pub fn due(asset: Asset) -> DueMajor {
    let feed_id = mintbeam_keeper::FeedId::from_hex(asset.pyth_feed_id)
        .unwrap()
        .0;
    let account = price_feed_address(MAJORS_SHARD, &feed_id);
    DueMajor {
        asset,
        account,
        stored_publish_time: None,
    }
}

/// The keeper's asset of `symbol`.
///
/// Example: `asset("ETH/USD").pyth_feed_id`.
pub fn asset(symbol: &str) -> Asset {
    *ASSETS.iter().find(|asset| asset.symbol == symbol).unwrap()
}

/// The three majors at the saved open, grouped as the keeper groups Hermes's answer.
///
/// Example: `open_groups()[0].posts.len() == 3`.
pub fn open_groups() -> Vec<VaaGroup> {
    open_groups_of(&["BTC/USD", "SOL/USD", "ETH/USD"])
}

/// The saved open of `symbols` (`BTC/USD`, …), grouped as the keeper groups them.
///
/// Example: `open_groups_of(&["BTC/USD", "ETH/USD"])`.
pub fn open_groups_of(symbols: &[&str]) -> Vec<VaaGroup> {
    let stem = |symbol: &&str| symbol.to_lowercase().replace('/', "_");
    let payloads: Vec<SignedPayload> = symbols
        .iter()
        .map(|symbol| saved_payload(&stem(symbol), REAL_OPEN))
        .collect();
    let majors: Vec<DueMajor> = symbols.iter().map(|symbol| due(asset(symbol))).collect();
    vaa_groups(&payloads, &majors).unwrap()
}

/// BTC/USD alone at `publish_time` (`REAL_OPEN` or `REAL_CLOSE`), as one group.
///
/// Example: `btc_groups(REAL_CLOSE)`.
pub fn btc_groups(publish_time: i64) -> Vec<VaaGroup> {
    vaa_groups(
        &[saved_payload("btc_usd", publish_time)],
        &[due(asset("BTC/USD"))],
    )
    .unwrap()
}

/// The push oracle's shard-0 account of `feed_hex`, which Feeds' majors read.
///
/// Example: `shard_account(BTC_USD_FEED_ID)`.
pub fn shard_account(feed_hex: &str) -> Pubkey {
    price_feed_address(MAJORS_SHARD, &feed_id(feed_hex))
}
