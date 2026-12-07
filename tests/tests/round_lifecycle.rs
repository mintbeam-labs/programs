//! Full round life cycle against the deployed pm-AMM binary (FIXTURE prices).
//! This is the evidence for: a PDA of `mintbeam_predict` can be the AMM market
//! authority, create the market by CPI and resolve it by CPI.

use mintbeam_integration_tests::amm_client::{buy_yes_ix, claim_winnings_ix, TraderAccounts};
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::fixtures::{BTC_PRICE_97K, METAPLEX_ID};
use mintbeam_integration_tests::predict_client::amm_market_addresses;
use mintbeam_integration_tests::scenario::*;
use mintbeam_predict::pm_amm;
use mintbeam_predict::{RoundBoundary, RoundOutcome};
use solana_keypair::Keypair;

const MARKET_ID: u64 = 0x5eed_0001;
const END: i64 = FIRST_START + WINDOW_SECS as i64;
/// AMM `winning_side` encoding (pm-AMM `state.rs`): 1 = YES, 2 = NO.
const AMM_YES: u8 = 1;
const AMM_NO: u8 = 2;

/// A round opened by CPI and funded by an LP, before its window starts.
fn funded_round() -> Deployment {
    let mut d = Deployment::new();
    let open = expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    log_compute("open_round", &open);
    let deposit = expect_ok(d.provide_liquidity(MARKET_ID, 100 * USDC), "deposit");
    log_compute("pm_amm.deposit_liquidity (direct)", &deposit);
    d
}

/// Capture the opening price (97,000) and the given closing price.
fn capture_both(d: &mut Deployment, close_price: i64) {
    let open = d.settle_boundary(FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    log_compute("capture_observation(new)", &expect_ok(open, "capture open"));
    let close = d.settle_boundary(FIRST_START, RoundBoundary::Close, close_price);
    log_compute(
        "capture_observation(new)",
        &expect_ok(close, "capture close"),
    );
}

/// Resolve by CPI and return the AMM's winning side.
fn resolve_and_read_side(d: &mut Deployment) -> u8 {
    let resolve = expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve_round");
    log_compute("resolve_round", &resolve);
    log_cpi_trace("resolve_round", &resolve);
    assert!(
        invoked_by_cpi(&resolve, &pm_amm::ID),
        "resolve_market must run as a CPI"
    );
    let market = d.market(MARKET_ID);
    assert!(
        market.resolved,
        "AMM market must be resolved after resolve_round"
    );
    market.winning_side
}

/// A trader buys YES with 10 collateral; returns the trader and the YES amount.
fn buy_yes(d: &mut Deployment) -> (Keypair, TraderAccounts, u64) {
    let (trader, accounts) = d.new_trader(MARKET_ID, 10 * USDC);
    let ix = buy_yes_ix(
        &accounts,
        &amm_market_addresses(MARKET_ID),
        &d.mint,
        10 * USDC,
    );
    log_compute(
        "pm_amm.swap (direct)",
        &expect_ok(d.env.send(&[ix], &[&trader]), "buy"),
    );
    let yes_bought = d.token_balance(&accounts.yes);
    assert!(
        yes_bought > 10 * USDC,
        "near 50/50, YES bought must exceed USDC spent: {yes_bought}"
    );
    (trader, accounts, yes_bought)
}

#[test]
fn open_round_reaches_the_amm_and_metaplex_by_cpi_paid_by_the_pda() {
    let mut d = Deployment::new();
    let before = d.env.lamports(&d.market_authority);
    let open = expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    log_cpi_trace("open_round", &open);
    assert!(
        invoked_by_cpi(&open, &pm_amm::ID),
        "initialize_market must run as a CPI"
    );
    assert!(
        invoked_by_cpi(&open, &METAPLEX_ID),
        "the AMM creates metadata by CPI"
    );
    let rent_paid = before - d.env.lamports(&d.market_authority);
    assert!(
        rent_paid > 0,
        "the market authority PDA pays the AMM account rent"
    );
    println!("{{\"metric\":\"amm_rent_lamports_per_round\",\"value\":{rent_paid}}}");
}

#[test]
fn open_round_creates_the_amm_market_with_the_series_pda_as_authority() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let market = d.market(MARKET_ID);
    assert_eq!(
        market.authority, d.market_authority,
        "AMM authority must be the series PDA"
    );
    assert_eq!(market.end_ts, END);
    assert!(!market.resolved);
    let round = d.round(FIRST_START);
    assert_eq!(round.amm_market, amm_market_addresses(MARKET_ID).market);
    assert_eq!(round.outcome, RoundOutcome::Pending);
}

#[test]
fn higher_close_resolves_up_and_yes_on_the_amm_and_the_yes_buyer_is_paid() {
    let mut d = funded_round();
    let (trader, accounts, yes_bought) = buy_yes(&mut d);
    capture_both(&mut d, BTC_PRICE_97K + 1);
    assert_eq!(resolve_and_read_side(&mut d), AMM_YES);
    assert_eq!(d.round(FIRST_START).outcome, RoundOutcome::Up);
    let amm = amm_market_addresses(MARKET_ID);
    let claim = claim_winnings_ix(&accounts, &amm, &d.mint, yes_bought);
    log_compute(
        "pm_amm.claim_winnings (direct)",
        &expect_ok(d.env.send(&[claim], &[&trader]), "claim"),
    );
    assert_eq!(
        d.token_balance(&accounts.collateral),
        yes_bought,
        "1 YES redeems 1 collateral unit"
    );
}

#[test]
fn lower_close_resolves_down_and_no() {
    let mut d = funded_round();
    capture_both(&mut d, BTC_PRICE_97K - 1);
    assert_eq!(resolve_and_read_side(&mut d), AMM_NO);
    assert_eq!(d.round(FIRST_START).outcome, RoundOutcome::Down);
}

#[test]
fn equal_close_is_a_tie_and_resolves_no() {
    let mut d = funded_round();
    capture_both(&mut d, BTC_PRICE_97K);
    assert_eq!(resolve_and_read_side(&mut d), AMM_NO);
    assert_eq!(d.round(FIRST_START).outcome, RoundOutcome::Tie);
}
