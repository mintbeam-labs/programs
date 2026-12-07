use anchor_lang::prelude::*;
use mintbeam_feeds::{errors::FeedsError, pool_source::PoolLayout, FeedConfig};
use mintbeam_integration_tests::{assertions::*, dex_fixture::*};
use mintbeam_keeper::instructions::dex_feeds::*;
use solana_signer::Signer;

#[test]
fn real_cpmm_prices_reversed_token_order_net_of_all_fees() {
    let mut fixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::RaydiumCpmm);
    let quote = fixture.read(&feed, &accounts);
    // SOL net = 18_569_970_544_283 - 78_368_088 - 38_307_080.
    // TOKEN net = 14_463_940_174_909 - 55_363_249 - 32_016_888.
    // floor(SOL_net * 6_198_947_477 * 10 / TOKEN_net), output exponent -12.
    assert_eq!(
        (quote.price, quote.expo, quote.conf),
        (79_587_057_766, -12, 26_351_936)
    );
}

#[test]
fn cpmm_includes_creator_fees_and_refuses_fees_exceeding_vault() {
    let mut fixture = DexFixture::new();
    let mut account = fixture.env.svm.get_account(&CPMM_POOL).unwrap();
    account.data[397..405].copy_from_slice(&u64::MAX.to_le_bytes());
    fixture.env.svm.set_account(CPMM_POOL, account).unwrap();
    let accounts = fixture.accounts(PoolLayout::RaydiumCpmm);
    let ix = register_dex_ix(
        &fixture.env.payer.pubkey(),
        &accounts,
        params(PoolLayout::RaydiumCpmm),
    );
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::ArithmeticOverflow),
    );
}

#[test]
fn only_authority_can_repoint_and_floor_is_preserved() {
    let mut fixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpSwap);
    let stranger = fixture.env.funded_keypair();
    let ix = repoint_dex_ix(&stranger.pubkey(), &feed, &accounts, PoolLayout::PumpSwap);
    expect_code(
        fixture.env.send(&[ix], &[&stranger]),
        anchor_code(anchor_lang::error::ErrorCode::ConstraintHasOne),
    );
    let ix = repoint_dex_ix(
        &fixture.env.payer.pubkey(),
        &feed,
        &accounts,
        PoolLayout::PumpSwap,
    );
    expect_ok(fixture.env.send(&[ix], &[]), "authorized re-point");
    let config: FeedConfig = fixture.env.read(&feed);
    assert_eq!(config.dex.unwrap().min_paired_reserve, 1_000_000_000);
    assert_eq!(fixture.read(&feed, &accounts).price, 46_842_712);
}

#[test]
fn repoint_revalidates_pool_mint_instead_of_trusting_authority() {
    let mut fixture = DexFixture::new();
    let (feed, mut accounts) = fixture.register(PoolLayout::PumpSwap);
    accounts.pool = CPMM_POOL;
    accounts.vaults = vec![CPMM_VAULT_0, CPMM_VAULT_1];
    let ix = repoint_dex_ix(
        &fixture.env.payer.pubkey(),
        &feed,
        &accounts,
        PoolLayout::RaydiumCpmm,
    );
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::WrongPoolMints),
    );
}

#[test]
fn pool_read_rejects_substituted_vault_and_major_accounts() {
    let mut fixture = DexFixture::new();
    let (feed, mut accounts) = fixture.register(PoolLayout::PumpSwap);
    accounts.vaults.swap(0, 1);
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::WrongPoolReference),
    );
    accounts.vaults.swap(0, 1);
    accounts.major = feed;
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::WrongPoolReference),
    );
}

#[test]
fn release_binary_reads_dex_and_keeps_round_observations_disabled() {
    let mut fixture = DexFixture::new();
    fixture.env.add_program_file(
        mintbeam_feeds::ID,
        mintbeam_integration_tests::fixtures::deployed_program_path("mintbeam_feeds"),
    );
    let (feed, accounts) = fixture.register(PoolLayout::RaydiumCpmm);
    assert_eq!(fixture.read(&feed, &accounts).price, 79_587_057_766);
}

#[test]
fn litesvm_reads_public_pyth_account_without_posting() {
    let mut env = mintbeam_integration_tests::env::TestEnv::new();
    install_dex_accounts(&mut env);
    let update = env.read::<pyth_solana_receiver_sdk::price_update::PriceUpdateV2>(&PUSH_SOL);
    env.set_time(update.price_message.publish_time);
    let major = register_sol_major(&mut env);
    let mut fixture = DexFixture {
        env,
        major,
        update: PUSH_SOL,
    };
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let quote = fixture.read(&feed, &accounts);
    let expected: u128 =
        70_195_113_073u128 * update.price_message.price as u128 * 10 / 458_578_946_919_359;
    assert_eq!(quote.price as u128, expected);
}

#[test]
fn authority_can_move_reference_and_old_pool_stops_pricing() {
    let mut fixture = DexFixture::new();
    let (feed, original) = fixture.register(PoolLayout::PumpSwap);
    let replacement = install_replacement(&mut fixture, &original);
    let ix = repoint_dex_ix(
        &fixture.env.payer.pubkey(),
        &feed,
        &replacement,
        PoolLayout::PumpSwap,
    );
    expect_ok(fixture.env.send(&[ix], &[]), "replacement");
    assert_eq!(fixture.read(&feed, &replacement).price, 46_842_712);
    let old_read = read_dex_ix(&feed, &original, &fixture.update);
    expect_code(
        fixture.env.send(&[old_read], &[]),
        feeds_code(FeedsError::WrongPoolReference),
    );
}

fn install_replacement(fixture: &mut DexFixture, original: &DexAccounts) -> DexAccounts {
    // Synthetic second pool built from the real snapshot tests the pointer transition.
    let mut replacement = original.clone();
    replacement.pool = Pubkey::new_unique();
    fixture
        .env
        .svm
        .set_account(replacement.pool, dex_account(SWAP))
        .unwrap();
    replacement
}
