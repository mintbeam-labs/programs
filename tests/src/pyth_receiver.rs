//! The real Pyth receiver (`rec5EK…`) inside LiteSVM: its binary and the Wormhole
//! receiver's, dumped read-only from mainnet-beta, plus the three mainnet accounts
//! they read (receiver config, treasury 0, guardian set 1). Instruction builders
//! for `post_update`, `post_update_atomic` and `reclaim_rent`.

use anchor_lang::prelude::{pubkey, AccountMeta, Pubkey};
use anchor_lang::system_program;
use mintbeam_keeper::MerklePriceUpdate;
use pyth_solana_receiver_sdk::pda::{get_config_address, get_treasury_address};
use pyth_solana_receiver_sdk::{PostUpdateAtomicParams, PostUpdateParams};
use solana_instruction::Instruction;

use crate::account_dumps::{load_account_dump, pyth_account_dump_path};
use crate::env::TestEnv;
use crate::fixtures::fixture_program_path;

/// Wormhole receiver named in the receiver config's `wormhole` field.
pub const WORMHOLE_RECEIVER_ID: Pubkey = pubkey!("HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ");
/// Guardian set 1 of that Wormhole receiver: the set Hermes VAAs name (5 keys).
pub const GUARDIAN_SET_1: Pubkey = pubkey!("8d9szTd157GKCLcxBqiLUgB7mek3v65rbsy2ErRyjwQ5");
/// The only treasury the SDKs use; the config's update fee is 0 lamports.
pub const TREASURY_ID: u8 = 0;

/// Error numbers the deployed binaries return (read from their logs in LiteSVM).
pub const WORMHOLE_NO_QUORUM: u32 = 6515;
pub const WORMHOLE_INVALID_SIGNATURE: u32 = 10224;
pub const WORMHOLE_INVALID_GUARDIAN_KEY_RECOVERY: u32 = 7800;
pub const RECEIVER_INVALID_PRICE_UPDATE: u32 = 6002;

/// `sha256("global:<name>")[..8]`; `post_update*` match the receiver SDK's CPI code.
pub const POST_UPDATE: [u8; 8] = [133, 95, 207, 175, 11, 79, 118, 44];
pub const POST_UPDATE_ATOMIC: [u8; 8] = [49, 172, 84, 192, 175, 180, 52, 234];
pub const RECLAIM_RENT: [u8; 8] = [218, 200, 19, 197, 227, 89, 192, 22];

/// Load both real programs and the three mainnet accounts into `env`.
///
/// Example: `let mut env = TestEnv::new(); install_pyth_receiver(&mut env);`
pub fn install_pyth_receiver(env: &mut TestEnv) {
    env.add_program_file(
        pyth_solana_receiver_sdk::ID,
        fixture_program_path("pyth_solana_receiver"),
    );
    env.add_program_file(
        WORMHOLE_RECEIVER_ID,
        fixture_program_path("wormhole_receiver"),
    );
    for address in [
        get_config_address(),
        get_treasury_address(TREASURY_ID),
        GUARDIAN_SET_1,
    ] {
        let (dumped, account) = load_account_dump(&pyth_account_dump_path(&address));
        assert_eq!(dumped, address, "dump file of {address} holds {dumped}");
        env.svm
            .set_account(dumped, account)
            .expect("install mainnet account");
    }
}

/// Post one Merkle-proven price from a VERIFIED encoded VAA into `price_update`.
///
/// Example: `post_update_ix(&payer, &encoded_vaa, &price_update.pubkey(), &merkle_update)`.
pub fn post_update_ix(
    payer: &Pubkey,
    encoded_vaa: &Pubkey,
    price_update: &Pubkey,
    update: &MerklePriceUpdate,
) -> Instruction {
    let params = PostUpdateParams {
        merkle_price_update: update.clone(),
        treasury_id: TREASURY_ID,
    };
    let accounts = posting_accounts(payer, encoded_vaa, price_update);
    let data = with_discriminator(POST_UPDATE, &params);
    Instruction::new_with_bytes(pyth_solana_receiver_sdk::ID, &data, accounts)
}

