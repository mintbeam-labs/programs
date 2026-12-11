use super::*;
use crate::chain::fakes::{FakeSolanaRpc, NoWait};
use crate::chain::{ChainAccount, Simulation};
use crate::instructions::feeds::{feed_address, symbol_bytes};
use anchor_lang::{AccountSerialize, AnchorSerialize};
use mintbeam_feeds::FeedLimits;
use solana_keypair::Keypair;
use solana_signer::Signer;

/// A registered `FeedConfig` account for `target`, with `limits`.
pub fn registered(target: &MajorTarget, publisher: &Pubkey, limits: FeedLimits) -> ChainAccount {
    let config = FeedConfig {
        authority: *publisher,
        symbol: symbol_bytes(target.asset.symbol).unwrap(),
        source: PriceSource {
            kind: PriceSourceKind::PythPull,
            feed_id: pyth_feed_id(&target.asset),
        },
        limits,
        bump: 255,
        asset_mint: Pubkey::default(),
        dex: None,
    };
    let mut data = Vec::new();
    config.try_serialize(&mut data).unwrap();
    ChainAccount {
        lamports: 1,
        owner: mintbeam_feeds::ID,
        data,
    }
}

/// What `read_price` returns for `price`, as the cluster's return data.
pub fn return_bytes(price: &ObservedPrice) -> Vec<u8> {
    let mut bytes = Vec::new();
    price.serialize(&mut bytes).unwrap();
    bytes
}

fn observed() -> ObservedPrice {
    ObservedPrice {
        price: 13_312_345_678,
        conf: 6_500_000,
        expo: -8,
        publish_time: 1_796_591_400,
        prev_publish_time: 1_796_591_399,
    }
}

#[test]
fn the_targets_are_the_three_majors_under_the_publisher() {
    let publisher = Pubkey::new_unique();
    let targets = major_targets(&publisher);
    let symbols: Vec<&str> = targets.iter().map(|t| t.asset.symbol).collect();
    assert_eq!(symbols, ["BTC/USD", "SOL/USD", "ETH/USD"]);
    let sol = &targets[1];
    assert_eq!(
        sol.feed,
        feed_address(&publisher, &symbol_bytes("SOL/USD").unwrap())
    );
    let wrapped_sol = mintbeam_feeds::asset_binding::WRAPPED_SOL;
    let expected = crate::pool_addresses::push_price_address(&wrapped_sol).unwrap();
    assert_eq!(sol.price_account, expected);
}

#[test]
fn an_existing_major_is_skipped_and_one_with_other_limits_refused() {
    let rpc = FakeSolanaRpc::default();
    let publisher = Pubkey::new_unique();
    let targets = major_targets(&publisher);
    rpc.put(
        targets[0].feed,
        registered(&targets[0], &publisher, FEED_LIMITS),
    );
    let missing = missing_majors(&rpc, &targets).unwrap();
    assert_eq!(missing, targets[1..].to_vec());
    let loose = FeedLimits {
        max_price_age_secs: 600,
        ..FEED_LIMITS
    };
    rpc.put(targets[1].feed, registered(&targets[1], &publisher, loose));
    let refused = missing_majors(&rpc, &targets).unwrap_err();
    assert!(
        refused.contains("SOL/USD") && refused.contains("600"),
        "{refused}"
    );
}

#[test]
fn the_estimate_is_rent_plus_one_signature_and_its_largest_priority() {
    let rpc = FakeSolanaRpc::default();
    let rent = rpc.rent_minimum(8 + FeedConfig::INIT_SPACE).unwrap();
    assert_eq!(feed_cost(&rpc, 0), Ok(rent + 5_000));
    assert_eq!(feed_cost(&rpc, 1_000), Ok(rent + 5_000 + 1_400));
    assert!(check_budget(100, Some(100), 100).is_ok());
    let ceiling = check_budget(101, Some(100), 1_000).unwrap_err();
    assert!(
        ceiling.contains("above --max-spend-lamports 100"),
        "{ceiling}"
    );
    let poor = check_budget(100, None, 99).unwrap_err();
    assert!(poor.contains("holds 99 lamports"), "{poor}");
}

#[test]
fn registration_sends_one_transaction_per_feed_and_stops_above_the_ceiling() {
    let rpc = FakeSolanaRpc::default();
    rpc.set_fee_payer_cost(3_000_000);
    rpc.set_simulation(Simulation {
        compute_units: 30_000,
        ..Default::default()
    });
    let publisher = Keypair::new();
    let targets = major_targets(&publisher.pubkey());
    let sender = TransactionSender::new(&rpc, &NoWait, &publisher);
    let sent = register_majors(&sender, &rpc, &targets, Some(9_000_000), 1_000).unwrap();
    assert!(sent.iter().all(|tx| tx.micro_lamports_per_unit == 1_000));
    assert_eq!((sent.len(), spent_lamports(&sent)), (3, 9_000_000));
    let other = FakeSolanaRpc::default();
    other.set_fee_payer_cost(3_000_000);
    other.set_simulation(Simulation {
        compute_units: 30_000,
        ..Default::default()
    });
    let sender = TransactionSender::new(&other, &NoWait, &publisher);
    let stopped = register_majors(&sender, &other, &targets, Some(5_000_000), 0).unwrap_err();
    assert!(stopped.contains("after SOL/USD"), "{stopped}");
    assert_eq!(other.sent().len(), 2);
}

#[test]
fn a_read_returns_the_programs_price_or_its_refusal() {
    let rpc = FakeSolanaRpc::default();
    let target = major_targets(&Pubkey::new_unique())[1];
    let returned = return_bytes(&observed());
    rpc.set_simulation(Simulation {
        return_data: Some(returned),
        ..Default::default()
    });
    let read = read_major(&rpc, &target, &Pubkey::new_unique());
    assert_eq!(read["price"]["decimal"], "133.12345678", "{read}");
    assert!(read["refusal"].is_null());
    let logs = vec![
        "Program log: age=4000s, expected <= 60s".to_string(),
        "noise".into(),
    ];
    let error = Some("custom program error: 0x1771".to_string());
    rpc.set_simulation(Simulation {
        error,
        logs,
        ..Default::default()
    });
    let refused = read_major(&rpc, &target, &Pubkey::new_unique());
    let text = refused["refusal"].as_str().unwrap();
    assert!(text.contains("0x1771") && text.contains("age=4000s") && !text.contains("noise"));
}
