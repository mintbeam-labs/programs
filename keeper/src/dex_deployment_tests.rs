use super::*;
use mintbeam_feeds::asset_binding::{USDC, WRAPPED_SOL};
use mintbeam_feeds::pool_source::PoolLayout;
use mintbeam_feeds::{PriceSource, PriceSourceKind};
use serde_json::json;

use crate::config::{parse_series_spec, FEED_LIMITS};
use crate::deployment_file::deployment_json;
use crate::instructions::feeds::symbol_bytes;
use crate::setup::setup_targets;

fn swap_config() -> FeedConfig {
    FeedConfig {
        authority: Pubkey::new_unique(),
        symbol: symbol_bytes("LUCY/USD").unwrap(),
        source: PriceSource {
            kind: PriceSourceKind::DexPoolSpot,
            feed_id: [0; 32],
        },
        limits: FEED_LIMITS,
        bump: 254,
        asset_mint: Pubkey::new_unique(),
        dex: Some(DexFeedConfig {
            pool: Pubkey::new_unique(),
            layout: PoolLayout::PumpSwap,
            paired_mint: WRAPPED_SOL,
            token_decimals: 6,
            paired_decimals: 9,
            major_feed: Pubkey::new_unique(),
            min_paired_reserve: 10_000_000_000,
        }),
    }
}

fn swap_entry() -> (DexFeedEntry, Vec<Pubkey>) {
    let (feed, vaults) = (Pubkey::new_unique(), vec![Pubkey::new_unique(); 2]);
    let entry = dex_feed_entry(&feed, &swap_config(), &vaults, &Pubkey::new_unique()).unwrap();
    (entry, vaults)
}

#[test]
fn an_entry_lists_every_read_account_in_order() {
    let (entry, vaults) = swap_entry();
    let expected: Vec<String> = [&entry.address, &entry.pool, &entry.major_feed]
        .into_iter()
        .chain([&entry.major_price_account])
        .cloned()
        .chain(vaults.iter().map(ToString::to_string))
        .collect();
    assert_eq!(entry.read_accounts, expected);
    assert_eq!(
        (entry.symbol.as_str(), entry.layout.as_str()),
        ("LUCY/USD", "pump-swap")
    );
    assert_eq!(
        (entry.min_paired_reserve.as_str(), entry.max_price_age_secs),
        ("10000000000", 60)
    );
}

#[test]
fn an_entry_parses_back_to_the_keys_it_was_made_from() {
    let (entry, vaults) = swap_entry();
    let keys = entry.read_keys().unwrap();
    assert_eq!(keys.feed.to_string(), entry.address);
    assert_eq!(
        (keys.layout, keys.accounts.vaults),
        (PoolLayout::PumpSwap, vaults)
    );
    let mut broken = entry;
    broken.layout = "orca".into();
    assert!(broken.read_keys().unwrap_err().contains("layout=orca"));
}

#[test]
fn a_pyth_feed_is_not_a_dex_entry() {
    let mut config = swap_config();
    config.dex = None;
    config.source.kind = PriceSourceKind::PythPull;
    let error = dex_feed_entry(&Pubkey::new_unique(), &config, &[], &Pubkey::new_unique());
    assert!(error.unwrap_err().contains("expected a DEX feed"));
}

#[test]
fn a_file_without_the_list_has_no_entries() {
    assert!(dex_feeds_of(&json!({"cluster": "devnet"}))
        .unwrap()
        .is_empty());
    assert!(dex_feeds_of(&json!({"dex_feeds": "x"}))
        .unwrap_err()
        .contains("dex_feeds"));
}

#[test]
fn adding_an_entry_keeps_every_other_field_and_replaces_the_same_feed() {
    let original = json!({"cluster": "devnet", "feeds": [{"symbol": "SOL/USD"}]});
    let (first, _) = swap_entry();
    let once = with_dex_feed(&original, first.clone()).unwrap();
    let mut changed = first.clone();
    changed.min_paired_reserve = "1".into();
    let twice = with_dex_feed(&once, changed.clone()).unwrap();
    assert_eq!(dex_feeds_of(&twice).unwrap(), vec![changed]);
    let (second, _) = swap_entry();
    let both = with_dex_feed(&twice, second).unwrap();
    assert_eq!(dex_feeds_of(&both).unwrap().len(), 2);
    assert_eq!(
        (both["cluster"].clone(), both["feeds"].clone()),
        (original["cluster"].clone(), original["feeds"].clone())
    );
}

#[test]
fn a_rewritten_setup_keeps_the_dex_feeds() {
    let (entry, _) = swap_entry();
    let previous = with_dex_feed(&json!({"cluster": "devnet"}), entry).unwrap();
    let kept = keep_dex_feeds(json!({"cluster": "devnet"}), Some(&previous));
    assert_eq!(kept["dex_feeds"], previous["dex_feeds"]);
    assert!(keep_dex_feeds(json!({}), None).get("dex_feeds").is_none());
}

#[test]
fn an_entry_is_found_by_symbol_or_address() {
    let (entry, _) = swap_entry();
    let content = with_dex_feed(&json!({}), entry.clone()).unwrap();
    assert_eq!(find_dex_feed(&content, "LUCY/USD").unwrap(), entry);
    assert_eq!(find_dex_feed(&content, &entry.address).unwrap(), entry);
    let error = find_dex_feed(&content, "WIF/USD").unwrap_err();
    assert!(
        error.contains("'WIF/USD'") && error.contains("LUCY/USD"),
        "{error}"
    );
}

#[test]
fn the_major_is_the_setup_feed_bound_to_the_paired_mint() {
    let specs = [parse_series_spec("BTC/USD:300").unwrap()];
    let targets = setup_targets(&Pubkey::new_unique(), &Pubkey::new_unique(), &specs);
    let content = deployment_json("devnet", "genesis", &targets);
    assert_eq!(
        major_feed_for(&content, &WRAPPED_SOL).unwrap(),
        targets.feeds[1].address
    );
    assert!(major_feed_for(&content, &USDC)
        .unwrap_err()
        .contains("eaa020c61cc479712813461ce153894a96a6c00b21ed0cfc2798d1f9a9e9c94a"));
    assert!(major_feed_for(&content, &Pubkey::default()).is_err());
}

#[test]
fn vault_texts_parse_in_order_and_a_bad_one_is_named() {
    let keys = [Pubkey::new_unique(), Pubkey::new_unique()];
    let texts: Vec<String> = keys.iter().map(Pubkey::to_string).collect();
    assert_eq!(parse_keys(&texts).unwrap(), keys.to_vec());
    let bad = vec![texts[0].clone(), "not-a-key".to_string()];
    assert!(parse_keys(&bad).unwrap_err().contains("not-a-key"));
}
