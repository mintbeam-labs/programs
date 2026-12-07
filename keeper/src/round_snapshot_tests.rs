//! Reading a series snapshot from a fake cluster.

use super::*;
use anchor_lang::AccountSerialize;
use mintbeam_feeds::ObservedPrice;
use mintbeam_predict::CapturedObservation;

use crate::chain::fakes::FakeSolanaRpc;

fn series() -> SeriesFacts {
    let address = Pubkey::new_unique();
    SeriesFacts {
        address,
        feed: Pubkey::new_unique(),
        collateral_mint: Pubkey::new_unique(),
        market_authority: crate::instructions::predict::market_authority_address(&address),
        window_secs: 300,
        max_open_ahead_secs: 3_600,
        void_grace_secs: 120,
        retention_secs: 420,
    }
}

fn anchor_bytes<T: AccountSerialize>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    value.try_serialize(&mut bytes).expect("serialize");
    bytes
}

fn round_window(series: &SeriesFacts, start_ts: i64, open: Option<Pubkey>) -> RoundWindow {
    let price = ObservedPrice {
        price: 1,
        conf: 0,
        expo: 0,
        publish_time: start_ts,
        prev_publish_time: start_ts - 1,
    };
    RoundWindow {
        series: series.address,
        feed: series.feed,
        start_ts,
        end_ts: start_ts + 300,
        amm_market: Pubkey::new_unique(),
        amm_market_id: 77,
        open: open.map(|observation| CapturedObservation { observation, price }),
        close: None,
        outcome: RoundOutcome::Pending,
        resolved_at: 0,
        bump: 255,
        rent_payer: Pubkey::new_unique(),
    }
}

fn observation_account(series: &SeriesFacts, boundary_ts: i64, rent_payer: Pubkey) -> ChainAccount {
    let price = ObservedPrice {
        price: 1,
        conf: 0,
        expo: 0,
        publish_time: boundary_ts,
        prev_publish_time: boundary_ts - 1,
    };
    let observation = PriceObservation {
        feed: series.feed,
        boundary_ts,
        price,
        recorded_at: boundary_ts + 3,
        bump: 254,
        rent_payer,
        close_authority: series.market_authority,
    };
    ChainAccount {
        lamports: 1,
        owner: mintbeam_feeds::ID,
        data: anchor_bytes(&observation),
    }
}

#[test]
fn market_ids_are_stable_and_differ_by_attempt_and_start() {
    let series = Pubkey::new_unique();
    assert_eq!(
        market_id_candidate(&series, 1_200, 0),
        market_id_candidate(&series, 1_200, 0)
    );
    assert_ne!(
        market_id_candidate(&series, 1_200, 0),
        market_id_candidate(&series, 1_200, 1)
    );
    assert_ne!(
        market_id_candidate(&series, 1_200, 0),
        market_id_candidate(&series, 1_500, 0)
    );
}

#[test]
fn the_scan_reaches_back_past_retention_and_ahead_to_the_opens() {
    let starts = scan_starts(&series(), 1_000, 2);
    assert_eq!(*starts.last().unwrap(), 1_500);
    assert!(
        starts.contains(&(900 - 900)),
        "a round resolved at its end closes 420 s later"
    );
    assert!(starts.windows(2).all(|pair| pair[1] - pair[0] == 300));
}

#[test]
fn a_snapshot_decodes_rounds_observations_postings_and_balances() {
    let (rpc, keeper, series) = (FakeSolanaRpc::default(), Keypair::new(), series());
    let observation = observation_address(&series.feed, 900);
    let rent_payer = Pubkey::new_unique();
    let round = round_window(&series, 900, Some(observation));
    let owner = mintbeam_predict::ID;
    rpc.put(
        round_address(&series.address, 900),
        ChainAccount {
            lamports: 1,
            owner,
            data: anchor_bytes(&round),
        },
    );
    rpc.put(observation, observation_account(&series, 900, rent_payer));
    let posted = posting_keypair(&keeper, PostingRole::PriceUpdate, &series.feed, 1_200).pubkey();
    let receiver = pyth_solana_receiver_sdk::ID;
    rpc.put(
        posted,
        ChainAccount {
            lamports: 1,
            owner: receiver,
            data: vec![0; 8],
        },
    );
    rpc.put(
        series.market_authority,
        ChainAccount {
            lamports: 5_000,
            owner: Pubkey::default(),
            data: vec![],
        },
    );

    let reader = SnapshotReader {
        rpc: &rpc,
        keeper: &keeper,
        windows_ahead: 2,
    };
    let snapshot = reader.read(&series, 1_000).unwrap();

    let found = snapshot.round(900).unwrap();
    assert_eq!(
        (found.open, found.close, found.keeper_seeded),
        (Some(observation), None, false)
    );
    assert_eq!(
        snapshot
            .boundary(900)
            .unwrap()
            .observation
            .unwrap()
            .rent_payer,
        rent_payer
    );
    assert!(snapshot.boundary(1_200).unwrap().price_update_posted);
    assert!(!snapshot.boundary(1_200).unwrap().encoded_vaa_exists);
    assert_eq!(snapshot.market_authority_lamports, 5_000);
    assert_eq!(snapshot.free_market_id(900), None, "the round exists");
    assert_eq!(
        snapshot.free_market_id(1_200),
        Some(market_id_candidate(&series.address, 1_200, 0))
    );
}

#[test]
fn a_taken_market_id_moves_to_the_next_attempt() {
    let (rpc, keeper, series) = (FakeSolanaRpc::default(), Keypair::new(), series());
    let taken = amm_market_addresses(market_id_candidate(&series.address, 1_200, 0)).market;
    rpc.put(
        taken,
        ChainAccount {
            lamports: 1,
            owner: Pubkey::new_unique(),
            data: vec![],
        },
    );
    let reader = SnapshotReader {
        rpc: &rpc,
        keeper: &keeper,
        windows_ahead: 2,
    };
    let snapshot = reader.read(&series, 1_000).unwrap();
    assert_eq!(
        snapshot.free_market_id(1_200),
        Some(market_id_candidate(&series.address, 1_200, 1))
    );
}

#[test]
fn accounts_of_the_wrong_owner_are_not_taken_for_ours() {
    let series = series();
    let round = round_window(&series, 900, None);
    let foreign = ChainAccount {
        lamports: 1,
        owner: Pubkey::new_unique(),
        data: anchor_bytes(&round),
    };
    assert_eq!(round_facts(Pubkey::new_unique(), &foreign), None);
    assert!(series_facts(series.address, &foreign)
        .unwrap_err()
        .contains("expected"));
}
