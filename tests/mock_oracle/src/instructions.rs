use anchor_lang::prelude::*;

use crate::error::MockOracleError;
use crate::state::{MockPriceFeed, MockPriceUpdate, MOCK_FEED_SEED};

#[derive(Accounts)]
#[instruction(feed_id: [u8; 32])]
pub struct InitializeMockFeed<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        init,
        payer = authority,
        space = 8 + MockPriceFeed::INIT_SPACE,
        seeds = [MOCK_FEED_SEED, feed_id.as_ref()],
        bump,
    )]
    pub mock_feed: Account<'info, MockPriceFeed>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SetMockPrice<'info> {
    pub authority: Signer<'info>,
    #[account(mut, has_one = authority @ MockOracleError::NotMockFeedAuthority)]
    pub mock_feed: Account<'info, MockPriceFeed>,
}

/// Store the feed id and exponent; the price stays zero until the first update.
///
/// Example: `initialize_mock_feed(btc_feed_id, -8)` in a test setup.
pub fn handle_initialize_mock_feed(
    ctx: Context<InitializeMockFeed>,
    feed_id: [u8; 32],
    expo: i32,
) -> Result<()> {
    let mock_feed = &mut ctx.accounts.mock_feed;
    mock_feed.authority = ctx.accounts.authority.key();
    mock_feed.feed_id = feed_id;
    mock_feed.expo = expo;
    mock_feed.bump = ctx.bumps.mock_feed;
    Ok(())
}

/// Overwrite the price. Rejects publish times out of order, as Pyth never emits them.
///
/// Example: `set_mock_price(MockPriceUpdate { price, conf, publish_time: t + 1, prev_publish_time: t - 1 })`.
pub fn handle_set_mock_price(ctx: Context<SetMockPrice>, update: MockPriceUpdate) -> Result<()> {
    if update.prev_publish_time >= update.publish_time {
        msg!(
            "prev_publish_time={} publish_time={}: expected prev_publish_time < publish_time",
            update.prev_publish_time,
            update.publish_time
        );
        return err!(MockOracleError::PublishTimesOutOfOrder);
    }
    let mock_feed = &mut ctx.accounts.mock_feed;
    mock_feed.price = update.price;
    mock_feed.conf = update.conf;
    mock_feed.publish_time = update.publish_time;
    mock_feed.prev_publish_time = update.prev_publish_time;
    Ok(())
}
