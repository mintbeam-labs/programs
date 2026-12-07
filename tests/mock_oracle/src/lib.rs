//! TEST DOUBLE ONLY. An oracle stand-in for local tests of Mintbeam.
//!
//! A real oracle (Pyth Core pull, decided 2026-12-06) is owned by another program
//! and authenticated by signatures. This program reproduces only the shape that
//! matters to `mintbeam_feeds`: an account owned by a foreign program that carries
//! a feed id, price, confidence, exponent, `publish_time` and `prev_publish_time`.
//! Whoever created a mock feed can set any price. Never deploy this program to a
//! public cluster as a price source.
#![allow(unexpected_cfgs)]

pub mod error;
pub mod instructions;
pub mod state;

use anchor_lang::prelude::*;

pub use instructions::*;
pub use state::*;

declare_id!("DYGJP3EVWVxWyDAmvGQ3fmHgTBaAuCzqYPtDZJJzX6jG");

#[program]
pub mod mock_oracle {
    use super::*;

    /// Create the single mock price account for `feed_id`.
    /// Example: `initialize_mock_feed(btc_usd_feed_id, -8)`.
    pub fn initialize_mock_feed(
        ctx: Context<InitializeMockFeed>,
        feed_id: [u8; 32],
        expo: i32,
    ) -> Result<()> {
        instructions::handle_initialize_mock_feed(ctx, feed_id, expo)
    }

    /// Overwrite the price, as an oracle update would.
    /// Example: `set_mock_price(MockPriceUpdate { price: 9_700_000_000_000, .. })`.
    pub fn set_mock_price(ctx: Context<SetMockPrice>, update: MockPriceUpdate) -> Result<()> {
        instructions::handle_set_mock_price(ctx, update)
    }
}
