//! The Pyth posting in two transactions, as the Pyth SDKs do it: (1) create the encoded
//! VAA account, write as much of the VAA as fits and, if all of it fit, verify it;
//! (2) write the rest and verify (if not done yet), `post_update` the Merkle-proven price
//! and close the encoded VAA. Sizes are measured, so a VAA with more signatures still fits.

use anchor_lang::prelude::Pubkey;
use pythnet_sdk::wire::v1::MerklePriceUpdate;
use solana_instruction::Instruction;
use solana_transaction::Transaction;

use crate::instructions::pyth_receiver::{guardian_set_address, post_update_ix};
use crate::instructions::wormhole::{
    close_encoded_vaa_ix, create_encoded_vaa_ix, init_encoded_vaa_ix, verify_encoded_vaa_ix,
    write_encoded_vaa_ix,
};

/// Largest serialized transaction a cluster accepts.
pub const PACKET_DATA_SIZE: usize = 1_232;
/// Room for the compact length prefixes to grow when bytes are added.
const LENGTH_PREFIX_MARGIN: usize = 4;

/// The accounts of one posting: the paying keeper and the two keys derived for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostingKeys {
    pub payer: Pubkey,
    pub encoded_vaa: Pubkey,
    pub price_update: Pubkey,
}

/// Instructions of the two transactions. The first is signed by the encoded VAA key,
/// the second by the price update key (both besides the payer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostingTransactions {
    pub verify: Vec<Instruction>,
    pub post: Vec<Instruction>,
}

/// Guardian set index of a Wormhole VAA (version byte, then a big-endian u32).
///
/// Example: `guardian_set_index(&signed.vaa)? == 1`.
pub fn guardian_set_index(vaa: &[u8]) -> Result<u32, String> {
    let header = vaa
        .get(..5)
        .ok_or_else(|| format!("VAA of {} bytes, expected at least 5", vaa.len()))?;
    if header[0] != 1 {
        return Err(format!("VAA version {}, expected 1", header[0]));
    }
    Ok(u32::from_be_bytes(
        header[1..5].try_into().expect("4 bytes"),
    ))
}

/// Both transactions of a posting; `vaa_rent` funds the encoded VAA account.
///
/// Example: `posting_transactions(&keys, &update.signed.vaa, &update.merkle_update, rent)?`.
pub fn posting_transactions(
    keys: &PostingKeys,
    vaa: &[u8],
    update: &MerklePriceUpdate,
    vaa_rent: u64,
) -> Result<PostingTransactions, String> {
    let guardian_set = guardian_set_address(guardian_set_index(vaa)?);
    let whole = first_instructions(keys, vaa, vaa_rent, vaa.len(), Some(guardian_set));
    if serialized_len(&whole, &keys.payer) <= PACKET_DATA_SIZE {
        let post = second_instructions(keys, update, None);
        return checked(
            PostingTransactions {
                verify: whole,
                post,
            },
            &keys.payer,
        );
    }
    let written = first_chunk_len(keys, vaa, vaa_rent);
    let verify = first_instructions(keys, vaa, vaa_rent, written, None);
    let rest = Some((written, &vaa[written..], guardian_set));
    let post = second_instructions(keys, update, rest);
    checked(PostingTransactions { verify, post }, &keys.payer)
}

fn first_instructions(
    keys: &PostingKeys,
    vaa: &[u8],
    vaa_rent: u64,
    written: usize,
    verify_with: Option<Pubkey>,
) -> Vec<Instruction> {
    let (payer, encoded) = (&keys.payer, &keys.encoded_vaa);
    let mut instructions = vec![
        create_encoded_vaa_ix(payer, encoded, vaa.len(), vaa_rent),
        init_encoded_vaa_ix(payer, encoded),
        write_encoded_vaa_ix(payer, encoded, 0, &vaa[..written]),
    ];
    instructions.extend(verify_with.map(|set| verify_encoded_vaa_ix(payer, encoded, &set)));
    instructions
}

