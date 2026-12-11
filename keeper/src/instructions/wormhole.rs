//! Instruction builders for the Wormhole receiver that the Pyth receiver trusts
//! (`HDwc…`, the `wormhole_core_bridge_solana` Anchor program). Layouts come from
//! the IDL vendored at `vendor/pyth-crosschain` (commit 511def93) and the JS SDK's
//! `buildPostEncodedVaaInstructions`: create the account, init, write, verify.

use anchor_lang::prelude::{AccountMeta, Pubkey};
use solana_instruction::Instruction;

use super::pyth_receiver::WORMHOLE_RECEIVER_ID;

/// Bytes before the VAA in an `EncodedVaa` account: discriminator (8), status (1),
/// write authority (32), version (1), VAA length prefix (4). JS SDK `VAA_START`.
pub const ENCODED_VAA_HEADER_LEN: usize = 46;

/// Anchor discriminators: `sha256("global:<name>")[..8]` (checked in a unit test).
pub const INIT_ENCODED_VAA: [u8; 8] = [209, 193, 173, 25, 91, 202, 181, 218];
pub const WRITE_ENCODED_VAA: [u8; 8] = [199, 208, 110, 177, 150, 76, 118, 42];
pub const VERIFY_ENCODED_VAA_V1: [u8; 8] = [103, 56, 177, 229, 240, 103, 68, 73];
pub const CLOSE_ENCODED_VAA: [u8; 8] = [48, 221, 174, 198, 231, 7, 152, 38];

/// Size of the account that holds a VAA of `vaa_len` bytes.
///
/// Example: `encoded_vaa_space(292) == 338`.
pub fn encoded_vaa_space(vaa_len: usize) -> usize {
    ENCODED_VAA_HEADER_LEN + vaa_len
}

/// System `create_account` for a new encoded-VAA account owned by Wormhole.
///
/// Example: `create_encoded_vaa_ix(&payer, &draft.pubkey(), 292, rent)`.
pub fn create_encoded_vaa_ix(
    payer: &Pubkey,
    encoded_vaa: &Pubkey,
    vaa_len: usize,
    lamports: u64,
) -> Instruction {
    let space = encoded_vaa_space(vaa_len) as u64;
    solana_system_interface::instruction::create_account(
        payer,
        encoded_vaa,
        lamports,
        space,
        &WORMHOLE_RECEIVER_ID,
    )
}

/// The encoded-VAA address `create_seeded_encoded_vaa_ix` creates for `payer` and `seed`.
///
/// Example: `seeded_encoded_vaa_address(&publisher.pubkey(), "pyth-publish")`.
pub fn seeded_encoded_vaa_address(payer: &Pubkey, seed: &str) -> Pubkey {
    Pubkey::create_with_seed(payer, seed, &WORMHOLE_RECEIVER_ID)
        .unwrap_or_else(|e| panic!("seed '{seed}': {e}, expected at most 32 bytes"))
}

/// System `create_account_with_seed` for an encoded-VAA account at an address derived from
/// `payer` and `seed`: only the payer signs, which saves the 5,000-lamport signature of a
/// fresh key on every posting. Wormhole's `init_encoded_vaa` does not need the account's
/// signature (its IDL marks `encodedVaa` as a non-signer).
///
/// Example: `create_seeded_encoded_vaa_ix(&payer, "pyth-publish", 292, rent)`.
pub fn create_seeded_encoded_vaa_ix(
    payer: &Pubkey,
    seed: &str,
    vaa_len: usize,
    lamports: u64,
) -> Instruction {
    solana_system_interface::instruction::create_account_with_seed(
        payer,
        &seeded_encoded_vaa_address(payer, seed),
        payer,
        seed,
        lamports,
        encoded_vaa_space(vaa_len) as u64,
        &WORMHOLE_RECEIVER_ID,
    )
}

/// Take over the encoded-VAA address of `payer` and `seed` where someone sent `held`
/// lamports: a plain System transfer leaves a 0-byte System account there, which
/// `create_account_with_seed` refuses as already in use. The payer tops it up to `rent`
/// (only what `held` lacks) and `allocate_with_seed`, signed by the payer as the base,
/// sizes it and assigns it to Wormhole's receiver in one step: Agave's system processor
/// runs `allocate_and_assign` for it, so no `assign_with_seed` follows. Closing the VAA
/// later returns the stranger's lamports to the payer with the rest.
///
/// Example: `take_seeded_encoded_vaa_ixs(&payer, "pyth-publish", 292, rent, 890_880).len() == 2`.
pub fn take_seeded_encoded_vaa_ixs(
    payer: &Pubkey,
    seed: &str,
    vaa_len: usize,
    rent: u64,
    held: u64,
) -> Vec<Instruction> {
    use solana_system_interface::instruction::{allocate_with_seed, transfer};
    let address = seeded_encoded_vaa_address(payer, seed);
    let missing = rent.saturating_sub(held);
    let top_up = (missing > 0).then(|| transfer(payer, &address, missing));
    let space = encoded_vaa_space(vaa_len) as u64;
    let allocate = allocate_with_seed(&address, payer, seed, space, &WORMHOLE_RECEIVER_ID);
    top_up.into_iter().chain([allocate]).collect()
}

