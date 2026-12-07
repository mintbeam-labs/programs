//! Instruction builders for `mintbeam_feeds` (shared with the keeper, re-exported here)
//! and for the `mock_oracle` test double, which only the tests use.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mock_oracle::{MockPriceUpdate, MOCK_FEED_SEED};

pub use mintbeam_keeper::instructions::feeds::*;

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
