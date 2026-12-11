//! The Pyth posting, as the Pyth SDKs do it: (1) create the encoded VAA account, write as
//! much of the VAA as fits and, if all of it fit, verify it; (2) write the rest and verify
//! (if not done yet), run the posts that read the verified VAA, and close it. The rounds
//! post one price with the receiver's `post_update` in exactly two transactions
//! ([`posting_transactions`]); the mainnet publisher posts several through the push oracle
//! and lets [`vaa_postings`] pack them into as many transactions as their sizes need.
//! Sizes are measured, so a VAA with more signatures still fits.

use anchor_lang::prelude::Pubkey;
use pythnet_sdk::wire::v1::MerklePriceUpdate;
use solana_instruction::Instruction;
use solana_transaction::Transaction;

use crate::instructions::pyth_receiver::{guardian_set_address, post_update_ix};
use crate::instructions::wormhole::{
    close_encoded_vaa_ix, create_encoded_vaa_ix, create_seeded_encoded_vaa_ix, init_encoded_vaa_ix,
    seeded_encoded_vaa_address, take_seeded_encoded_vaa_ixs, verify_encoded_vaa_ix,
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

/// Who pays for a VAA posting and the encoded VAA account it creates and closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaaAccounts {
    pub payer: Pubkey,
    pub encoded_vaa: Pubkey,
    pub creation: VaaCreation,
    pub closing: VaaClosing,
}

/// When the posting closes an encoded VAA (the close refunds its rent to the payer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaaClosing {
    /// Its own, after the posts (the rounds).
    Last,
    /// Not its own: the previous posting's, if any, at the start of the first transaction.
    /// The mainnet publisher's two posts fill the second transaction (1,204 of 1,232
    /// bytes), so closing last would cost a third transaction and signature each time.
    Previous(Option<Pubkey>),
}