/// Verify the VAA's signatures and post the price in one instruction. The receiver
/// stores `Partial { num_signatures }` when the VAA has fewer than the Wormhole quorum.
///
/// Example: `post_update_atomic_ix(&payer, &price_update.pubkey(), &vaa, &merkle_update)`.
pub fn post_update_atomic_ix(
    payer: &Pubkey,
    price_update: &Pubkey,
    vaa: &[u8],
    update: &MerklePriceUpdate,
) -> Instruction {
    let params = PostUpdateAtomicParams {
        vaa: vaa.to_vec(),
        merkle_price_update: update.clone(),
        treasury_id: TREASURY_ID,
    };
    let accounts = posting_accounts(payer, &GUARDIAN_SET_1, price_update);
    let data = with_discriminator(POST_UPDATE_ATOMIC, &params);
    Instruction::new_with_bytes(pyth_solana_receiver_sdk::ID, &data, accounts)
}

/// Accounts of both posting instructions (SDK `cpi::accounts`). The second one is
/// the signature source: the verified encoded VAA, or the guardian set for atomic.
/// The payer is also the write authority, so only it may overwrite or reclaim.
fn posting_accounts(
    payer: &Pubkey,
    signature_source: &Pubkey,
    price_update: &Pubkey,
) -> Vec<AccountMeta> {
    vec![
        AccountMeta::new(*payer, true),
        AccountMeta::new_readonly(*signature_source, false),
        AccountMeta::new_readonly(get_config_address(), false),
        AccountMeta::new(get_treasury_address(TREASURY_ID), false),
        AccountMeta::new(*price_update, true),
        AccountMeta::new_readonly(system_program::ID, false),
        AccountMeta::new_readonly(*payer, true),
    ]
}

/// Close a price update account and return its rent to its write authority.
///
/// Example: `reclaim_rent_ix(&payer, &price_update.pubkey())`.
pub fn reclaim_rent_ix(write_authority: &Pubkey, price_update: &Pubkey) -> Instruction {
    let accounts = vec![
        AccountMeta::new(*write_authority, true),
        AccountMeta::new(*price_update, false),
    ];
    Instruction::new_with_bytes(pyth_solana_receiver_sdk::ID, &RECLAIM_RENT, accounts)
}

fn with_discriminator<T: anchor_lang::AnchorSerialize>(
    discriminator: [u8; 8],
    params: &T,
) -> Vec<u8> {
    let mut data = discriminator.to_vec();
    params
        .serialize(&mut data)
        .expect("borsh-serialize receiver params");
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sighash(name: &str) -> [u8; 8] {
        Sha256::digest(format!("global:{name}").as_bytes())[..8]
            .try_into()
            .expect("8 bytes")
    }

    #[test]
    fn discriminators_are_anchor_sighashes() {
        assert_eq!(POST_UPDATE, sighash("post_update"));
        assert_eq!(POST_UPDATE_ATOMIC, sighash("post_update_atomic"));
        assert_eq!(RECLAIM_RENT, sighash("reclaim_rent"));
    }

    #[test]
    fn guardian_set_1_is_the_wormhole_pda_for_index_1() {
        let (pda, _) = Pubkey::find_program_address(
            &[b"GuardianSet", &1u32.to_be_bytes()],
            &WORMHOLE_RECEIVER_ID,
        );
        assert_eq!(pda, GUARDIAN_SET_1);
    }

    #[test]
    fn the_dumped_config_names_this_wormhole_receiver() {
        use anchor_lang::AccountDeserialize;
        let (_, account) = load_account_dump(&pyth_account_dump_path(&get_config_address()));
        let config =
            pyth_solana_receiver_sdk::config::Config::try_deserialize(&mut account.data.as_slice())
                .unwrap();
        assert_eq!(config.wormhole, WORMHOLE_RECEIVER_ID);
        assert_eq!(
            (
                config.single_update_fee_in_lamports,
                config.minimum_signatures
            ),
            (0, 3)
        );
    }
}
