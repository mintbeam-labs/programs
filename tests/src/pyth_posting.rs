//! Posting a real signed update through the real receiver, the way the Pyth SDKs
//! do it: (1) put the VAA in an encoded-VAA account and have Wormhole verify it,
//! (2) `post_update` the Merkle-proven price and close the encoded VAA.

use anchor_lang::prelude::Pubkey;
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::env::{TestEnv, TxFailure, TxReport};
use crate::pyth_receiver::{post_update_ix, GUARDIAN_SET_1};
use crate::signed_updates::SignedUpdate;
use crate::wormhole_vaa::*;

/// The transactions one posting took, in order.
#[derive(Debug, Clone)]
pub struct PostingReceipt {
    pub encoded_vaa: Pubkey,
    pub transactions: Vec<TxReport>,
}

impl PostingReceipt {
    /// Compute units summed over every transaction of the posting.
    ///
    /// Example: `receipt.total_compute_units() == 117_906` for the BTC open.
    pub fn total_compute_units(&self) -> u64 {
        self.transactions
            .iter()
            .map(|report| report.compute_units)
            .sum()
    }
}

/// Transaction 1: create, init, write the whole VAA and verify its signatures.
///
/// Example: `let (encoded_vaa, report) = verify_vaa(&mut env, &open.vaa)?;`
pub fn verify_vaa(env: &mut TestEnv, vaa: &[u8]) -> Result<(Pubkey, TxReport), TxFailure> {
    let draft = Keypair::new();
    let payer = env.payer.pubkey();
    let rent = env
        .svm
        .minimum_balance_for_rent_exemption(encoded_vaa_space(vaa.len()));
    let instructions = [
        create_encoded_vaa_ix(&payer, &draft.pubkey(), vaa.len(), rent),
        init_encoded_vaa_ix(&payer, &draft.pubkey()),
        write_encoded_vaa_ix(&payer, &draft.pubkey(), 0, vaa),
        verify_encoded_vaa_ix(&payer, &draft.pubkey(), &GUARDIAN_SET_1),
    ];
    let report = env.send(&instructions, &[&draft])?;
    Ok((draft.pubkey(), report))
}

/// Transaction 2: post the price from the verified VAA, then close the VAA account.
///
/// Example: `post_from_verified_vaa(&mut env, &encoded_vaa, &price_update, &open)?;`
pub fn post_from_verified_vaa(
    env: &mut TestEnv,
    encoded_vaa: &Pubkey,
    price_update: &Keypair,
    update: &SignedUpdate,
) -> Result<TxReport, TxFailure> {
    let payer = env.payer.pubkey();
    let instructions = [
        post_update_ix(
            &payer,
            encoded_vaa,
            &price_update.pubkey(),
            &update.merkle_update,
        ),
        close_encoded_vaa_ix(&payer, encoded_vaa),
    ];
    env.send(&instructions, &[price_update])
}

/// Both transactions; `price_update` may be new or one this payer posted before.
///
/// Example: `let receipt = post_signed_update(&mut env, &open, &price_update)?;`
pub fn post_signed_update(
    env: &mut TestEnv,
    update: &SignedUpdate,
    price_update: &Keypair,
) -> Result<PostingReceipt, TxFailure> {
    let (encoded_vaa, verify) = verify_vaa(env, &update.vaa)?;
    let post = post_from_verified_vaa(env, &encoded_vaa, price_update, update)?;
    Ok(PostingReceipt {
        encoded_vaa,
        transactions: vec![verify, post],
    })
}
