use super::*;
use crate::chain::fakes::{FakeSolanaRpc, NoWait};
use crate::chain::{ChainAccount, Simulation};
use crate::config::ASSETS;
use crate::instructions::wormhole::seeded_encoded_vaa_address;
use crate::publish_plan::{vaa_groups, DueMajor};
use crate::signed_payload::split_signed_payload;
use crate::vaa_rotation::PUBLICATION_VAA_SEEDS;

/// One group: the saved BTC, SOL and ETH updates at 1796591400 share one signed root.
fn saved_group() -> VaaGroup {
    let bodies = [
        include_str!("../../tests/fixtures/pyth/btc_usd_1796591400.json"),
        include_str!("../../tests/fixtures/pyth/sol_usd_1796591400.json"),
        include_str!("../../tests/fixtures/pyth/eth_usd_1796591400.json"),
    ];
    let payloads: Vec<_> = bodies
        .iter()
        .map(|body| {
            split_signed_payload(&crate::parse_hermes_response(body).unwrap().payload).unwrap()
        })
        .collect();
    let due: Vec<DueMajor> = ASSETS
        .iter()
        .map(|asset| DueMajor {
            asset: *asset,
            account: Pubkey::new_unique(),
            stored_publish_time: None,
        })
        .collect();
    vaa_groups(&payloads, &due).unwrap().remove(0)
}

/// BTC/USD and ETH/USD signed apart: the next window's BTC with the saved open's ETH.
fn split_groups() -> Vec<VaaGroup> {
    let bodies = [
        include_str!("../../tests/fixtures/pyth/btc_usd_1796591700.json"),
        include_str!("../../tests/fixtures/pyth/eth_usd_1796591400.json"),
    ];
    let payloads: Vec<_> = bodies
        .iter()
        .map(|body| {
            split_signed_payload(&crate::parse_hermes_response(body).unwrap().payload).unwrap()
        })
        .collect();
    let due: Vec<DueMajor> = [ASSETS[0], ASSETS[2]]
        .iter()
        .map(|asset| DueMajor {
            asset: *asset,
            account: Pubkey::new_unique(),
            stored_publish_time: None,
        })
        .collect();
    vaa_groups(&payloads, &due).unwrap()
}

fn fake_cluster() -> FakeSolanaRpc {
    let rpc = FakeSolanaRpc::default();
    rpc.set_simulation(Simulation {
        compute_units: 60_000,
        ..Default::default()
    });
    rpc.set_fee_payer_cost(5_000);
    rpc
}

fn programs_of(rpc: &FakeSolanaRpc) -> Vec<Pubkey> {
    rpc.sent()
        .iter()
        .flat_map(|tx| {
            tx.message
                .instructions
                .iter()
                .map(|ix| tx.message.account_keys[ix.program_id_index as usize])
        })
        .collect()
}

#[test]
fn a_publication_verifies_once_posts_every_major_and_calls_only_the_allowed_programs() {
    let rpc = fake_cluster();
    let publisher = Keypair::new();
    let sender = TransactionSender::new(&rpc, &NoWait, &publisher);
    let ctx = PublishContext {
        rpc: &rpc,
        sender: &sender,
        publisher: &publisher,
        micro_lamports_per_unit: 1_000,
    };
    let outcome = publish_groups(&ctx, &[saved_group()]);
    assert_eq!(outcome.error, None);
    let sent = rpc.sent();
    assert_eq!(sent.len(), outcome.landed.len());
    assert!(
        sent.iter().all(|tx| tx.signatures.len() == 1),
        "the publisher alone signs: the encoded VAA is created from a seed"
    );
    let programs = programs_of(&rpc);
    assert!(programs
        .iter()
        .all(|program| PUBLICATION_PROGRAMS.contains(program)));
    assert_eq!(
        programs
            .iter()
            .filter(|program| **program == PYTH_PUSH_ORACLE_ID)
            .count(),
        3
    );
    assert_eq!(outcome.fees(), 5_000 * sent.len() as u64);
    assert_eq!(outcome.rent_moved(), 0);
    assert!(outcome
        .landed
        .iter()
        .all(|tx| tx.compute_unit_limit == 67_000));
}

/// The publisher's two encoded VAA addresses.
fn vaa_addresses(publisher: &Keypair) -> [Pubkey; 2] {
    PUBLICATION_VAA_SEEDS.map(|seed| seeded_encoded_vaa_address(&publisher.pubkey(), seed))
}

/// What a plain System transfer of `lamports` leaves at an address nobody created.
fn strangers_lamports(lamports: u64) -> ChainAccount {
    ChainAccount {
        lamports,
        owner: anchor_lang::system_program::ID,
        data: Vec::new(),
    }
}