/// Mark the new account as a draft VAA written by `write_authority`.
///
/// Example: `init_encoded_vaa_ix(&payer, &draft.pubkey())`.
pub fn init_encoded_vaa_ix(write_authority: &Pubkey, encoded_vaa: &Pubkey) -> Instruction {
    let accounts = vec![
        AccountMeta::new_readonly(*write_authority, true),
        AccountMeta::new(*encoded_vaa, false),
    ];
    Instruction::new_with_bytes(WORMHOLE_RECEIVER_ID, &INIT_ENCODED_VAA, accounts)
}

/// Write `bytes` at `index` of the draft VAA (`WriteEncodedVaaArgs { index: u32, data }`).
///
/// Example: `write_encoded_vaa_ix(&payer, &draft, 0, &vaa)`.
pub fn write_encoded_vaa_ix(
    write_authority: &Pubkey,
    encoded_vaa: &Pubkey,
    index: u32,
    bytes: &[u8],
) -> Instruction {
    let mut data = WRITE_ENCODED_VAA.to_vec();
    data.extend_from_slice(&index.to_le_bytes());
    data.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(bytes);
    let accounts = vec![
        AccountMeta::new_readonly(*write_authority, true),
        AccountMeta::new(*encoded_vaa, false),
    ];
    Instruction::new_with_bytes(WORMHOLE_RECEIVER_ID, &data, accounts)
}

/// Check the guardian signatures of the draft VAA against `guardian_set`.
///
/// Example: `verify_encoded_vaa_ix(&payer, &draft.pubkey(), &GUARDIAN_SET_1)`.
pub fn verify_encoded_vaa_ix(
    write_authority: &Pubkey,
    encoded_vaa: &Pubkey,
    guardian_set: &Pubkey,
) -> Instruction {
    let accounts = vec![
        AccountMeta::new_readonly(*write_authority, true),
        AccountMeta::new(*encoded_vaa, false),
        AccountMeta::new_readonly(*guardian_set, false),
    ];
    Instruction::new_with_bytes(WORMHOLE_RECEIVER_ID, &VERIFY_ENCODED_VAA_V1, accounts)
}

/// Close the encoded VAA and return its rent to `write_authority`.
///
/// Example: `close_encoded_vaa_ix(&payer, &encoded_vaa)` after `post_update`.
pub fn close_encoded_vaa_ix(write_authority: &Pubkey, encoded_vaa: &Pubkey) -> Instruction {
    let accounts = vec![
        AccountMeta::new(*write_authority, true),
        AccountMeta::new(*encoded_vaa, false),
    ];
    Instruction::new_with_bytes(WORMHOLE_RECEIVER_ID, &CLOSE_ENCODED_VAA, accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sighash(name: &str) -> [u8; 8] {
        let digest = Sha256::digest(format!("global:{name}").as_bytes());
        digest[..8].try_into().expect("8 bytes")
    }

    #[test]
    fn discriminators_are_anchor_sighashes() {
        assert_eq!(INIT_ENCODED_VAA, sighash("init_encoded_vaa"));
        assert_eq!(WRITE_ENCODED_VAA, sighash("write_encoded_vaa"));
        assert_eq!(VERIFY_ENCODED_VAA_V1, sighash("verify_encoded_vaa_v1"));
        assert_eq!(CLOSE_ENCODED_VAA, sighash("close_encoded_vaa"));
    }

    #[test]
    fn write_data_is_discriminator_index_and_prefixed_bytes() {
        let ix = write_encoded_vaa_ix(&Pubkey::new_unique(), &Pubkey::new_unique(), 7, &[1, 2]);
        assert_eq!(&ix.data[8..], &[7, 0, 0, 0, 2, 0, 0, 0, 1, 2]);
    }

    #[test]
    fn the_seeded_creation_is_signed_by_the_payer_alone() {
        let payer = Pubkey::new_unique();
        let ix = create_seeded_encoded_vaa_ix(&payer, "pyth-publish", 292, 1);
        let signers: Vec<Pubkey> = ix
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, [payer]);
        let created = seeded_encoded_vaa_address(&payer, "pyth-publish");
        assert_eq!(ix.accounts[1].pubkey, created);
        assert!(ix.accounts[1].is_writable);
        assert_ne!(created, seeded_encoded_vaa_address(&payer, "other"));
    }

    #[test]
    fn a_funded_address_is_topped_up_to_the_rent_then_allocated_to_wormhole() {
        let payer = Pubkey::new_unique();
        let address = seeded_encoded_vaa_address(&payer, "pyth-publish");
        let ixs = take_seeded_encoded_vaa_ixs(&payer, "pyth-publish", 292, 1_199_950, 890_880);
        let top_up = solana_system_interface::instruction::transfer(&payer, &address, 309_070);
        assert_eq!(ixs[0], top_up, "only the missing rent");
        let allocate = solana_system_interface::instruction::allocate_with_seed(
            &address,
            &payer,
            "pyth-publish",
            338,
            &WORMHOLE_RECEIVER_ID,
        );
        assert_eq!(ixs[1..], [allocate]);
    }

    #[test]
    fn an_address_holding_the_rent_or_more_is_only_allocated() {
        let payer = Pubkey::new_unique();
        let ixs = take_seeded_encoded_vaa_ixs(&payer, "pyth-publish", 292, 1_199_950, 5_000_000);
        assert_eq!(ixs.len(), 1);
        let signers: Vec<Pubkey> = ixs[0]
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, [payer], "the payer signs as the base");
    }
}
