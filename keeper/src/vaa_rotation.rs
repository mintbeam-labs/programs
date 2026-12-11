//! Where a publication writes its encoded VAA, read from what sits at the publisher's two
//! seeded addresses. Only the publisher can create, allocate or assign an account there
//! (each needs its key's signature as the base), but anybody can send lamports to any
//! address, and a System transfer of an empty account's rent-exempt minimum (329,600
//! lamports on mainnet in December 2026) leaves a live 0-byte account. So an
//! address holds a VAA only when Wormhole's receiver owns it, and one holding a stranger's
//! lamports is taken over rather than closed: counting any account as a VAA let a transfer
//! of under 0.001 SOL stop the publisher for good, the class of the pre-funded feed PDA
//! that 82e585d covers.

use anchor_lang::prelude::Pubkey;
use anchor_lang::system_program;

use crate::chain::ChainAccount;
use crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use crate::instructions::wormhole::seeded_encoded_vaa_address;
use crate::pyth_posting::VaaAccounts;

/// The two seeds publications alternate between (`create_account_with_seed` from the
/// publisher's key). Each publication creates its VAA at one and, in the same first
/// transaction, closes the previous one at the other: one VAA's rent (1,199,950 lamports
/// on mainnet for a 292-byte VAA) stays locked between publications, refundable, and no
/// close needs a transaction of its own.
pub const PUBLICATION_VAA_SEEDS: [&str; 2] = ["mintbeam-publish-vaa-a", "mintbeam-publish-vaa-b"];

/// The publisher's two encoded VAA addresses, in seed order.
///
/// Example: `publication_vaa_addresses(&publisher.pubkey())[0]`.
pub fn publication_vaa_addresses(payer: &Pubkey) -> [Pubkey; 2] {
    PUBLICATION_VAA_SEEDS.map(|seed| seeded_encoded_vaa_address(payer, seed))
}

/// What sits at one of the publisher's encoded VAA addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaaSlot {
    /// Nothing: the VAA is created there.
    Free,
    /// Lamports someone sent, under the System program and without data: taken over.
    Funded(u64),
    /// A VAA of the publisher's: Wormhole's receiver owns it.
    Vaa,
    /// An account of this owner, which the publisher never touches and reports.
    Foreign(Pubkey),
}

/// What `account` makes of its address.
///
/// A Wormhole-owned account here is always the publisher's own VAA, which
/// `close_encoded_vaa` accepts: the publisher creates it and runs `init_encoded_vaa` in
/// the same transaction, signing as its write authority, so there is never a moment when
/// the account is Wormhole's but not yet initialized, and no other key can become its
/// write authority (the close checks that signer, per Wormhole's IDL).
///
/// Example: `vaa_slot(None) == VaaSlot::Free`.
pub fn vaa_slot(account: Option<&ChainAccount>) -> VaaSlot {
    let Some(account) = account else {
        return VaaSlot::Free;
    };
    if account.owner == WORMHOLE_RECEIVER_ID {
        return VaaSlot::Vaa;
    }
    // A System account with data was allocated, which needs the publisher's signature as
    // much as another owner does, and `allocate_with_seed` would refuse it as in use.
    match account.owner == system_program::ID && account.data.is_empty() {
        true => VaaSlot::Funded(account.lamports),
        false => VaaSlot::Foreign(account.owner),
    }
}

/// The next posting's accounts, and a VAA to close in a transaction of its own first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaaRotation {
    pub lone_close: Option<Pubkey>,
    pub accounts: VaaAccounts,
}

/// Where the next VAA goes, given what sits at the two addresses in seed order: the first
/// address without a VAA or a foreign account, closing a VAA at the other in the same
/// transaction. When every usable address holds a VAA (both, after an interrupted
/// publication, or the only one), the last of them is closed on its own first. `Err` when
/// foreign accounts hold both.
///
/// Example: `vaa_rotation(payer, [VaaSlot::Vaa, VaaSlot::Free])?.accounts.encoded_vaa == publication_vaa_addresses(&payer)[1]`.
pub fn vaa_rotation(payer: Pubkey, slots: [VaaSlot; 2]) -> Result<VaaRotation, String> {
    let addresses = publication_vaa_addresses(&payer);
    let target = target_slot(&slots).ok_or_else(|| both_foreign(&addresses, &slots))?;
    let other = 1 - target;
    let held = match slots[target] {
        VaaSlot::Funded(lamports) => lamports,
        _ => 0,
    };
    let previous = (slots[other] == VaaSlot::Vaa).then_some(addresses[other]);
    let seed = PUBLICATION_VAA_SEEDS[target];
    Ok(VaaRotation {
        lone_close: (slots[target] == VaaSlot::Vaa).then_some(addresses[target]),
        accounts: VaaAccounts::seeded_after(payer, seed, held, previous),
    })
}

fn target_slot(slots: &[VaaSlot; 2]) -> Option<usize> {
    let usable = || (0..2).filter(|i| !matches!(slots[*i], VaaSlot::Foreign(_)));
    usable()
        .find(|i| slots[*i] != VaaSlot::Vaa)
        .or_else(|| usable().last())
}

fn both_foreign(addresses: &[Pubkey; 2], slots: &[VaaSlot; 2]) -> String {
    let held: Vec<String> = foreign_vaa_accounts(addresses, slots)
        .iter()
        .map(|(address, owner)| format!("{address} owned by {owner}"))
        .collect();
    format!(
        "both encoded VAA addresses hold another program's account ({}), expected nothing, \
         lamports without data, or a VAA of Wormhole's receiver",
        held.join(", ")
    )
}

/// The addresses whose account belongs to another program, with that owner.
///
/// Example: `foreign_vaa_accounts(&addresses, &[VaaSlot::Foreign(owner), VaaSlot::Free]) == [(addresses[0], owner)]`.
pub fn foreign_vaa_accounts(
    addresses: &[Pubkey; 2],
    slots: &[VaaSlot; 2],
) -> Vec<(Pubkey, Pubkey)> {
    let foreign = |(address, slot): (&Pubkey, &VaaSlot)| match slot {
        VaaSlot::Foreign(owner) => Some((*address, *owner)),
        _ => None,
    };
    addresses.iter().zip(slots).filter_map(foreign).collect()
}

#[cfg(test)]
#[path = "vaa_rotation_tests.rs"]
mod tests;
