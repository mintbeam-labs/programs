use super::*;
use crate::chain::fakes::{fixture_price_update, FakeSolanaRpc};
use crate::signed_payload::split_signed_payload;

const NOW: i64 = 1_796_591_410;

fn observed(publish_time: i64) -> ObservedPrice {
    ObservedPrice {
        price: 1,
        conf: 0,
        expo: -8,
        publish_time,
        prev_publish_time: publish_time - 1,
    }
}

fn feed_id(asset: &Asset) -> [u8; 32] {
    FeedId::from_hex(asset.pyth_feed_id).unwrap().0
}

/// The saved Hermes update of `name` (btc_usd, sol_usd, eth_usd) at 1796591400.
fn saved_payload(name: &str) -> SignedPayload {
    let body = match name {
        "btc_usd" => include_str!("../../tests/fixtures/pyth/btc_usd_1796591400.json"),
        "sol_usd" => include_str!("../../tests/fixtures/pyth/sol_usd_1796591400.json"),
        _ => include_str!("../../tests/fixtures/pyth/eth_usd_1796591400.json"),
    };
    let parsed = crate::parse_hermes_response(body).unwrap();
    split_signed_payload(&parsed.payload).unwrap()
}

fn due(asset: Asset, stored_publish_time: Option<i64>) -> DueMajor {
    DueMajor {
        asset,
        account: Pubkey::new_unique(),
        stored_publish_time,
    }
}

#[test]
fn unsponsored_majors_are_due_at_every_tick() {
    let [btc, _sol, eth] = ASSETS;
    assert!(is_due(&btc, &Ok(observed(NOW)), NOW));
    assert!(is_due(&eth, &Ok(observed(NOW)), NOW));
    assert!(is_due(&btc, &Err("absent".into()), NOW));
}

#[test]
fn sol_is_paid_for_only_once_readers_refuse_it() {
    let sol = ASSETS[1];
    assert_eq!(sol.symbol, "SOL/USD");
    assert!(
        !is_due(&sol, &Ok(observed(NOW - 56)), NOW),
        "the sponsor's cycle"
    );
    assert!(
        !is_due(&sol, &Ok(observed(NOW - 60)), NOW),
        "60 s exactly is still readable"
    );
    assert!(is_due(&sol, &Ok(observed(NOW - 61)), NOW));
    assert!(is_due(&sol, &Err("absent".into()), NOW));
}

#[test]
fn due_majors_reads_every_shard_account() {
    let rpc = FakeSolanaRpc::default();
    let [btc, sol, _eth] = ASSETS;
    let account = |asset: &Asset| crate::pool_addresses::push_price_address_of(&feed_id(asset));
    rpc.put(account(&btc), fixture_price_update(feed_id(&btc), 9, NOW));
    rpc.put(
        account(&sol),
        fixture_price_update(feed_id(&sol), 9, NOW - 56),
    );
    let found = due_majors(&rpc, NOW).unwrap();
    let symbols: Vec<(&str, Option<i64>)> = found
        .iter()
        .map(|major| (major.asset.symbol, major.stored_publish_time))
        .collect();
    assert_eq!(
        symbols,
        [("BTC/USD", Some(NOW)), ("ETH/USD", None)],
        "SOL is fresh from its sponsor"
    );
    rpc.put(
        account(&sol),
        fixture_price_update(feed_id(&sol), 9, NOW - 600),
    );
    let found = due_majors(&rpc, NOW).unwrap();
    assert_eq!(found.len(), 3);
    assert_eq!(found[1].account, account(&sol));
}

#[test]
fn updates_signing_the_same_root_share_one_vaa_group() {
    let payloads = [
        saved_payload("btc_usd"),
        saved_payload("sol_usd"),
        saved_payload("eth_usd"),
    ];
    assert_ne!(
        payloads[0].vaa, payloads[2].vaa,
        "ETH was signed by other guardians"
    );
    let majors: Vec<DueMajor> = ASSETS
        .iter()
        .map(|asset| due(*asset, Some(1_796_591_399)))
        .collect();
    let groups = vaa_groups(&payloads, &majors).unwrap();
    assert_eq!(groups.len(), 1);
    let symbols: Vec<&str> = groups[0].posts.iter().map(|post| post.symbol).collect();
    assert_eq!(symbols, ["BTC/USD", "SOL/USD", "ETH/USD"]);
    assert_eq!(
        (groups[0].posts[0].price, groups[0].posts[0].publish_time),
        (4_656_824_955_344, 1_796_591_400)
    );
}

#[test]
fn a_major_already_holding_that_update_is_left_out() {
    let payloads = [saved_payload("btc_usd")];
    let groups = vaa_groups(&payloads, &[due(ASSETS[0], Some(1_796_591_400))]).unwrap();
    assert!(groups.is_empty());
}

#[test]
fn a_requested_major_missing_from_the_answer_is_an_error() {
    let error = vaa_groups(&[saved_payload("btc_usd")], &[due(ASSETS[2], None)]).unwrap_err();
    assert!(error.contains("no update for ETH/USD"), "{error}");
}

#[test]
fn a_vaa_body_skips_header_and_signatures() {
    let mut vaa = vec![1, 0, 0, 0, 1, 2];
    vaa.extend([7; 132]);
    vaa.extend([9, 9]);
    assert_eq!(vaa_body(&vaa).unwrap(), [9, 9]);
    assert!(vaa_body(&vaa[..100])
        .unwrap_err()
        .contains("expected at least 138"));
    assert!(vaa_body(&[1, 0]).unwrap_err().contains("6-byte header"));
}