/// An account of `owner`'s at a VAA address, which only the publisher's signature could
/// have put there.
fn foreign_account(owner: Pubkey) -> ChainAccount {
    ChainAccount {
        owner,
        ..strangers_lamports(890_880)
    }
}

fn existing_vaa() -> ChainAccount {
    ChainAccount {
        lamports: 3_243_360,
        owner: WORMHOLE_RECEIVER_ID,
        data: vec![0; 338],
    }
}

/// Whether `tx` closes the encoded VAA at `address`.
fn closes(tx: &solana_transaction::Transaction, address: &Pubkey) -> bool {
    let close = close_encoded_vaa_ix(&Pubkey::default(), address);
    let keys = &tx.message.account_keys;
    tx.message.instructions.iter().any(|ix| {
        ix.data == close.data
            && ix
                .accounts
                .iter()
                .any(|i| keys[usize::from(*i)] == *address)
    })
}

fn publish_with(rpc: &FakeSolanaRpc, publisher: &Keypair) -> PublishOutcome {
    publish_these(rpc, publisher, &[saved_group()])
}

fn publish_these(rpc: &FakeSolanaRpc, publisher: &Keypair, groups: &[VaaGroup]) -> PublishOutcome {
    let sender = TransactionSender::new(rpc, &NoWait, publisher);
    let ctx = PublishContext {
        rpc,
        sender: &sender,
        publisher,
        micro_lamports_per_unit: 0,
    };
    publish_groups(&ctx, groups)
}

#[test]
fn the_first_transaction_closes_the_previous_vaa_and_creates_the_other() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    rpc.put(a, existing_vaa());
    let first_publication = publish_with(&rpc, &publisher).landed.len();
    let sent = rpc.sent();
    assert!(closes(&sent[0], &a));
    assert!(
        sent[0].message.account_keys.contains(&b),
        "created at the other seed"
    );
    assert!(
        sent.iter().all(|tx| !closes(tx, &b)),
        "its own VAA stays for the next"
    );
    assert_eq!(sent.len(), first_publication);
}

#[test]
fn with_no_vaa_yet_the_first_seed_is_used_and_nothing_is_closed() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    publish_with(&rpc, &publisher);
    let sent = rpc.sent();
    assert!(sent[0].message.account_keys.contains(&a));
    assert!(sent.iter().all(|tx| !closes(tx, &a) && !closes(tx, &b)));
}

#[test]
fn two_vaas_left_by_an_interruption_cost_one_extra_close() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    rpc.put(a, existing_vaa());
    rpc.put(b, existing_vaa());
    let outcome = publish_with(&rpc, &publisher);
    assert_eq!(outcome.error, None);
    let sent = rpc.sent();
    assert!(
        closes(&sent[0], &b) && !closes(&sent[0], &a),
        "a lone close of the second"
    );
    assert!(closes(&sent[1], &a), "then the usual rotation");
}

#[test]
fn a_refused_send_ends_the_publication_with_what_landed() {
    let rpc = fake_cluster();
    rpc.refuse_next_send("blockhash not found");
    let publisher = Keypair::new();
    let sender = TransactionSender::new(&rpc, &NoWait, &publisher);
    let ctx = PublishContext {
        rpc: &rpc,
        sender: &sender,
        publisher: &publisher,
        micro_lamports_per_unit: 0,
    };
    let outcome = publish_groups(&ctx, &[saved_group()]);
    assert!(outcome
        .error
        .as_ref()
        .unwrap()
        .contains("blockhash not found"));
    assert!(outcome.landed.is_empty());
    assert_eq!(outcome.fees(), 0);
}

#[test]
fn a_transaction_that_landed_and_failed_is_charged_and_ends_the_publication() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    rpc.fail_next_landing("custom program error: 0x1772");
    let outcome = publish_with(&rpc, &publisher);
    let error = outcome.error.as_ref().expect("the publication stopped");
    assert!(error.contains("0x1772"), "{error}");
    assert!(outcome.landed.is_empty());
    assert_eq!(outcome.failed.as_ref().map(|tx| tx.sent.fee), Some(5_000));
    assert_eq!((outcome.fees(), outcome.rent_moved()), (5_000, 0));
    assert_eq!(rpc.sent().len(), 1, "nothing after the failure");
}

#[test]
fn an_instruction_for_another_program_is_refused() {
    let transfer = solana_system_interface::instruction::transfer(
        &Pubkey::new_unique(),
        &Pubkey::new_unique(),
        1,
    );
    assert_eq!(check_programs(std::slice::from_ref(&transfer)), Ok(()));
    let foreign = Instruction::new_with_bytes(mintbeam_feeds::ID, &[1], vec![]);
    let error = check_programs(&[transfer, foreign]).unwrap_err();
    assert!(error.contains(&mintbeam_feeds::ID.to_string()), "{error}");
}

