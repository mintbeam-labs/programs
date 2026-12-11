use super::*;
use crate::chain::fakes::{FakeSolanaRpc, NoWait};
use crate::chain::{ChainAccount, Simulation};
use crate::config::ASSETS;
use crate::instructions::wormhole::seeded_encoded_vaa_address;
use crate::publish_plan::{vaa_groups, DueMajor};
use crate::signed_payload::split_signed_payload;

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
    let sender = TransactionSender::new(rpc, &NoWait, publisher);
    let ctx = PublishContext {
        rpc,
        sender: &sender,
        publisher,
        micro_lamports_per_unit: 0,
    };
    publish_groups(&ctx, &[saved_group()])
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
