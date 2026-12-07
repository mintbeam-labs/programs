use anchor_lang::prelude::*;
use mintbeam_feeds::{asset_binding::*, pool_source::PoolLayout};
use mintbeam_integration_tests::dex_fixture::*;
use mintbeam_keeper::{
    chain::{fakes::FakeSolanaRpc, ChainAccount},
    pool_addresses::*,
    pool_cli_args::*,
    pool_discovery::find_pools,
    pool_output::pool_json,
    pool_snapshot::fetch_pool,
};

fn fake_pool_rpc() -> FakeSolanaRpc {
    let rpc = FakeSolanaRpc::default();
    for key in DEX_ACCOUNTS {
        let account = dex_account(key);
        put_fake_account(&rpc, key, account);
    }
    rpc
}

#[test]
fn official_pdas_match_real_canonical_pump_accounts() {
    assert_eq!(
        mintbeam_feeds::pool_source::pump_curve::curve_address(&CURVE_MINT),
        CURVE
    );
    assert_eq!(canonical_pump_pool(&SWAP_MINT, &WRAPPED_SOL), SWAP);
    assert_eq!(derived_candidates(&CURVE_MINT, &WRAPPED_SOL).len(), 10);
    assert_eq!(
        cpmm_pool(&CPMM_MINT, &WRAPPED_SOL, 0),
        cpmm_pool(&WRAPPED_SOL, &CPMM_MINT, 0)
    );
    assert_ne!(
        push_price_address(&WRAPPED_SOL).unwrap(),
        push_price_address(&USDC).unwrap()
    );
    assert!(push_price_address(&CURVE_MINT).is_err());
}

#[test]
fn rpc_discovery_authenticates_all_three_real_layouts() {
    let rpc = fake_pool_rpc();
    for (mint, expected) in [
        (CURVE_MINT, CURVE),
        (SWAP_MINT, SWAP),
        (CPMM_MINT, CPMM_POOL),
    ] {
        let found = find_pools(&rpc, &mint, &WRAPPED_SOL, &[]).unwrap();
        assert_eq!(found.pools.len(), 1, "{:?}", found.warnings);
        assert_eq!(found.pools[0].pool, expected);
        let output = pool_json(&found.pools[0], None).unwrap();
        assert_eq!(output["pool"], expected.to_string());
        assert!(output["usd_price"].is_null());
    }
    assert!(rpc.sent().is_empty());
}

#[test]
fn discovery_selects_maximum_real_liquidity_and_lists_alternatives() {
    let rpc = fake_pool_rpc();
    let alternate = shallower_pool(&rpc);
    let found = find_pools(&rpc, &SWAP_MINT, &WRAPPED_SOL, &[]).unwrap();
    assert_eq!(found.pools.len(), 2);
    assert!(found.pools[0].reserves.liquidity > found.pools[1].reserves.liquidity);
    assert_eq!(
        (found.pools[0].pool, found.pools[1].pool),
        (SWAP, alternate)
    );
}

fn put_fake_account(rpc: &FakeSolanaRpc, key: Pubkey, account: solana_account::Account) {
    rpc.put(
        key,
        ChainAccount {
            lamports: account.lamports,
            owner: account.owner,
            data: account.data,
        },
    );
}

fn shallower_pool(rpc: &FakeSolanaRpc) -> Pubkey {
    let (pool_key, vault_key) = (Pubkey::new_unique(), Pubkey::new_unique());
    let mut pool = dex_account(SWAP);
    pool.data[171..203].copy_from_slice(vault_key.as_ref());
    let mut vault = dex_account(VAULT_QUOTE);
    vault.data[64..72].copy_from_slice(&50_000_000_000u64.to_le_bytes());
    put_fake_account(rpc, pool_key, pool);
    put_fake_account(rpc, vault_key, vault);
    pool_key
}

#[test]
fn blocked_search_is_reported_without_losing_derived_pool() {
    let rpc = fake_pool_rpc();
    rpc.refuse_program_search("HTTP 429");
    let found = find_pools(&rpc, &SWAP_MINT, &WRAPPED_SOL, &[]).unwrap();
    assert_eq!(found.pools[0].pool, SWAP);
    assert!(found
        .warnings
        .iter()
        .any(|warning| warning.contains("partial discovery") && warning.contains("429")));
}
#[test]
fn snapshot_missing_dependency_and_wrong_pair_are_errors() {
    let rpc = FakeSolanaRpc::default();
    assert!(fetch_pool(
        &rpc,
        PoolLayout::PumpCurve,
        &CURVE,
        &CURVE_MINT,
        &WRAPPED_SOL
    )
    .unwrap()
    .is_none());
    let rpc = fake_pool_rpc();
    assert!(fetch_pool(&rpc, PoolLayout::PumpSwap, &SWAP, &CURVE_MINT, &WRAPPED_SOL).is_err());
}

#[test]
fn cli_requires_exact_names_and_never_accepts_a_send_flag() {
    let args: Vec<String> = vec!["find-pool".into(), CURVE_MINT.to_string()];
    let parsed = parse_pool_args(&args).unwrap();
    assert_eq!(parsed.paired, WRAPPED_SOL);
    assert!(!parsed.register);
    assert!(required(&parsed, "--floor").is_err());
    assert_eq!(
        parse_pool(&format!("pump-swap:{SWAP}")).unwrap(),
        (PoolLayout::PumpSwap, SWAP)
    );
    assert!(parse_key("not-a-key").is_err());
    let args: Vec<String> = args
        .into_iter()
        .chain(["--send".into(), "true".into()])
        .collect();
    assert!(parse_pool_args(&args).unwrap_err().contains("--send"));
}