/// Program ids of the first transaction's instructions, in order.
fn first_programs(rpc: &FakeSolanaRpc) -> Vec<Pubkey> {
    let first = &rpc.sent()[0];
    let keys = &first.message.account_keys;
    let program = |ix: &solana_message::compiled_instruction::CompiledInstruction| {
        keys[usize::from(ix.program_id_index)]
    };
    first.message.instructions.iter().map(program).collect()
}

#[test]
fn an_address_a_stranger_funded_is_taken_over_not_closed() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    rpc.put(a, strangers_lamports(890_880));
    let outcome = publish_with(&rpc, &publisher);
    assert_eq!(outcome.error, None);
    let sent = rpc.sent();
    assert!(sent.iter().all(|tx| !closes(tx, &a)), "not a VAA");
    let written = &sent[0].message.account_keys;
    assert!(
        written.contains(&a) && !written.contains(&b),
        "where the lamports are"
    );
    let system = anchor_lang::system_program::ID;
    assert_eq!(
        first_programs(&rpc)[2..5],
        [system, system, WORMHOLE_RECEIVER_ID],
        "top-up, allocate_with_seed, then init"
    );
}

#[test]
fn another_programs_account_is_reported_and_the_other_address_used() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    let owner = Pubkey::new_unique();
    rpc.put(a, foreign_account(owner));
    let outcome = publish_with(&rpc, &publisher);
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.foreign_vaa_accounts, vec![(a, owner)]);
    let sent = rpc.sent();
    assert!(sent[0].message.account_keys.contains(&b));
    assert!(sent.iter().all(|tx| !tx.message.account_keys.contains(&a)));
}

#[test]
fn with_one_address_foreign_every_group_closes_its_predecessor_within_the_bound() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let [a, b] = vaa_addresses(&publisher);
    let owner = Pubkey::new_unique();
    rpc.put(a, foreign_account(owner));
    rpc.put(b, existing_vaa());
    let groups = split_groups();
    let outcome = publish_these(&rpc, &publisher, &groups);
    assert_eq!((groups.len(), &outcome.error), (2, &None));
    let lone_closes = rpc.sent().iter().filter(|tx| closes(tx, &b)).count();
    assert_eq!(
        (lone_closes, rpc.sent().len()),
        (2, 6),
        "a lone close before each group"
    );
    assert!(outcome.fees() <= crate::publish_tick::publication_bound(2, 0));
}

#[test]
fn foreign_accounts_at_both_addresses_end_the_publication_with_nothing_sent() {
    let (rpc, publisher) = (fake_cluster(), Keypair::new());
    let owner = Pubkey::new_unique();
    for address in vaa_addresses(&publisher) {
        rpc.put(address, foreign_account(owner));
    }
    let outcome = publish_with(&rpc, &publisher);
    assert!(outcome.error.as_ref().unwrap().contains(&owner.to_string()));
    assert_eq!(outcome.foreign_vaa_accounts.len(), 2);
    assert!(rpc.sent().is_empty());
    assert!(
        rpc.simulated().is_empty(),
        "refused before any transaction is built"
    );
}

/// Wire sizes of a publication's transactions with the largest budget the sender adds.
fn wire_sizes(accounts: &VaaAccounts, group: &VaaGroup) -> Vec<usize> {
    let budget = budget_instructions(MAX_COMPUTE_UNITS, u64::MAX);
    let transactions = publication_transactions(accounts, group, 1_199_950).unwrap();
    let size = |tx: &Vec<Instruction>| {
        crate::pyth_posting::serialized_len(&[budget.as_slice(), tx].concat(), &accounts.payer)
    };
    transactions.iter().map(size).collect()
}

#[test]
fn a_take_over_still_writes_and_verifies_the_whole_vaa_beside_the_previous_close() {
    let payer = Keypair::new().pubkey();
    let previous = Some(crate::vaa_rotation::publication_vaa_addresses(&payer)[0]);
    let seed = PUBLICATION_VAA_SEEDS[1];
    let created = VaaAccounts::seeded_after(payer, seed, 0, previous);
    let taken = VaaAccounts::seeded_after(payer, seed, 890_880, previous);
    let group = saved_group();
    let (usual, take_over) = (wire_sizes(&created, &group), wire_sizes(&taken, &group));
    println!("{{\"metric\":\"publication_wire_bytes\",\"created\":{usual:?},\"taken_over\":{take_over:?}}}");
    assert_eq!(take_over.len(), usual.len(), "no transaction more");
    assert_eq!(take_over[1..], usual[1..], "only the first one grows");
    let first = &publication_transactions(&taken, &group, 1_199_950).unwrap()[0];
    let verify = first.last().unwrap();
    assert_eq!(
        verify.data[..8],
        crate::instructions::wormhole::VERIFY_ENCODED_VAA_V1
    );
}
