//! Instruction builders for `mintbeam_feeds` and the `mock_oracle` test double.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mintbeam_feeds::{FeedLimits, PriceSource, FEED_SEED, OBSERVATION_SEED, SYMBOL_LEN};
use mock_oracle::{MockPriceUpdate, MOCK_FEED_SEED};

pub fn feed_address(authority: &Pubkey, symbol: &[u8; SYMBOL_LEN]) -> Pubkey {
    Pubkey::find_program_address(
        &[FEED_SEED, authority.as_ref(), symbol],
        &mintbeam_feeds::ID,
    )
    .0
}

pub fn observation_address(feed: &Pubkey, boundary_ts: i64) -> Pubkey {
    let seeds: &[&[u8]] = &[OBSERVATION_SEED, feed.as_ref(), &boundary_ts.to_le_bytes()];
    Pubkey::find_program_address(seeds, &mintbeam_feeds::ID).0
}

pub fn mock_feed_address(feed_id: &[u8; 32]) -> Pubkey {
    Pubkey::find_program_address(&[MOCK_FEED_SEED, feed_id], &mock_oracle::ID).0
}

pub fn initialize_mock_feed_ix(authority: &Pubkey, feed_id: [u8; 32], expo: i32) -> Instruction {
    let accounts = mock_oracle::accounts::InitializeMockFeed {
        authority: *authority,
        mock_feed: mock_feed_address(&feed_id),
        system_program: system_program::ID,
    };
    let data = mock_oracle::instruction::InitializeMockFeed { feed_id, expo }.data();
    Instruction::new_with_bytes(mock_oracle::ID, &data, accounts.to_account_metas(None))
}

pub fn set_mock_price_ix(
    authority: &Pubkey,
    mock_feed: &Pubkey,
    update: MockPriceUpdate,
) -> Instruction {
    let accounts = mock_oracle::accounts::SetMockPrice {
        authority: *authority,
        mock_feed: *mock_feed,
    };
    let data = mock_oracle::instruction::SetMockPrice { update }.data();
    Instruction::new_with_bytes(mock_oracle::ID, &data, accounts.to_account_metas(None))
}

pub fn register_feed_ix(
    authority: &Pubkey,
    symbol: [u8; SYMBOL_LEN],
    source: PriceSource,
    limits: FeedLimits,
) -> Instruction {
    let accounts = mintbeam_feeds::accounts::RegisterFeed {
        authority: *authority,
        payer: *authority,
        feed: feed_address(authority, &symbol),
        system_program: system_program::ID,
    };
    let data = mintbeam_feeds::instruction::RegisterFeed {
        symbol,
        source,
        limits,
    }
    .data();
    Instruction::new_with_bytes(mintbeam_feeds::ID, &data, accounts.to_account_metas(None))
}

pub fn read_price_ix(feed: &Pubkey, price_source: &Pubkey) -> Instruction {
    let accounts = mintbeam_feeds::accounts::ReadPrice {
        feed: *feed,
        price_source: *price_source,
    };
    let data = mintbeam_feeds::instruction::ReadPrice {}.data();
    Instruction::new_with_bytes(mintbeam_feeds::ID, &data, accounts.to_account_metas(None))
}

/// Direct `record_observation`; `payer` also signs as the close authority.
///
/// Example: `record_observation_ix(&payer, &feed, &update, 1_796_591_400)`.
pub fn record_observation_ix(
    payer: &Pubkey,
    feed: &Pubkey,
    price_source: &Pubkey,
    boundary_ts: i64,
) -> Instruction {
    let accounts = mintbeam_feeds::accounts::RecordObservation {
        payer: *payer,
        close_authority: *payer,
        feed: *feed,
        price_source: *price_source,
        observation: observation_address(feed, boundary_ts),
        system_program: system_program::ID,
    };
    let data = mintbeam_feeds::instruction::RecordObservation { boundary_ts }.data();
    Instruction::new_with_bytes(mintbeam_feeds::ID, &data, accounts.to_account_metas(None))
}

/// Direct `close_observation`, signed by `close_authority`.
///
/// Example: `close_observation_ix(&outsider, &observation, &outsider)`.
pub fn close_observation_ix(
    close_authority: &Pubkey,
    observation: &Pubkey,
    rent_payer: &Pubkey,
) -> Instruction {
    let accounts = mintbeam_feeds::accounts::CloseObservation {
        close_authority: *close_authority,
        observation: *observation,
        rent_payer: *rent_payer,
    };
    let data = mintbeam_feeds::instruction::CloseObservation {}.data();
    Instruction::new_with_bytes(mintbeam_feeds::ID, &data, accounts.to_account_metas(None))
}
