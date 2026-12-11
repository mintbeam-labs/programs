//! One publication of `publish-mainnet-prices`: per VAA group, the encoded VAA key derived
//! from the publisher (a leftover from an interrupted run is closed first), the
//! transactions of [`vaa_postings`] with one push oracle `update_price_feed` per major,
//! each checked to call only the four programs a Pyth posting needs, sent with a measured
//! priority fee. What it cost is the publisher's balance change over the landed ones.

use anchor_lang::prelude::{pubkey, Pubkey};
use anchor_lang::system_program;
use pyth_solana_receiver_sdk::PYTH_PUSH_ORACLE_ID;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::chain::priced_sender::{
    budget_instructions, send_priced, PricedTransaction, MAX_COMPUTE_UNITS,
};
use crate::chain::sender::TransactionSender;
use crate::chain::SolanaRpc;
use crate::instructions::push_oracle::{update_price_feed_ix, MAJORS_SHARD};
use crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use crate::instructions::wormhole::{
    close_encoded_vaa_ix, encoded_vaa_space, seeded_encoded_vaa_address,
};
use crate::publish_plan::VaaGroup;
use crate::pyth_posting::{vaa_postings, VaaAccounts};

/// The compute budget program, which every priced transaction calls first.
pub const COMPUTE_BUDGET_ID: Pubkey = pubkey!("ComputeBudget111111111111111111111111111111");
/// Every program a publication may call: the System program (the encoded VAA account),
/// Wormhole's receiver (write, verify, close), the push oracle (which alone calls the
/// Pyth receiver, by CPI) and the compute budget.
pub const PUBLICATION_PROGRAMS: [Pubkey; 4] = [
    system_program::ID,
    WORMHOLE_RECEIVER_ID,
    PYTH_PUSH_ORACLE_ID,
    COMPUTE_BUDGET_ID,
];

/// The cluster, the paying publisher and the unit price of its priority fee.
pub struct PublishContext<'a> {
    pub rpc: &'a dyn SolanaRpc,
    pub sender: &'a TransactionSender<'a>,
    pub publisher: &'a Keypair,
    pub micro_lamports_per_unit: u64,
}

/// The transactions that landed, and why the publication stopped early, if it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishOutcome {
    pub landed: Vec<PricedTransaction>,
    pub error: Option<String>,
}

impl PublishOutcome {
    /// Fees of the landed transactions (signatures and priority): what the publisher spends,
    /// and what the daily cap counts.
    ///
    /// Example: `ledger.record(now_ms, outcome.fees())?`.
    pub fn fees(&self) -> u64 {
        self.landed.iter().map(|tx| tx.sent.fee).sum()
    }

    /// Lamports the publisher's balance moved besides the fees: rent locked in an encoded VAA
    /// (positive, the first publication) or returned from one (negative, the last close).
    ///
    /// Example: `outcome.rent_moved() == 0` once publications alternate.
    pub fn rent_moved(&self) -> i128 {
        let lost: i128 = self
            .landed
            .iter()
            .map(|tx| -tx.sent.balance_deltas[0])
            .sum();
        lost - i128::from(self.fees())
    }
}

/// The two seeds publications alternate between (`create_account_with_seed` from the
/// publisher's key). Each publication creates its VAA at one and, in the same first
/// transaction, closes the previous one at the other: one VAA's rent (1,199,950 lamports
/// on mainnet for a 292-byte VAA) stays locked between publications, refundable, and no close needs a
/// transaction of its own.
pub const PUBLICATION_VAA_SEEDS: [&str; 2] = ["mintbeam-publish-vaa-a", "mintbeam-publish-vaa-b"];

/// Post every group, in order; the first failure ends the publication.
///
/// Example: `let outcome = publish_groups(&ctx, &vaa_groups(&payloads, &due)?);`
pub fn publish_groups(ctx: &PublishContext, groups: &[VaaGroup]) -> PublishOutcome {
    let mut outcome = PublishOutcome::default();
    for group in groups {
        if let Err(error) = publish_group(ctx, group, &mut outcome.landed) {
            outcome.error = Some(error);
            break;
        }
    }
    outcome
}

