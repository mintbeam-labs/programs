use anchor_lang::{prelude::*, AccountSerialize};
use mintbeam_feeds::{errors::FeedsError, pool_source::PoolLayout, FeedConfig};
use mintbeam_integration_tests::{assertions::*, dex_fixture::*};
use mintbeam_keeper::instructions::{dex_feeds::*, feeds::*};
use solana_signer::Signer;

#[test]
fn real_curve_prices_real_signed_sol_in_litesvm() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let quote = fixture.read(&feed, &accounts);
    // floor(70_195_113_073 * 6_198_947_477 * 10 / 458_578_946_919_359)
    assert_eq!(
        (quote.price, quote.expo, quote.conf),
        (9_488_787, -12, 3_142)
    );
    let registered: FeedConfig = fixture.env.read(&feed);
    assert_eq!(registered.dex.unwrap().token_decimals, 6);
}

#[test]
fn real_pump_swap_includes_its_signed_virtual_reserves() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpSwap);
    let quote = fixture.read(&feed, &accounts);
    // floor((107_794_258_757 + 17_579_676_189) * 6_198_947_477 * 10 / 165_914_053_858_167)
    assert_eq!(
        (quote.price, quote.expo, quote.conf),
        (46_842_712, -12, 15_511)
    );
}

#[test]
fn registration_rejects_wrong_pool_owner() {
    let mut fixture: DexFixture = DexFixture::new();
    let mut pool = fixture.env.svm.get_account(&CURVE).unwrap();
    pool.owner = Pubkey::new_unique();
    fixture.env.svm.set_account(CURVE, pool).unwrap();
    refused_registration(
        &mut fixture,
        PoolLayout::PumpCurve,
        FeedsError::WrongSourceOwner,
    );
}

#[test]
fn registration_rejects_pool_that_does_not_hold_token() {
    let mut fixture: DexFixture = DexFixture::new();
    let mut accounts: DexAccounts = fixture.accounts(PoolLayout::PumpSwap);
    accounts.token = CURVE_MINT;
    let ix = register_dex_ix(
        &fixture.env.payer.pubkey(),
        &accounts,
        params(PoolLayout::PumpSwap),
    );
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::WrongPoolMints),
    );
}

#[test]
fn registration_rejects_major_that_prices_an_unrelated_asset() {
    let mut fixture: DexFixture = DexFixture::new();
    let mut major: FeedConfig = fixture.env.read(&fixture.major);
    major.asset_mint = CURVE_MINT;
    let mut account = fixture.env.svm.get_account(&fixture.major).unwrap();
    account.data.clear();
    major.try_serialize(&mut account.data).unwrap();
    fixture.env.svm.set_account(fixture.major, account).unwrap();
    refused_registration(
        &mut fixture,
        PoolLayout::PumpCurve,
        FeedsError::WrongMajorAsset,
    );
}

#[test]
fn completed_curve_stops_answering_with_migration_error() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let mut pool = fixture.env.svm.get_account(&CURVE).unwrap();
    pool.data[48] = 1;
    fixture.env.svm.set_account(CURVE, pool).unwrap();
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::PoolMigrated),
    );
}

#[test]
fn liquidity_floor_uses_real_not_virtual_curve_sol() {
    let mut fixture: DexFixture = DexFixture::new();
    let accounts: DexAccounts = fixture.accounts(PoolLayout::PumpCurve);
    let mut registration = params(PoolLayout::PumpCurve);
    registration.min_paired_reserve = 40_195_113_074;
    let ix = register_dex_ix(&fixture.env.payer.pubkey(), &accounts, registration);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::InsufficientPoolLiquidity),
    );
}

#[test]
fn stale_major_is_refused_for_dex() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpSwap);
    fixture.env.set_time(fixture.env.now() + 61);
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::StalePrice),
    );
}

#[test]
fn unverified_major_is_refused_for_dex() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpSwap);
    make_partial(&mut fixture);
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::UnverifiedUpdate),
    );
}

#[test]
fn dex_spot_cannot_record_a_round_observation() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let ix = record_observation_ix(
        &fixture.env.payer.pubkey(),
        &feed,
        &accounts.pool,
        fixture.env.now(),
    );
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::DexObservationDisabled),
    );
}

#[test]
fn overflow_reports_the_offending_values() {
    let mut fixture: DexFixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let mut pool = fixture.env.svm.get_account(&CURVE).unwrap();
    pool.data[8..16].copy_from_slice(&1u64.to_le_bytes());
    pool.data[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    fixture.env.svm.set_account(CURVE, pool).unwrap();
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    let failure = expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::ArithmeticOverflow),
    );
    assert!(logs_contain(&failure, "expected"));
}

#[test]
fn liquidity_depletion_after_registration_stops_reads() {
    let mut fixture = DexFixture::new();
    let (feed, accounts) = fixture.register(PoolLayout::PumpCurve);
    let mut curve = fixture.env.svm.get_account(&CURVE).unwrap();
    curve.data[32..40].copy_from_slice(&0u64.to_le_bytes());
    fixture.env.svm.set_account(CURVE, curve).unwrap();
    let ix = read_dex_ix(&feed, &accounts, &fixture.update);
    expect_code(
        fixture.env.send(&[ix], &[]),
        feeds_code(FeedsError::InsufficientPoolLiquidity),
    );
}

#[test]
fn mint_decimals_are_authenticated_and_bounded() {
    let mut fixture = DexFixture::new();
    let mut mint = fixture.env.svm.get_account(&CURVE_MINT).unwrap();
    mint.data[44] = 19;
    fixture
        .env
        .svm
        .set_account(CURVE_MINT, mint.clone())
        .unwrap();
    refused_registration(
        &mut fixture,
        PoolLayout::PumpCurve,
        FeedsError::InvalidDecimals,
    );
}

#[test]
fn malformed_mints_are_refused() {
    let mut fixture = DexFixture::new();
    let mut mint = fixture.env.svm.get_account(&CURVE_MINT).unwrap();
    mint.data = vec![0; 8];
    fixture.env.svm.set_account(CURVE_MINT, mint).unwrap();
    refused_registration(
        &mut fixture,
        PoolLayout::PumpCurve,
        FeedsError::UndecodableSource,
    );
}

fn refused_registration(fixture: &mut DexFixture, layout: PoolLayout, error: FeedsError) {
    let accounts: DexAccounts = fixture.accounts(layout);
    let ix = register_dex_ix(&fixture.env.payer.pubkey(), &accounts, params(layout));
    expect_code(fixture.env.send(&[ix], &[]), feeds_code(error));
}
