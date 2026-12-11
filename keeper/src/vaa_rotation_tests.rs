use super::*;
use crate::pyth_posting::{VaaClosing, VaaCreation};

const FUNDED: VaaSlot = VaaSlot::Funded(890_880);

fn account(owner: Pubkey, data_len: usize) -> ChainAccount {
    ChainAccount {
        lamports: 890_880,
        owner,
        data: vec![0; data_len],
    }
}

/// Where the VAA goes (seed index), how it comes to exist, what is closed with it and alone.
fn rotated(slots: [VaaSlot; 2]) -> (usize, VaaCreation, Option<usize>, Option<usize>) {
    let payer = Pubkey::new_unique();
    let addresses = publication_vaa_addresses(&payer);
    let index = |address: Pubkey| addresses.iter().position(|a| *a == address).unwrap();
    let rotation = vaa_rotation(payer, slots).unwrap();
    let VaaClosing::Previous(previous) = rotation.accounts.closing else {
        panic!("a publication closes the previous VAA, found {rotation:?}");
    };
    (
        index(rotation.accounts.encoded_vaa),
        rotation.accounts.creation,
        previous.map(index),
        rotation.lone_close.map(index),
    )
}

#[test]
fn an_address_holds_a_vaa_only_when_wormholes_receiver_owns_it() {
    let other_program = Pubkey::new_unique();
    assert_eq!(vaa_slot(None), VaaSlot::Free);
    assert_eq!(vaa_slot(Some(&account(system_program::ID, 0))), FUNDED);
    assert_eq!(
        vaa_slot(Some(&account(WORMHOLE_RECEIVER_ID, 338))),
        VaaSlot::Vaa
    );
    assert_eq!(
        vaa_slot(Some(&account(other_program, 0))),
        VaaSlot::Foreign(other_program)
    );
    assert_eq!(
        vaa_slot(Some(&account(system_program::ID, 8))),
        VaaSlot::Foreign(system_program::ID),
        "allocated, so not a stranger's transfer"
    );
}

#[test]
fn the_rotation_without_strangers_is_unchanged() {
    let seed = |i: usize| VaaCreation::PayerSeed(PUBLICATION_VAA_SEEDS[i]);
    use VaaSlot::{Free, Vaa};
    assert_eq!(rotated([Free, Free]), (0, seed(0), None, None));
    assert_eq!(rotated([Vaa, Free]), (1, seed(1), Some(0), None));
    assert_eq!(rotated([Free, Vaa]), (0, seed(0), Some(1), None));
    assert_eq!(
        rotated([Vaa, Vaa]),
        (1, seed(1), Some(0), Some(1)),
        "an interruption's two VAAs: B alone, then the usual rotation"
    );
}

/// The take-over at seed `i` of an address holding `FUNDED`'s lamports.
fn funded(i: usize) -> VaaCreation {
    let seed = PUBLICATION_VAA_SEEDS[i];
    VaaCreation::FundedSeed {
        seed,
        held: 890_880,
    }
}

#[test]
fn a_funded_address_is_taken_over_where_the_vaa_goes_and_never_closed() {
    use VaaSlot::Free;
    let only_a = rotated([FUNDED, Free]);
    assert_eq!(only_a, (0, funded(0), None, None));
    assert_eq!(rotated([FUNDED, FUNDED]), only_a, "both: A first");
    let seed_a = VaaCreation::PayerSeed(PUBLICATION_VAA_SEEDS[0]);
    assert_eq!(rotated([Free, FUNDED]), (0, seed_a, None, None), "B waits");
}

#[test]
fn a_funded_address_is_taken_over_when_the_rotation_reaches_it() {
    let only_b = rotated([VaaSlot::Vaa, FUNDED]);
    assert_eq!(only_b, (1, funded(1), Some(0), None));
    let a_after_b = rotated([FUNDED, VaaSlot::Vaa]);
    assert_eq!(a_after_b, (0, funded(0), Some(1), None));
}

#[test]
fn a_foreign_account_is_skipped_for_the_other_address() {
    let foreign = VaaSlot::Foreign(Pubkey::new_unique());
    let seed = |i: usize| VaaCreation::PayerSeed(PUBLICATION_VAA_SEEDS[i]);
    assert_eq!(rotated([foreign, VaaSlot::Free]), (1, seed(1), None, None));
    assert_eq!(
        rotated([foreign, VaaSlot::Vaa]),
        (1, seed(1), None, Some(1)),
        "its own VAA closed alone, then written again"
    );
    assert_eq!(
        rotated([VaaSlot::Vaa, foreign]),
        (0, seed(0), None, Some(0))
    );
}

#[test]
fn foreign_accounts_at_both_addresses_are_refused_by_owner_and_address() {
    let payer = Pubkey::new_unique();
    let addresses = publication_vaa_addresses(&payer);
    let owners = [Pubkey::new_unique(), Pubkey::new_unique()];
    let slots = owners.map(VaaSlot::Foreign);
    let error = vaa_rotation(payer, slots).unwrap_err();
    for (address, owner) in addresses.iter().zip(&owners) {
        assert!(
            error.contains(&format!("{address} owned by {owner}")),
            "{error}"
        );
    }
    assert_eq!(
        foreign_vaa_accounts(&addresses, &slots),
        vec![(addresses[0], owners[0]), (addresses[1], owners[1])]
    );
}