fn publish_group(
    ctx: &PublishContext,
    group: &VaaGroup,
    landed: &mut Vec<PricedTransaction>,
) -> Result<(), String> {
    let accounts = next_vaa_accounts(ctx, landed)?;
    let rent = ctx
        .rpc
        .rent_minimum(encoded_vaa_space(group.vaa.len()))
        .map_err(|e| e.to_string())?;
    for instructions in publication_transactions(&accounts, group, rent)? {
        landed.push(send(ctx, &instructions, &[])?);
    }
    Ok(())
}

/// The publisher's two encoded VAA addresses, in seed order.
///
/// Example: `publication_vaa_addresses(&publisher.pubkey())[0]`.
pub fn publication_vaa_addresses(payer: &Pubkey) -> [Pubkey; 2] {
    PUBLICATION_VAA_SEEDS.map(|seed| seeded_encoded_vaa_address(payer, seed))
}

/// The next posting's VAA accounts, given which of the two addresses hold a VAA now: the
/// VAA goes to a free one and closes the other. The caller closes the second first when
/// both exist (an interrupted publication).
///
/// Example: `vaa_rotation(payer, [true, false]).encoded_vaa == publication_vaa_addresses(&payer)[1]`.
pub fn vaa_rotation(payer: Pubkey, exists: [bool; 2]) -> VaaAccounts {
    let [seed_a, seed_b] = PUBLICATION_VAA_SEEDS;
    let [a, b] = publication_vaa_addresses(&payer);
    match exists[0] {
        true => VaaAccounts::seeded_after(payer, seed_b, Some(a)),
        false => VaaAccounts::seeded_after(payer, seed_a, exists[1].then_some(b)),
    }
}

/// Reads which VAA addresses are taken, closing the second on its own if both are.
fn next_vaa_accounts(
    ctx: &PublishContext,
    landed: &mut Vec<PricedTransaction>,
) -> Result<VaaAccounts, String> {
    let payer = ctx.publisher.pubkey();
    let [a, b] = publication_vaa_addresses(&payer);
    let found = ctx.rpc.accounts(&[a, b]).map_err(|e| e.to_string())?;
    let exists = [found[0].is_some(), found[1].is_some()];
    if exists == [true, true] {
        landed.push(send(ctx, &[close_encoded_vaa_ix(&payer, &b)], &[])?);
    }
    Ok(vaa_rotation(payer, [exists[0], false]))
}

/// The transactions of one group (without the compute budget the sender adds), refused if
/// any would call a program outside [`PUBLICATION_PROGRAMS`]; `vaa_rent` funds the VAA.
///
/// Example: `publication_transactions(&accounts, &groups[0], rent)?[0]` creates the VAA.
pub fn publication_transactions(
    accounts: &VaaAccounts,
    group: &VaaGroup,
    vaa_rent: u64,
) -> Result<Vec<Vec<Instruction>>, String> {
    let (payer, encoded) = (&accounts.payer, &accounts.encoded_vaa);
    let posts: Vec<Instruction> = group
        .posts
        .iter()
        .map(|post| update_price_feed_ix(payer, encoded, MAJORS_SHARD, &post.feed_id, &post.update))
        .collect();
    let budget = budget_instructions(MAX_COMPUTE_UNITS, u64::MAX);
    let transactions = vaa_postings(accounts, &group.vaa, vaa_rent, &posts, &budget)?;
    transactions
        .iter()
        .try_for_each(|tx| check_programs(&[budget.as_slice(), tx].concat()))?;
    Ok(transactions)
}

/// Refuse an instruction for a program outside [`PUBLICATION_PROGRAMS`].
///
/// Example: `check_programs(&transaction)?` before anything is signed.
pub fn check_programs(instructions: &[Instruction]) -> Result<(), String> {
    match instructions
        .iter()
        .find(|ix| !PUBLICATION_PROGRAMS.contains(&ix.program_id))
    {
        None => Ok(()),
        Some(ix) => Err(format!(
            "an instruction for program {}, expected only {PUBLICATION_PROGRAMS:?}",
            ix.program_id
        )),
    }
}

fn send(
    ctx: &PublishContext,
    instructions: &[Instruction],
    extra: &[&Keypair],
) -> Result<PricedTransaction, String> {
    let watched = [ctx.publisher.pubkey()];
    send_priced(
        ctx.sender,
        ctx.rpc,
        instructions,
        extra,
        &watched,
        ctx.micro_lamports_per_unit,
    )
}

#[cfg(test)]
#[path = "price_publisher_tests.rs"]
mod tests;