#[test]
fn cli_builds_unsigned_registration_without_sending() {
    let rpc = fake_pool_rpc();
    let major: Pubkey = fake_registered_major(&rpc);
    let args = registration_cli_args(major);
    let output = mintbeam_keeper::pool_cli::run_pool_command(&args, &rpc).unwrap();
    let tx = unsigned_from_json(&output);
    assert_eq!(tx.message.instructions.len(), 1);
    assert!(tx
        .signatures
        .iter()
        .all(|signature| signature.as_ref() == [0; 64]));
    assert_eq!(output["registration"]["sent"], false);
    assert!(rpc.sent().is_empty());
}

fn unsigned_from_json(output: &serde_json::Value) -> solana_transaction::Transaction {
    use base64::Engine;
    let encoded = output["registration"]["unsigned_transaction_base64"]
        .as_str()
        .unwrap();
    let wire = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    bincode::deserialize(&wire).unwrap()
}

#[test]
fn negative_pump_adjustment_and_owed_fees_are_not_double_counted() {
    use mintbeam_feeds::pool_source::{decode_pool, reserves::oriented_reserves};
    let account = dex_account(SWAP);
    let mut snapshot = decode_pool(
        PoolLayout::PumpSwap,
        &SWAP,
        &account.owner,
        &SWAP_MINT,
        &account.data,
    )
    .unwrap();
    snapshot.virtual_quote = -10;
    snapshot.fees = [0, 10];
    let result = oriented_reserves(&snapshot, [1, 100], &SWAP_MINT, &WRAPPED_SOL).unwrap();
    assert_eq!((result.paired, result.liquidity), (90, 90));
    snapshot.virtual_quote = -101;
    assert!(oriented_reserves(&snapshot, [1, 100], &SWAP_MINT, &WRAPPED_SOL).is_err());
}

fn registration_cli_args(major: Pubkey) -> PoolCliArgs {
    let text = format!("register-pool {CURVE_MINT} --authority {SWAP_MINT} --major-feed {major} --symbol TOKEN/USD --floor 1000000000");
    let args: Vec<String> = text.split_whitespace().map(String::from).collect();
    parse_pool_args(&args).unwrap()
}

fn fake_registered_major(rpc: &FakeSolanaRpc) -> Pubkey {
    use anchor_lang::AccountSerialize;
    let mut env = mintbeam_integration_tests::env::TestEnv::new();
    let key: Pubkey = register_sol_major(&mut env);
    let feed: mintbeam_feeds::FeedConfig = env.read(&key);
    let mut bytes: Vec<u8> = vec![];
    feed.try_serialize(&mut bytes).unwrap();
    rpc.put(
        key,
        ChainAccount {
            lamports: 1,
            owner: mintbeam_feeds::ID,
            data: bytes,
        },
    );
    key
}

#[test]
fn public_push_account_is_full_verified_and_requires_no_mintbeam_posting() {
    use mintbeam_keeper::pool_output::major_quote;
    let rpc = fake_pool_rpc();
    let update = public_push_update();
    let quote = major_quote(
        &rpc,
        &WRAPPED_SOL,
        &PUSH_SOL,
        update.price_message.publish_time,
    )
    .unwrap();
    assert_eq!(
        update.verification_level,
        pyth_solana_receiver_sdk::price_update::VerificationLevel::Full
    );
    assert_eq!(quote.price, update.price_message.price);
    assert_eq!(push_price_address(&WRAPPED_SOL).unwrap(), PUSH_SOL);
    assert!(major_quote(&rpc, &USDC, &PUSH_SOL, quote.publish_time).is_err());
    assert!(rpc.sent().is_empty());
}

#[test]
fn cli_find_reports_usd_when_public_major_is_available() {
    let rpc = fake_pool_rpc();
    put_public_clock(&rpc);
    let args = parse_pool_args(&["find-pool".into(), SWAP_MINT.to_string()]).unwrap();
    let output = mintbeam_keeper::pool_cli::run_pool_command(&args, &rpc).unwrap();
    assert!(output["selected"]["usd_price"]["mantissa"].is_string());
    assert_eq!(output["major_price_account"], PUSH_SOL.to_string());
    assert!(output["registration"].is_null());
}

fn put_public_clock(rpc: &FakeSolanaRpc) {
    let mut clock: Vec<u8> = vec![0; 40];
    clock[32..40].copy_from_slice(
        &public_push_update()
            .price_message
            .publish_time
            .to_le_bytes(),
    );
    rpc.put(
        mintbeam_keeper::chain::clock::CLOCK_SYSVAR,
        ChainAccount {
            lamports: 1,
            owner: Pubkey::default(),
            data: clock,
        },
    );
}

#[test]
fn cli_registration_refuses_missing_zero_or_unfunded_liquidity_floor() {
    let rpc = fake_pool_rpc();
    let major = fake_registered_major(&rpc);
    for floor in ["0", "999999999999999999", "not-a-number"] {
        let mut args = registration_cli_args(major);
        args.values.insert("--floor".into(), floor.into());
        let result = mintbeam_keeper::pool_cli::run_pool_command(&args, &rpc);
        assert!(result.unwrap_err().contains(floor));
    }
    let mut args = registration_cli_args(major);
    args.values.remove("--floor");
    assert!(mintbeam_keeper::pool_cli::run_pool_command(&args, &rpc)
        .unwrap_err()
        .contains("--floor"));
}