/// `rest` is (offset, bytes, guardian set) when part of the VAA is still unwritten.
fn second_instructions(
    keys: &PostingKeys,
    update: &MerklePriceUpdate,
    rest: Option<(usize, &[u8], Pubkey)>,
) -> Vec<Instruction> {
    let (payer, encoded) = (&keys.payer, &keys.encoded_vaa);
    let mut instructions = Vec::new();
    if let Some((offset, bytes, set)) = rest {
        instructions.push(write_encoded_vaa_ix(payer, encoded, offset as u32, bytes));
        instructions.push(verify_encoded_vaa_ix(payer, encoded, &set));
    }
    instructions.push(post_update_ix(payer, encoded, &keys.price_update, update));
    instructions.push(close_encoded_vaa_ix(payer, encoded));
    instructions
}

/// VAA bytes the first transaction can carry besides create, init and an empty write.
fn first_chunk_len(keys: &PostingKeys, vaa: &[u8], vaa_rent: u64) -> usize {
    let overhead = serialized_len(
        &first_instructions(keys, vaa, vaa_rent, 0, None),
        &keys.payer,
    );
    let room = PACKET_DATA_SIZE.saturating_sub(overhead + LENGTH_PREFIX_MARGIN);
    room.min(vaa.len())
}

fn checked(
    transactions: PostingTransactions,
    payer: &Pubkey,
) -> Result<PostingTransactions, String> {
    for (name, instructions) in [
        ("verify", &transactions.verify),
        ("post", &transactions.post),
    ] {
        let size = serialized_len(instructions, payer);
        if size > PACKET_DATA_SIZE {
            return Err(format!(
                "{name} transaction of {size} bytes, expected at most {PACKET_DATA_SIZE}"
            ));
        }
    }
    Ok(transactions)
}

/// Wire size of a transaction with these instructions, signatures included.
///
/// Example: `serialized_len(&[transfer], &payer) < PACKET_DATA_SIZE`.
pub fn serialized_len(instructions: &[Instruction], payer: &Pubkey) -> usize {
    let transaction = Transaction::new_with_payer(instructions, Some(payer));
    bincode::serialized_size(&transaction).map_or(usize::MAX, |size| size as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pythnet_sdk::wire::v1::MerklePriceUpdate;

    fn keys() -> PostingKeys {
        PostingKeys {
            payer: Pubkey::new_unique(),
            encoded_vaa: Pubkey::new_unique(),
            price_update: Pubkey::new_unique(),
        }
    }

    /// A VAA header naming guardian set 1 followed by `len - 5` filler bytes.
    fn vaa(len: usize) -> Vec<u8> {
        let mut bytes = vec![1, 0, 0, 0, 1];
        bytes.resize(len, 7);
        bytes
    }

    fn update() -> MerklePriceUpdate {
        let fixture = include_str!("../../tests/fixtures/pyth/btc_usd_1796591400.json");
        let parsed = crate::parse_hermes_response(fixture).expect("fixture parses");
        let signed = crate::split_signed_payload(&parsed.payload).expect("fixture splits");
        signed.updates[0].clone()
    }

    #[test]
    fn the_guardian_set_comes_from_the_vaa_header() {
        assert_eq!(guardian_set_index(&vaa(10)), Ok(1));
        assert!(guardian_set_index(&[2, 0, 0, 0, 1])
            .unwrap_err()
            .contains("version 2"));
        assert!(guardian_set_index(&[1, 0]).unwrap_err().contains("2 bytes"));
    }

    #[test]
    fn a_short_vaa_is_written_and_verified_in_the_first_transaction() {
        let posting = posting_transactions(&keys(), &vaa(292), &update(), 1).unwrap();
        assert_eq!(posting.verify.len(), 4, "create, init, write, verify");
        assert_eq!(posting.post.len(), 2, "post_update, close");
    }

    #[test]
    fn a_long_vaa_is_split_and_both_transactions_fit() {
        let keys = keys();
        let long = vaa(1_000);
        let posting = posting_transactions(&keys, &long, &update(), 1).unwrap();
        assert_eq!(posting.verify.len(), 3, "create, init, first write");
        assert_eq!(posting.post.len(), 4, "rest, verify, post_update, close");
        assert!(serialized_len(&posting.verify, &keys.payer) <= PACKET_DATA_SIZE);
        assert!(serialized_len(&posting.post, &keys.payer) <= PACKET_DATA_SIZE);
    }

    #[test]
    fn a_vaa_too_long_for_two_transactions_is_refused_with_its_size() {
        let error = posting_transactions(&keys(), &vaa(3_000), &update(), 1).unwrap_err();
        assert!(error.contains("expected at most 1232"), "{error}");
    }
}