/// How the encoded VAA account comes to exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaaCreation {
    /// `create_account` at a key that signs the first transaction too (the rounds).
    SignedKey,
    /// `create_account_with_seed` from the payer and this seed: the payer alone signs (the
    /// mainnet publisher, one 5,000-lamport signature less per publication).
    PayerSeed(&'static str),
    /// The payer's seeded address where someone sent `held` lamports (a 0-byte System
    /// account, which `create_account_with_seed` refuses): topped up to the rent and taken
    /// over with `allocate_with_seed` (`take_seeded_encoded_vaa_ixs`).
    FundedSeed { seed: &'static str, held: u64 },
}

impl VaaAccounts {
    /// The payer's encoded VAA at the address derived from `seed`, where `held` lamports
    /// already are (0 when nothing is there), closing `previous` first.
    ///
    /// Example: `VaaAccounts::seeded_after(publisher.pubkey(), "vaa-a", 0, Some(vaa_b))`.
    pub fn seeded_after(
        payer: Pubkey,
        seed: &'static str,
        held: u64,
        previous: Option<Pubkey>,
    ) -> Self {
        let creation = match held {
            0 => VaaCreation::PayerSeed(seed),
            _ => VaaCreation::FundedSeed { seed, held },
        };
        VaaAccounts {
            payer,
            encoded_vaa: seeded_encoded_vaa_address(&payer, seed),
            creation,
            closing: VaaClosing::Previous(previous),
        }
    }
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

/// Both transactions of a round's posting; `vaa_rent` funds the encoded VAA account.
///
/// Example: `posting_transactions(&keys, &update.signed.vaa, &update.merkle_update, rent)?`.
pub fn posting_transactions(
    keys: &PostingKeys,
    vaa: &[u8],
    update: &MerklePriceUpdate,
    vaa_rent: u64,
) -> Result<PostingTransactions, String> {
    let accounts = VaaAccounts {
        payer: keys.payer,
        encoded_vaa: keys.encoded_vaa,
        creation: VaaCreation::SignedKey,
        closing: VaaClosing::Last,
    };
    let post = post_update_ix(&keys.payer, &keys.encoded_vaa, &keys.price_update, update);
    let transactions = vaa_postings(&accounts, vaa, vaa_rent, &[post], &[])?;
    match <[Vec<Instruction>; 2]>::try_from(transactions) {
        Ok([verify, post]) => Ok(PostingTransactions { verify, post }),
        Err(found) => Err(format!(
            "posting needs {} transactions, expected 2",
            found.len()
        )),
    }
}

/// Transactions that verify `vaa` once and run `posts` (each reading the verified encoded
/// VAA), closing an encoded VAA as `accounts.closing` says. The first transaction is also
/// signed by the encoded VAA key when it is created as [`VaaCreation::SignedKey`].
/// `carried` are instructions the sender adds to every transaction (a compute budget):
/// counted in each size here, not returned.
///
/// Example: `vaa_postings(&accounts, &vaa, rent, &[btc, eth], &budget)?.len() >= 2`.
pub fn vaa_postings(
    accounts: &VaaAccounts,
    vaa: &[u8],
    vaa_rent: u64,
    posts: &[Instruction],
    carried: &[Instruction],
) -> Result<Vec<Vec<Instruction>>, String> {
    let (first, tail) = verify_split(accounts, vaa, vaa_rent, carried)?;
    let mut steps = posts.to_vec();
    if accounts.closing == VaaClosing::Last {
        steps.push(close_encoded_vaa_ix(&accounts.payer, &accounts.encoded_vaa));
    }
    let mut transactions = vec![first];
    transactions.extend(packed(tail, &steps, &accounts.payer, carried));
    checked(&transactions, &accounts.payer, carried)?;
    Ok(transactions)
}

/// The first transaction and what the next must start with: nothing when the whole VAA
/// was written and verified in the first, else the rest of it and the verification.
fn verify_split(
    accounts: &VaaAccounts,
    vaa: &[u8],
    vaa_rent: u64,
    carried: &[Instruction],
) -> Result<(Vec<Instruction>, Vec<Instruction>), String> {
    let guardian_set = guardian_set_address(guardian_set_index(vaa)?);
    let whole = first_instructions(accounts, vaa, vaa_rent, vaa.len(), Some(guardian_set));
    if fits(&whole, &accounts.payer, carried) {
        return Ok((whole, Vec::new()));
    }
    let written = first_chunk_len(accounts, vaa, vaa_rent, carried);
    let (payer, encoded) = (&accounts.payer, &accounts.encoded_vaa);
    let tail = vec![
        write_encoded_vaa_ix(payer, encoded, written as u32, &vaa[written..]),
        verify_encoded_vaa_ix(payer, encoded, &guardian_set),
    ];
    let first = first_instructions(accounts, vaa, vaa_rent, written, None);
    Ok((first, tail))
}

fn first_instructions(
    accounts: &VaaAccounts,
    vaa: &[u8],
    vaa_rent: u64,
    written: usize,
    verify_with: Option<Pubkey>,
) -> Vec<Instruction> {
    let (payer, encoded) = (&accounts.payer, &accounts.encoded_vaa);
    let mut instructions = previous_close(accounts);
    instructions.extend(vaa_creation_ixs(accounts, vaa.len(), vaa_rent));
    instructions.extend([
        init_encoded_vaa_ix(payer, encoded),
        write_encoded_vaa_ix(payer, encoded, 0, &vaa[..written]),
    ]);
    instructions.extend(verify_with.map(|set| verify_encoded_vaa_ix(payer, encoded, &set)));
    instructions
}

/// The close of the previous publication's VAA, first in the transaction that replaces it.
fn previous_close(accounts: &VaaAccounts) -> Vec<Instruction> {
    match accounts.closing {
        VaaClosing::Previous(Some(previous)) => {
            vec![close_encoded_vaa_ix(&accounts.payer, &previous)]
        }
        _ => Vec::new(),
    }
}

/// The encoded VAA's creation: signed by its own key, derived from a seed of the payer's,
/// or taken over at that seed's address from a stranger's lamports.
fn vaa_creation_ixs(accounts: &VaaAccounts, vaa_len: usize, vaa_rent: u64) -> Vec<Instruction> {
    let (payer, encoded) = (&accounts.payer, &accounts.encoded_vaa);
    match accounts.creation {
        VaaCreation::SignedKey => vec![create_encoded_vaa_ix(payer, encoded, vaa_len, vaa_rent)],
        VaaCreation::PayerSeed(seed) => {
            vec![create_seeded_encoded_vaa_ix(payer, seed, vaa_len, vaa_rent)]
        }
        VaaCreation::FundedSeed { seed, held } => {
            take_seeded_encoded_vaa_ixs(payer, seed, vaa_len, vaa_rent, held)
        }
    }
}

/// `start` then each step, in order, starting a new transaction when one would not fit.
fn packed(
    start: Vec<Instruction>,
    steps: &[Instruction],
    payer: &Pubkey,
    carried: &[Instruction],
) -> Vec<Vec<Instruction>> {
    let mut transactions = Vec::new();
    let mut current = start;
    for step in steps {
        let mut grown = current.clone();
        grown.push(step.clone());
        if !current.is_empty() && !fits(&grown, payer, carried) {
            transactions.push(std::mem::replace(&mut current, vec![step.clone()]));
            continue;
        }
        current = grown;
    }
    transactions.push(current);
    transactions
}

/// VAA bytes the first transaction can carry besides create, init and an empty write.
fn first_chunk_len(
    accounts: &VaaAccounts,
    vaa: &[u8],
    vaa_rent: u64,
    carried: &[Instruction],
) -> usize {
    let empty = first_instructions(accounts, vaa, vaa_rent, 0, None);
    let overhead = serialized_len(&[carried, &empty].concat(), &accounts.payer);
    let room = PACKET_DATA_SIZE.saturating_sub(overhead + LENGTH_PREFIX_MARGIN);
    room.min(vaa.len())
}

fn fits(instructions: &[Instruction], payer: &Pubkey, carried: &[Instruction]) -> bool {
    serialized_len(&[carried, instructions].concat(), payer) <= PACKET_DATA_SIZE
}

fn checked(
    transactions: &[Vec<Instruction>],
    payer: &Pubkey,
    carried: &[Instruction],
) -> Result<(), String> {
    for (index, instructions) in transactions.iter().enumerate() {
        let size = serialized_len(&[carried, instructions].concat(), payer);
        if size > PACKET_DATA_SIZE {
            return Err(format!(
                "transaction {} of the posting is {size} bytes, expected at most {PACKET_DATA_SIZE}",
                index + 1
            ));
        }
    }
    Ok(())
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

    fn accounts(keys: &PostingKeys) -> VaaAccounts {
        VaaAccounts {
            payer: keys.payer,
            encoded_vaa: keys.encoded_vaa,
            creation: VaaCreation::SignedKey,
            closing: VaaClosing::Last,
        }
    }

    /// A post that reads the encoded VAA, about as large as a push oracle update.
    fn post(keys: &PostingKeys) -> Instruction {
        post_update_ix(
            &keys.payer,
            &keys.encoded_vaa,
            &Pubkey::new_unique(),
            &update(),
        )
    }

    #[test]
    fn several_posts_share_one_verification_and_the_close_comes_last() {
        let keys = keys();
        let posts = [post(&keys), post(&keys), post(&keys)];
        let transactions = vaa_postings(&accounts(&keys), &vaa(1_000), 1, &posts, &[]).unwrap();
        let all: Vec<&Instruction> = transactions.iter().flatten().collect();
        let verifies = all
            .iter()
            .filter(|ix| ix.data[..8] == crate::instructions::wormhole::VERIFY_ENCODED_VAA_V1)
            .count();
        assert_eq!(verifies, 1);
        assert_eq!(all.iter().filter(|ix| ix.data == posts[0].data).count(), 3);
        assert_eq!(
            all.last().unwrap().data,
            close_encoded_vaa_ix(&keys.payer, &keys.encoded_vaa).data
        );
        assert!(
            transactions.len() > 2,
            "three posts do not fit beside the rest of a long VAA"
        );
        assert!(transactions
            .iter()
            .all(|tx| serialized_len(tx, &keys.payer) <= PACKET_DATA_SIZE));
    }

    #[test]
    fn carried_instructions_count_in_every_size_but_are_not_returned() {
        use solana_compute_budget_interface::ComputeBudgetInstruction;
        let keys = keys();
        let budget = vec![
            ComputeBudgetInstruction::set_compute_unit_limit(1_400_000),
            ComputeBudgetInstruction::set_compute_unit_price(u64::MAX),
        ];
        let bare = vaa_postings(&accounts(&keys), &vaa(1_000), 1, &[post(&keys)], &[]).unwrap();
        let carried =
            vaa_postings(&accounts(&keys), &vaa(1_000), 1, &[post(&keys)], &budget).unwrap();
        let first_write = |transactions: &[Vec<Instruction>]| transactions[0][2].data.len();
        assert!(
            first_write(&carried) < first_write(&bare),
            "the budget takes room from the first VAA chunk"
        );
        for transaction in &carried {
            assert!(
                serialized_len(&[budget.as_slice(), transaction].concat(), &keys.payer)
                    <= PACKET_DATA_SIZE
            );
            assert!(!transaction.contains(&budget[0]));
        }
    }

    #[test]
    fn a_deferred_close_retires_the_previous_vaa_first_and_leaves_its_own_open() {
        let keys = keys();
        let previous = Pubkey::new_unique();
        let accounts = VaaAccounts::seeded_after(keys.payer, "vaa-a", 0, Some(previous));
        let transactions =
            vaa_postings(&accounts, &vaa(292), 1, &[post(&keys), post(&keys)], &[]).unwrap();
        let closes = |encoded: &Pubkey| close_encoded_vaa_ix(&keys.payer, encoded);
        assert_eq!(transactions[0][0], closes(&previous));
        let all: Vec<&Instruction> = transactions.iter().flatten().collect();
        assert!(!all.contains(&&closes(&accounts.encoded_vaa)));
        let first = VaaAccounts::seeded_after(keys.payer, "vaa-a", 0, None);
        let opening = vaa_postings(&first, &vaa(292), 1, &[post(&keys)], &[]).unwrap();
        assert_eq!(
            opening[0][1],
            init_encoded_vaa_ix(&keys.payer, &first.encoded_vaa)
        );
    }
}
