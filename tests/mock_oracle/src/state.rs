use anchor_lang::prelude::*;

/// Seed prefix of the one mock price account per feed id.
pub const MOCK_FEED_SEED: &[u8] = b"mock_feed";

/// TEST DOUBLE: the latest "oracle" price for one feed id, overwritten on update
/// like a push feed. PDA `["mock_feed", feed_id]`, so one account per feed id.
#[account]
#[derive(InitSpace)]
pub struct MockPriceFeed {
    /// Key allowed to set prices (the test harness).
    pub authority: Pubkey,
    /// Same meaning as a Pyth feed id: which asset pair this account prices.
    pub feed_id: [u8; 32],
    pub price: i64,
    pub conf: u64,
    pub expo: i32,
    /// Unix seconds of this price.
    pub publish_time: i64,
    /// Unix seconds of the previous price, as in Pyth's `PriceFeedMessage`.
    pub prev_publish_time: i64,
    pub bump: u8,
}

/// Arguments of `set_mock_price`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MockPriceUpdate {
    pub price: i64,
    pub conf: u64,
    pub publish_time: i64,
    pub prev_publish_time: i64,
}
