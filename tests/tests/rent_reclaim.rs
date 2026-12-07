//! Closing finished rounds (FIXTURE prices, deployed pm-AMM binary): `close_round`
//! returns the round's rent to the keeper and each observation's rent to whoever
//! paid it, only after resolution plus the series retention, and logs the round's
//! final facts first. The AMM's own accounts stay open: nothing can close them.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::{ObservationClosed, ObservedPrice};
use mintbeam_integration_tests::assertions::*;
use mintbeam_integration_tests::env::TxReport;
use mintbeam_integration_tests::feeds_client::*;
use mintbeam_integration_tests::fixtures::BTC_PRICE_97K;
use mintbeam_integration_tests::predict_client::*;
use mintbeam_integration_tests::scenario::*;
use mintbeam_predict::errors::PredictError;
use mintbeam_predict::events::RoundClosed;
use mintbeam_predict::{RoundBoundary, RoundOutcome, RoundWindow};
use solana_keypair::Keypair;
use solana_signer::Signer;

const MARKET_ID: u64 = 0x5eed_0301;
const NEXT_MARKET_ID: u64 = 0x5eed_0302;
const SECOND_START: i64 = FIRST_START + WINDOW_SECS as i64;
const THIRD_BOUNDARY: i64 = SECOND_START + WINDOW_SECS as i64;

fn settle(d: &mut Deployment, start_ts: i64, boundary: RoundBoundary, price: i64) {
    let report = d.settle_boundary(start_ts, boundary, price);
    expect_ok(report, "settle_boundary");
}

