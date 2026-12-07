//! Creator fees against the deployed pm-AMM binary. A trader's swap pays the market
//! creator's half of the 2% fee into a collateral account owned by the series PDA;
//! the admin withdraws it to the destination fixed on the series. Nobody else can,
//! nowhere else, and an empty account is refused.

use anchor_lang::prelude::Pubkey;
use litesvm_token::CreateMint;
use mintbeam_integration_tests::amm_client::buy_yes_ix;
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::{TxFailure, TxReport};
use mintbeam_integration_tests::predict_client::*;
use mintbeam_integration_tests::scenario::*;
use mintbeam_predict::errors::PredictError;
use mintbeam_predict::events::CreatorFeesWithdrawn;
use solana_keypair::Keypair;
use solana_signer::Signer;

const MARKET_ID: u64 = 0x5eed_0401;
const TRADE: u64 = 10 * USDC;
/// The AMM takes `SWAP_FEE_BPS` = 200 (2%) of the USDC leg; the creator gets half.
const CREATOR_CUT: u64 = TRADE * 200 / 10_000 / 2;

/// A funded round on which one trader bought YES with `TRADE` collateral.
fn round_with_one_trade() -> Deployment {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    expect_ok(d.provide_liquidity(MARKET_ID, 100 * USDC), "deposit");
    let (trader, accounts) = d.new_trader(MARKET_ID, TRADE);
    let ix = buy_yes_ix(&accounts, &amm_market_addresses(MARKET_ID), &d.mint, TRADE);
    expect_ok(d.env.send(&[ix], &[&trader]), "buy YES");
    d
}

fn withdraw(
    d: &mut Deployment,
    keys: &WithdrawFeeKeys,
    signer: Option<&Keypair>,
) -> Result<TxReport, TxFailure> {
    let signers: Vec<&Keypair> = signer.into_iter().collect();
    d.env.send(&[withdraw_creator_fees_ix(keys)], &signers)
}

#[test]
fn the_admin_withdraws_the_creator_fee_to_the_series_destination() {
    let mut d = round_with_one_trade();
    let paid_in = d.token_balance(&d.creator_fee_account);
    assert_eq!(
        paid_in, CREATOR_CUT,
        "the AMM paid the creator half to the PDA's account"
    );
    let keys = d.withdraw_keys();
    let report = expect_ok(withdraw(&mut d, &keys, None), "withdraw_creator_fees");
    assert_eq!(d.token_balance(&d.fee_destination), CREATOR_CUT);
    assert_eq!(d.token_balance(&d.creator_fee_account), 0);
    let expected = CreatorFeesWithdrawn {
        series: d.series,
        fee_account: d.creator_fee_account,
        fee_destination: d.fee_destination,
        amount: CREATOR_CUT,
    };
    assert_eq!(emitted::<CreatorFeesWithdrawn>(&report)[0].1, expected);
    log_compute("withdraw_creator_fees", &report);
}

#[test]
fn only_the_series_admin_can_withdraw() {
    let mut d = round_with_one_trade();
    let keeper = d.keeper.insecure_clone();
    let stranger = d.env.funded_keypair();
    for signer in [&keeper, &stranger] {
        let keys = WithdrawFeeKeys {
            admin: signer.pubkey(),
            ..d.withdraw_keys()
        };
        let result = withdraw(&mut d, &keys, Some(signer));
        expect_code(result, predict_code(PredictError::NotSeriesAdmin));
    }
    assert_eq!(
        d.token_balance(&d.creator_fee_account),
        CREATOR_CUT,
        "nothing moved"
    );
}

#[test]
fn fees_go_only_to_the_destination_fixed_on_the_series() {
    let mut d = round_with_one_trade();
    let admin = d.env.payer.pubkey();
    let other = d.token_account_with(&admin, 0);
    let keys = WithdrawFeeKeys {
        fee_destination: other,
        ..d.withdraw_keys()
    };
    let result = withdraw(&mut d, &keys, None);
    expect_code(result, predict_code(PredictError::WrongFeeDestination));
    assert_eq!(d.token_balance(&other), 0);
}

#[test]
fn an_empty_fee_account_has_nothing_to_withdraw() {
    let mut fresh = Deployment::new();
    let keys = fresh.withdraw_keys();
    let failure = withdraw(&mut fresh, &keys, None);
    let failure = expect_code(failure, predict_code(PredictError::NothingToWithdraw));
    assert!(logs_contain(
        &failure,
        "amount=0, expected a positive balance"
    ));
    let mut d = round_with_one_trade();
    let keys = d.withdraw_keys();
    expect_ok(withdraw(&mut d, &keys, None), "first withdrawal");
    let again = withdraw(&mut d, &keys, None);
    expect_code(again, predict_code(PredictError::NothingToWithdraw));
}

#[test]
fn a_collateral_account_of_someone_else_is_not_a_fee_account() {
    let mut d = round_with_one_trade();
    let not_ours = d.token_account_with(&Pubkey::new_unique(), 5 * USDC);
    let keys = WithdrawFeeKeys {
        fee_account: not_ours,
        ..d.withdraw_keys()
    };
    let result = withdraw(&mut d, &keys, None);
    expect_code(result, predict_code(PredictError::NotAuthorityFeeAccount));
    assert_eq!(d.token_balance(&not_ours), 5 * USDC);
}

#[test]
fn create_series_refuses_a_destination_of_another_mint_or_of_the_pda() {
    let mut d = Deployment::new();
    let admin = d.env.funded_keypair();
    let other_mint = CreateMint::new(&mut d.env.svm, &d.env.payer)
        .decimals(6)
        .send()
        .expect("mint");
    let other_mint_account = create_token_account(&mut d.env, &other_mint, &admin.pubkey());
    let series = series_address(&admin.pubkey(), &d.feed, WINDOW_SECS);
    let pda_account = create_token_account(&mut d.env, &d.mint, &market_authority_address(&series));
    let refusals = [
        (other_mint_account, PredictError::WrongCollateralMint),
        (pda_account, PredictError::InvalidFeeDestination),
    ];
    for (destination, error) in refusals {
        let params = series_params(&d.keeper.pubkey());
        let ix = create_series_ix(&admin.pubkey(), &d.feed, &d.mint, &destination, params);
        expect_code(d.env.send(&[ix], &[&admin]), predict_code(error));
    }
}
