//! One publication of `publish-mainnet-prices`: per VAA group, the encoded VAA key derived
//! from the publisher (`vaa_rotation`: a leftover from an interrupted run is closed first), the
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
    budget_instructions, send_priced, PricedFailure, PricedTransaction, MAX_COMPUTE_UNITS,
};
use crate::chain::sender::TransactionSender;
use crate::chain::SolanaRpc;
use crate::instructions::push_oracle::{update_price_feed_ix, MAJORS_SHARD};
use crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use crate::instructions::wormhole::{close_encoded_vaa_ix, encoded_vaa_space};
use crate::publish_plan::VaaGroup;
use crate::pyth_posting::{vaa_postings, VaaAccounts};
use crate::vaa_rotation::{
    foreign_vaa_accounts, publication_vaa_addresses, vaa_rotation, vaa_slot, VaaSlot,
};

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
    /// The transaction that landed and failed, ending the publication: charged its fee
    /// all the same, so it counts in [`PublishOutcome::fees`].
    pub failed: Option<PricedTransaction>,
    /// Accounts of another program at the publisher's VAA addresses, as (address, owner):
    /// none can exist without the publisher's signature, so each is reported, and the
    /// publication goes to the other address.
    pub foreign_vaa_accounts: Vec<(Pubkey, Pubkey)>,
    pub error: Option<String>,
}

impl PublishOutcome {
    /// Every transaction the cluster charged: the landed ones, then the one that landed and
    /// failed, if any.
    ///
    /// Example: `outcome.charged().count() >= outcome.landed.len()`.
    pub fn charged(&self) -> impl Iterator<Item = &PricedTransaction> {
        self.landed.iter().chain(&self.failed)
    }

    /// Fees of every charged transaction (signatures and priority), a failed one included:
    /// what the publisher spends, and what the daily cap counts.
    ///
    /// Example: `ledger.record(now_ms, outcome.fees())?`.
    pub fn fees(&self) -> u64 {
        self.charged().map(|tx| tx.sent.fee).sum()
    }

    /// Lamports the publisher's balance moved besides the fees: rent locked in an encoded VAA
    /// (positive, the first publication) or returned from one (negative, the last close).
    /// Negative too when a VAA taken over from a stranger's lamports is closed: the close
    /// returns more than the publisher put in.
    ///
    /// Example: `outcome.rent_moved() == 0` once publications alternate.
    pub fn rent_moved(&self) -> i128 {
        let lost: i128 = self.charged().map(|tx| -tx.sent.balance_deltas[0]).sum();
        lost - i128::from(self.fees())
    }
}

/// Post every group, in order; the first failure ends the publication.
///
/// Example: `let outcome = publish_groups(&ctx, &vaa_groups(&payloads, &due)?);`
pub fn publish_groups(ctx: &PublishContext, groups: &[VaaGroup]) -> PublishOutcome {
    let mut outcome = PublishOutcome::default();
    for group in groups {
        if let Err(failure) = publish_group(ctx, group, &mut outcome) {
            outcome.error = Some(failure.detail);
            outcome.failed = failure.charged;
            break;
        }
    }
    outcome
}

fn publish_group(
    ctx: &PublishContext,
    group: &VaaGroup,
    outcome: &mut PublishOutcome,
) -> Result<(), PricedFailure> {
    let accounts = next_vaa_accounts(ctx, outcome)?;
    let rent = ctx
        .rpc
        .rent_minimum(encoded_vaa_space(group.vaa.len()))
        .map_err(|e| e.to_string())?;
    for instructions in publication_transactions(&accounts, group, rent)? {
        outcome.landed.push(send(ctx, &instructions, &[])?);
    }
    Ok(())
}

/// Reads what sits at the two VAA addresses (by owner, not mere existence), notes another
/// program's accounts there, and closes a VAA on its own when no usable address is free.
fn next_vaa_accounts(
    ctx: &PublishContext,
    outcome: &mut PublishOutcome,
) -> Result<VaaAccounts, PricedFailure> {
    let payer = ctx.publisher.pubkey();
    let addresses = publication_vaa_addresses(&payer);
    let slots = vaa_slots(ctx.rpc, &addresses)?;
    for foreign in foreign_vaa_accounts(&addresses, &slots) {
        if !outcome.foreign_vaa_accounts.contains(&foreign) {
            outcome.foreign_vaa_accounts.push(foreign);
        }
    }
    let rotation = vaa_rotation(payer, slots)?;
    if let Some(vaa) = rotation.lone_close {
        outcome
            .landed
            .push(send(ctx, &[close_encoded_vaa_ix(&payer, &vaa)], &[])?);
    }
    Ok(rotation.accounts)
}

fn vaa_slots(rpc: &dyn SolanaRpc, addresses: &[Pubkey; 2]) -> Result<[VaaSlot; 2], String> {
    let found = rpc.accounts(addresses).map_err(|e| e.to_string())?;
    if found.len() != 2 {
        return Err(format!(
            "{} accounts for the two VAA addresses, expected 2",
            found.len()
        ));
    }
    Ok([0, 1].map(|i| vaa_slot(found[i].as_ref())))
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
) -> Result<PricedTransaction, PricedFailure> {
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