/// The first round opened, then captured at 97,000 (open) and `close_price` (close).
fn captured_round(close_price: i64) -> Deployment {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    settle(&mut d, FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    settle(&mut d, FIRST_START, RoundBoundary::Close, close_price);
    d
}

/// The first round captured and resolved Up.
fn resolved_round() -> Deployment {
    let mut d = captured_round(BTC_PRICE_97K + 1);
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve");
    d
}

/// Move the clock to the first second at which the round may be closed.
fn past_retention(d: &mut Deployment, start_ts: i64) {
    let resolved_at = d.round(start_ts).resolved_at;
    d.env.set_time(resolved_at + i64::from(RETENTION_SECS));
}

fn all_closed(d: &Deployment, accounts: &[Pubkey]) -> bool {
    accounts.iter().all(|key| d.env.lamports(key) == 0)
}

fn gain(d: &Deployment, who: &Pubkey, before: u64) -> u64 {
    d.env.lamports(who) - before
}

/// The round and every observation `close_round` was given.
fn closed_by(keys: &CloseRoundKeys) -> Vec<Pubkey> {
    let observations = [keys.open, keys.close].into_iter().flatten();
    std::iter::once(keys.round)
        .chain(observations.map(|o| o.observation))
        .collect()
}

/// Lamports held before `close_round`: round, both observations, keeper, local payer.
fn balances_before_close(d: &Deployment, keys: &CloseRoundKeys) -> [u64; 4] {
    let open = keys.open.expect("open captured").observation;
    let close = keys.close.expect("close captured").observation;
    [
        d.env.lamports(&keys.round),
        d.env.lamports(&open) + d.env.lamports(&close),
        d.env.lamports(&d.keeper.pubkey()),
        d.env.lamports(&d.env.payer.pubkey()),
    ]
}

fn log_close_metrics(report: &TxReport, round_rent: u64, observation_rent: u64) {
    log_compute("close_round", report);
    log_transaction("close_round", report);
    for (account, lamports) in [
        ("RoundWindow", round_rent),
        ("PriceObservation", observation_rent),
    ] {
        println!("{{\"metric\":\"rent_lamports\",\"account\":\"{account}\",\"value\":{lamports}}}");
    }
}

#[test]
fn closing_a_resolved_round_returns_each_rent_to_whoever_paid_it() {
    let mut d = resolved_round();
    past_retention(&mut d, FIRST_START);
    let keys = d.close_round_keys(FIRST_START);
    let [round_rent, observation_rent, keeper, payer] = balances_before_close(&d, &keys);
    let report = expect_ok(d.close_round(FIRST_START), "close_round");
    assert!(all_closed(&d, &closed_by(&keys)));
    // The keeper paid the round in open_round; the local payer paid both
    // observations in the captures and this transaction's fee.
    let keeper_key = d.keeper.pubkey();
    assert_eq!(gain(&d, &keeper_key, keeper), round_rent);
    let payer_key = d.env.payer.pubkey();
    assert_eq!(gain(&d, &payer_key, payer) + BASE_FEE, observation_rent);
    log_close_metrics(&report, round_rent, observation_rent / 2);
}

/// What `close_round` must log for `round`, closed now with `rent` lamports.
fn expected_facts(d: &Deployment, round: &RoundWindow, rent: u64) -> RoundClosed {
    RoundClosed {
        series: d.series,
        round: round_address(&d.series, round.start_ts),
        feed: d.feed,
        start_ts: round.start_ts,
        end_ts: round.end_ts,
        amm_market: round.amm_market,
        amm_market_id: round.amm_market_id,
        open: round.open,
        close: round.close,
        outcome: round.outcome,
        resolved_at: round.resolved_at,
        closed_at: d.env.now(),
        rent_payer: d.keeper.pubkey(),
        rent_returned: rent,
    }
}

fn closed_observation_prices(report: &TxReport) -> Vec<ObservedPrice> {
    let events = emitted::<ObservationClosed>(report);
    events.into_iter().map(|(_, event)| event.price).collect()
}

#[test]
fn close_round_logs_the_final_facts_before_anything_is_closed() {
    let mut d = resolved_round();
    past_retention(&mut d, FIRST_START);
    let round = d.round(FIRST_START);
    let rent = d.env.lamports(&round_address(&d.series, FIRST_START));
    let report = expect_ok(d.close_round(FIRST_START), "close_round");
    let facts = emitted::<RoundClosed>(&report);
    assert_eq!(facts.len(), 1, "one RoundClosed event");
    assert_eq!(facts[0].1, expected_facts(&d, &round, rent));
    let feeds_line = first_invoke_line(&report, &mintbeam_feeds::ID).expect("feeds CPI");
    assert!(
        facts[0].0 < feeds_line,
        "facts come before observations close"
    );
    let prices = closed_observation_prices(&report);
    assert_eq!(
        prices,
        vec![round.open.unwrap().price, round.close.unwrap().price]
    );
}

#[test]
fn close_round_waits_for_the_outcome_and_then_for_the_retention_period() {
    let mut d = captured_round(BTC_PRICE_97K);
    let unresolved = d.close_round(FIRST_START);
    expect_code(unresolved, predict_code(PredictError::RoundNotResolved));
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve");
    let closable_at = d.round(FIRST_START).resolved_at + i64::from(RETENTION_SECS);
    d.env.set_time(closable_at - 1);
    let early = d.close_round(FIRST_START);
    let early = expect_code(early, predict_code(PredictError::RetentionNotElapsed));
    assert!(logs_contain(
        &early,
        &format!("expected now >= {closable_at}")
    ));
    d.env.set_time(closable_at);
    expect_ok(
        d.close_round(FIRST_START),
        "close at the first allowed second",
    );
}

/// Two consecutive rounds sharing the boundary SECOND_START, both resolved.
fn two_resolved_rounds() -> Deployment {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open first");
    expect_ok(d.open_round(SECOND_START, NEXT_MARKET_ID), "open second");
    settle(&mut d, FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    settle(&mut d, FIRST_START, RoundBoundary::Close, BTC_PRICE_97K);
    expect_ok(d.capture(SECOND_START, RoundBoundary::Open), "shared open");
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve first");
    settle(
        &mut d,
        SECOND_START,
        RoundBoundary::Close,
        BTC_PRICE_97K - 1,
    );
    expect_ok(d.resolve(SECOND_START, NEXT_MARKET_ID), "resolve second");
    d
}

#[test]
fn consecutive_rounds_close_their_shared_observation_exactly_once() {
    let mut d = two_resolved_rounds();
    past_retention(&mut d, SECOND_START);
    let boundaries = [FIRST_START, SECOND_START, THIRD_BOUNDARY];
    let observations = boundaries.map(|t| observation_address(&d.feed, t));
    let rent = d.env.lamports(&observations[1]);
    let payer = d.env.payer.pubkey();
    let before = d.env.lamports(&payer);
    expect_ok(d.close_round(FIRST_START), "close the first round");
    assert!(
        all_closed(&d, &observations[1..2]),
        "it closes the shared one"
    );
    expect_ok(d.close_round(SECOND_START), "the second skips it");
    assert!(all_closed(&d, &observations), "three observations closed");
    let refunded = gain(&d, &payer, before) + 2 * BASE_FEE;
    assert_eq!(refunded, 3 * rent, "each observation refunded once");
}

#[test]
fn close_round_refuses_a_swapped_or_missing_observation_account() {
    let mut d = resolved_round();
    past_retention(&mut d, FIRST_START);
    let keys = d.close_round_keys(FIRST_START);
    let swapped = CloseRoundKeys {
        open: keys.close,
        ..d.close_round_keys(FIRST_START)
    };
    let wrong = d.env.send(&[close_round_ix(&swapped)], &[]);
    expect_code(wrong, predict_code(PredictError::WrongObservation));
    let missing = CloseRoundKeys {
        open: None,
        ..d.close_round_keys(FIRST_START)
    };
    let failure = d.env.send(&[close_round_ix(&missing)], &[]);
    let failure = expect_code(failure, predict_code(PredictError::MissingObservation));
    assert!(logs_contain(&failure, "Open was captured"));
    assert!(d.env.lamports(&keys.round) > 0, "nothing was closed");
}

#[test]
fn close_round_refuses_a_wrong_rent_payer_for_the_round_or_an_observation() {
    let mut d = resolved_round();
    past_retention(&mut d, FIRST_START);
    let stranger = Pubkey::new_unique();
    let round_payer = CloseRoundKeys {
        rent_payer: stranger,
        ..d.close_round_keys(FIRST_START)
    };
    let result = d.env.send(&[close_round_ix(&round_payer)], &[]);
    expect_code(result, predict_code(PredictError::WrongRentPayer));
    let keys = d.close_round_keys(FIRST_START);
    let open = ObservationToClose {
        rent_payer: stranger,
        ..keys.open.unwrap()
    };
    let observation_payer = CloseRoundKeys {
        open: Some(open),
        ..keys
    };
    let result = d.env.send(&[close_round_ix(&observation_payer)], &[]);
    expect_code(result, feeds_code(FeedsError::WrongRentPayer));
}

#[test]
fn a_void_round_closes_with_the_only_observation_it_captured() {
    let mut d = Deployment::new();
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    settle(&mut d, FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    d.env
        .set_time(SECOND_START + i64::from(VOID_GRACE_SECS) + 1);
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve without a close");
    assert_eq!(d.round(FIRST_START).outcome, RoundOutcome::Void);
    past_retention(&mut d, FIRST_START);
    let keys = d.close_round_keys(FIRST_START);
    assert!(keys.close.is_none(), "no close observation to pass");
    expect_ok(d.close_round(FIRST_START), "close the void round");
    assert!(
        all_closed(&d, &closed_by(&keys)),
        "round and open observation"
    );
}

/// An outsider records the open boundary directly (its own close authority); the
/// round reuses that observation, then is captured at the close and resolved.
fn round_on_an_outsider_observation(d: &mut Deployment) -> Keypair {
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    d.env.set_time(FIRST_START + 2);
    let price = d.publish_price(BTC_PRICE_97K, NARROW_CONF, FIRST_START + 1, FIRST_START - 1);
    expect_ok(price, "price");
    let outsider = d.env.funded_keypair();
    let record = record_observation_ix(&outsider.pubkey(), &d.feed, &d.price_source, FIRST_START);
    expect_ok(
        d.env.send(&[record], &[&outsider]),
        "outsider records the open",
    );
    expect_ok(
        d.capture(FIRST_START, RoundBoundary::Open),
        "the round reuses it",
    );
    settle(d, FIRST_START, RoundBoundary::Close, BTC_PRICE_97K);
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve");
    outsider
}

#[test]
fn an_observation_recorded_outside_the_series_is_left_to_its_recorder() {
    let mut d = Deployment::new();
    let outsider = round_on_an_outsider_observation(&mut d);
    past_retention(&mut d, FIRST_START);
    expect_ok(d.close_round(FIRST_START), "close_round");
    let open = observation_address(&d.feed, FIRST_START);
    let rent = d.env.lamports(&open);
    assert!(rent > 0, "not ours to close: the outsider recorded it");
    let by_payer = close_observation_ix(&d.env.payer.pubkey(), &open, &outsider.pubkey());
    expect_code(
        d.env.send(&[by_payer], &[]),
        feeds_code(FeedsError::NotCloseAuthority),
    );
    let before = d.env.lamports(&outsider.pubkey());
    let by_recorder = close_observation_ix(&outsider.pubkey(), &open, &outsider.pubkey());
    expect_ok(
        d.env.send(&[by_recorder], &[&outsider]),
        "the recorder closes it",
    );
    assert_eq!(gain(&d, &outsider.pubkey(), before), rent);
}

/// The six accounts `initialize_market` creates for `market_id`, named.
fn amm_accounts(market_id: u64) -> [(&'static str, Pubkey); 6] {
    let amm = amm_market_addresses(market_id);
    [
        ("market", amm.market),
        ("yes_mint", amm.yes_mint),
        ("no_mint", amm.no_mint),
        ("vault", amm.vault),
        ("yes_metadata", amm.yes_metadata),
        ("no_metadata", amm.no_metadata),
    ]
}

fn held_by(d: &Deployment, accounts: &[(&str, Pubkey)]) -> u64 {
    accounts.iter().map(|(_, key)| d.env.lamports(key)).sum()
}

fn log_amm_accounts(d: &Deployment, accounts: &[(&str, Pubkey)]) {
    for (label, key) in accounts {
        let account = d.env.svm.get_account(key).expect("AMM account");
        let (owner, len, lamports) = (account.owner, account.data.len(), account.lamports);
        println!("{{\"metric\":\"amm_account\",\"account\":\"{label}\",\"owner\":\"{owner}\",\"data_len\":{len},\"lamports\":{lamports}}}");
    }
}

#[test]
fn the_amm_accounts_keep_the_series_rent_after_the_round_is_closed() {
    let mut d = Deployment::new();
    let before = d.env.lamports(&d.market_authority);
    expect_ok(d.open_round(FIRST_START, MARKET_ID), "open_round");
    let paid = before - d.env.lamports(&d.market_authority);
    let accounts = amm_accounts(MARKET_ID);
    assert_eq!(
        held_by(&d, &accounts),
        paid,
        "the PDA paid exactly these six"
    );
    log_amm_accounts(&d, &accounts);
    settle(&mut d, FIRST_START, RoundBoundary::Open, BTC_PRICE_97K);
    settle(&mut d, FIRST_START, RoundBoundary::Close, BTC_PRICE_97K);
    expect_ok(d.resolve(FIRST_START, MARKET_ID), "resolve");
    past_retention(&mut d, FIRST_START);
    expect_ok(d.close_round(FIRST_START), "close_round");
    assert_eq!(held_by(&d, &accounts), paid, "nothing closes them");
}
