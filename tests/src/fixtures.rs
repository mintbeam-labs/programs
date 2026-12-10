//! Constants, paths and hand-built fixture accounts.
//!
//! Every price in these tests is FIXTURE data. The Pyth `PriceUpdateV2` accounts
//! below are hand-built and carry no signatures: live signed Pyth updates need an
//! API key this project does not have (oracle research, 2026-12-06).

use std::path::PathBuf;

use anchor_lang::prelude::Pubkey;
use anchor_lang::AccountSerialize;
use pyth_solana_receiver_sdk::price_update::{PriceFeedMessage, PriceUpdateV2, VerificationLevel};
use solana_account::Account;

use mintbeam_feeds::{FeedLimits, ObservedPrice, SYMBOL_LEN};

/// Pyth Core feed ids (catalogue, 2026-12-06). BTC/USD is the first market.
pub const BTC_USD_FEED_ID: &str =
    "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43";
pub const SOL_USD_FEED_ID: &str =
    "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
pub const ETH_USD_FEED_ID: &str =
    "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace";

/// Metaplex Token Metadata (dumped from mainnet into `tests/fixtures/programs`) and the
/// AMM's protocol DAO, which receives half of the swap fee: shared with the keeper.
pub use mintbeam_keeper::instructions::amm::AMM_PROTOCOL_DAO;
pub use mintbeam_keeper::instructions::METAPLEX_ID;

/// Limits from the oracle decision: 5 s boundary lag, 0.5% confidence.
pub const FIRST_FEED_LIMITS: FeedLimits = FeedLimits {
    max_price_age_secs: 60,
    max_boundary_lag_secs: 5,
    max_confidence_bps: 50,
};

/// BTC at 97,000.00 USD with Pyth's usual exponent -8 (FIXTURE value).
pub const BTC_PRICE_97K: i64 = 9_700_000_000_000;
pub const PYTH_EXPONENT: i32 = -8;

/// 32-byte feed id from its hex form.
pub fn feed_id(hex: &str) -> [u8; 32] {
    let mut id = [0u8; 32];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).expect("hex feed id");
    }
    id
}

/// Zero-padded symbol bytes (the keeper's `symbol_bytes`, which bounds the length).
pub fn symbol(text: &str) -> [u8; SYMBOL_LEN] {
    mintbeam_keeper::instructions::feeds::symbol_bytes(text).expect("symbol of at most 16 bytes")
}

/// `target/deploy/<name>.so`, produced by `anchor build`.
pub fn deployed_program_path(name: &str) -> PathBuf {
    workspace_root()
        .join("target/deploy")
        .join(format!("{name}.so"))
}

/// The release `mintbeam_feeds` these tests load at `mintbeam_feeds::ID`: the devnet build
/// in `target/deploy`, or with this crate's `mainnet` feature the mainnet build in
/// `target/mainnet` (`build_mainnet_feeds`, scripts/toolchain.sh), whose id that feature
/// selects. `scripts/test.sh` runs the release tests both ways.
///
/// Example: `env.add_program_file(mintbeam_feeds::ID, release_feeds_path())`.
pub fn release_feeds_path() -> PathBuf {
    let folder = if cfg!(feature = "mainnet") {
        "target/mainnet"
    } else {
        "target/deploy"
    };
    workspace_root().join(folder).join("mintbeam_feeds.so")
}

/// `target/test-sbf/<name>.so`: test-only builds made by `scripts/test.sh` (the feeds
/// program with the `mock-oracle` feature, and the mock oracle itself). Nothing here
/// is ever deployed; `target/deploy` holds only the release builds of the two programs.
///
/// Example: `test_build_program_path("mintbeam_feeds")`.
pub fn test_build_program_path(name: &str) -> PathBuf {
    workspace_root()
        .join("target/test-sbf")
        .join(format!("{name}.so"))
}

/// `tests/fixtures/programs/<name>.so`, dumped read-only from public clusters.
pub fn fixture_program_path(name: &str) -> PathBuf {
    workspace_root()
        .join("tests/fixtures/programs")
        .join(format!("{name}.so"))
}

/// The cargo workspace root (`tests/..`).
///
/// Example: `workspace_root().join("tests/fixtures/pyth")`.
pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// FIXTURE: a hand-built `PriceUpdateV2` account owned by the Pyth receiver.
/// Not signed by Pyth or Wormhole; it only exercises our decoder and rules.
pub fn pyth_fixture_account(
    feed: [u8; 32],
    price: &ObservedPrice,
    level: VerificationLevel,
) -> Account {
    let update = PriceUpdateV2 {
        write_authority: Pubkey::new_unique(),
        verification_level: level,
        price_message: fixture_message(feed, price),
        posted_slot: 1,
    };
    let mut data = Vec::with_capacity(PriceUpdateV2::LEN);
    update.try_serialize(&mut data).expect("serialize fixture");
    data.resize(PriceUpdateV2::LEN, 0);
    Account {
        lamports: 10_000_000,
        data,
        owner: pyth_solana_receiver_sdk::ID,
        executable: false,
        rent_epoch: 0,
    }
}

/// FIXTURE message; the EMA fields mirror the spot values (we never read them).
fn fixture_message(feed: [u8; 32], price: &ObservedPrice) -> PriceFeedMessage {
    PriceFeedMessage {
        feed_id: feed,
        price: price.price,
        conf: price.conf,
        exponent: price.expo,
        publish_time: price.publish_time,
        prev_publish_time: price.prev_publish_time,
        ema_price: price.price,
        ema_conf: price.conf,
    }
}
