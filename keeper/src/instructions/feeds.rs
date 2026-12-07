//! Instruction builders and addresses for `mintbeam_feeds`.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mintbeam_feeds::{FeedLimits, PriceSource, FEED_SEED, OBSERVATION_SEED, SYMBOL_LEN};

/// Feed PDA `["feed", authority, symbol]`.
///
/// Example: `feed_address(&admin, &symbol_bytes("BTC/USD"))`.
pub fn feed_address(authority: &Pubkey, symbol: &[u8; SYMBOL_LEN]) -> Pubkey {
    Pubkey::find_program_address(
        &[FEED_SEED, authority.as_ref(), symbol],
        &mintbeam_feeds::ID,
    )
    .0
}

/// Observation PDA `["observation", feed, boundary_ts_le]`, shared by both rounds at `boundary_ts`.
///
/// Example: `observation_address(&feed, round.end_ts)`.
pub fn observation_address(feed: &Pubkey, boundary_ts: i64) -> Pubkey {
    let seeds: &[&[u8]] = &[OBSERVATION_SEED, feed.as_ref(), &boundary_ts.to_le_bytes()];
    Pubkey::find_program_address(seeds, &mintbeam_feeds::ID).0
}

/// Zero-padded symbol bytes; `None` when `text` is longer than `SYMBOL_LEN`.
///
/// Example: `symbol_bytes("BTC/USD")`.
pub fn symbol_bytes(text: &str) -> Option<[u8; SYMBOL_LEN]> {
    if text.len() > SYMBOL_LEN {
        return None;
    }
    let mut bytes = [0u8; SYMBOL_LEN];
    bytes[..text.len()].copy_from_slice(text.as_bytes());
    Some(bytes)
}

/// `register_feed`, paid by its authority.
///
/// Example: `register_feed_ix(&admin, symbol, PriceSource { kind: PythPull, feed_id }, limits)`.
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

/// `read_price` of a feed from its price source account.
///
/// Example: `read_price_ix(&feed, &price_update)`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_zero_padded_and_bounded() {
        let btc = symbol_bytes("BTC/USD").unwrap();
        assert_eq!(&btc[..7], b"BTC/USD");
        assert!(btc[7..].iter().all(|byte| *byte == 0));
        assert!(symbol_bytes("A_SYMBOL_OF_17_CH").is_none());
    }

    #[test]
    fn observation_addresses_differ_per_boundary() {
        let feed = Pubkey::new_unique();
        assert_ne!(
            observation_address(&feed, 300),
            observation_address(&feed, 600)
        );
        assert_eq!(
            observation_address(&feed, 300),
            observation_address(&feed, 300)
        );
    }
}
