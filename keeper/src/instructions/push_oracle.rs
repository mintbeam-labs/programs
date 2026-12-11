//! Instruction builder for the Pyth push oracle (`pythWSns…`): `update_price_feed`, which
//! anyone may call. The program CPIs into the receiver's `post_update` with the shard's PDA
//! as write authority (signed by seeds), and only when the new update's `publish_time` is
//! later than the stored one; an older or equal update succeeds without writing
//! (push oracle source at pyth-crosschain 511def93, `programs/pyth-push-oracle/src/lib.rs`).

use anchor_lang::prelude::{AccountMeta, Pubkey};
use anchor_lang::{system_program, AnchorSerialize};
use pyth_solana_receiver_sdk::pda::{get_config_address, get_treasury_address};
use pyth_solana_receiver_sdk::{PostUpdateParams, PYTH_PUSH_ORACLE_ID};
use pythnet_sdk::wire::v1::MerklePriceUpdate;
use solana_instruction::Instruction;

use crate::instructions::pyth_receiver::TREASURY_ID;

/// `sha256("global:update_price_feed")[..8]`.
pub const UPDATE_PRICE_FEED: [u8; 8] = [28, 9, 93, 150, 86, 153, 188, 115];
/// The shard Pyth's own sponsored feeds use; its accounts are the ones Feeds' majors read.
pub const MAJORS_SHARD: u16 = 0;

/// The push oracle account of `feed_id` in `shard`: PDA `[shard as u16 LE, feed_id]`.
///
/// Example: `price_feed_address(MAJORS_SHARD, &btc)` is the account Feeds' BTC/USD reads.
pub fn price_feed_address(shard: u16, feed_id: &[u8; 32]) -> Pubkey {
    let seeds: [&[u8]; 2] = [&shard.to_le_bytes(), feed_id];
    Pubkey::find_program_address(&seeds, &PYTH_PUSH_ORACLE_ID).0
}

/// Post one Merkle-proven price from a VERIFIED encoded VAA into the shard's account of
/// `feed_id`, paid by `payer` (no rent once the account exists, which it does for shard 0).
///
/// Example: `update_price_feed_ix(&publisher, &encoded_vaa, MAJORS_SHARD, &btc, &merkle_update)`.
pub fn update_price_feed_ix(
    payer: &Pubkey,
    encoded_vaa: &Pubkey,
    shard: u16,
    feed_id: &[u8; 32],
    update: &MerklePriceUpdate,
) -> Instruction {
    let accounts = vec![
        AccountMeta::new(*payer, true),
        AccountMeta::new_readonly(pyth_solana_receiver_sdk::ID, false),
        AccountMeta::new_readonly(*encoded_vaa, false),
        AccountMeta::new_readonly(get_config_address(), false),
        AccountMeta::new(get_treasury_address(TREASURY_ID), false),
        AccountMeta::new(price_feed_address(shard, feed_id), false),
        AccountMeta::new_readonly(system_program::ID, false),
    ];
    let data = update_data(shard, feed_id, update);
    Instruction::new_with_bytes(PYTH_PUSH_ORACLE_ID, &data, accounts)
}

/// Discriminator, then Borsh of `(PostUpdateParams, shard_id: u16, feed_id: [u8; 32])`.
fn update_data(shard: u16, feed_id: &[u8; 32], update: &MerklePriceUpdate) -> Vec<u8> {
    let params = PostUpdateParams {
        merkle_price_update: update.clone(),
        treasury_id: TREASURY_ID,
    };
    let mut data = UPDATE_PRICE_FEED.to_vec();
    (params, shard, *feed_id)
        .serialize(&mut data)
        .expect("borsh-serialize push oracle params");
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::AnchorDeserialize;
    use sha2::{Digest, Sha256};

    const BTC: [u8; 32] = [0xe6; 32];

    fn update() -> MerklePriceUpdate {
        let fixture = include_str!("../../../tests/fixtures/pyth/btc_usd_1796591400.json");
        let parsed = crate::parse_hermes_response(fixture).expect("fixture parses");
        let signed = crate::split_signed_payload(&parsed.payload).expect("fixture splits");
        signed.updates[0].clone()
    }

    #[test]
    fn the_discriminator_is_the_anchor_sighash() {
        let digest = Sha256::digest(b"global:update_price_feed");
        assert_eq!(UPDATE_PRICE_FEED, digest[..8]);
    }

    #[test]
    fn shard_zero_of_btc_is_the_mainnet_account_feeds_reads() {
        let btc = crate::feed_id::FeedId::from_hex(crate::config::ASSETS[0].pyth_feed_id).unwrap();
        let mainnet = "4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo";
        assert_eq!(
            price_feed_address(MAJORS_SHARD, &btc.0).to_string(),
            mainnet
        );
        assert_ne!(price_feed_address(1, &btc.0).to_string(), mainnet);
    }

    #[test]
    fn accounts_follow_the_programs_update_price_feed_order() {
        let (payer, encoded) = (Pubkey::new_unique(), Pubkey::new_unique());
        let ix = update_price_feed_ix(&payer, &encoded, MAJORS_SHARD, &BTC, &update());
        let keys: Vec<Pubkey> = ix.accounts.iter().map(|meta| meta.pubkey).collect();
        let expected = [
            payer,
            pyth_solana_receiver_sdk::ID,
            encoded,
            get_config_address(),
            get_treasury_address(TREASURY_ID),
            price_feed_address(0, &BTC),
            system_program::ID,
        ];
        assert_eq!(keys, expected);
        let writable: Vec<bool> = ix.accounts.iter().map(|meta| meta.is_writable).collect();
        assert_eq!(writable, [true, false, false, false, true, true, false]);
        assert_eq!(ix.accounts.iter().filter(|meta| meta.is_signer).count(), 1);
    }

    #[test]
    fn data_round_trips_through_borsh() {
        let ix = update_price_feed_ix(
            &Pubkey::new_unique(),
            &Pubkey::new_unique(),
            7,
            &BTC,
            &update(),
        );
        let mut rest = &ix.data[8..];
        let (params, shard, feed): (PostUpdateParams, u16, [u8; 32]) =
            AnchorDeserialize::deserialize(&mut rest).expect("decodes");
        assert_eq!(
            (shard, feed, params.treasury_id, rest.len()),
            (7, BTC, TREASURY_ID, 0)
        );
        assert_eq!(params.merkle_price_update.message, update().message);
    }
}
