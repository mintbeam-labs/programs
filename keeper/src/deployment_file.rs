//! `deployments/<cluster>.json`: the public addresses a client needs (programs, mint,
//! feeds, series) and how to derive the rest. Public data only, never a key.

use std::path::Path;
use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::config::FEED_LIMITS;
use crate::instructions::amm::AMM_PROTOCOL_DAO;
use crate::instructions::pyth_receiver::WORMHOLE_RECEIVER_ID;
use crate::instructions::token::COLLATERAL_DECIMALS;
use crate::instructions::METAPLEX_ID;
use crate::setup::{FeedTarget, SeriesTarget, SetupTargets};

/// The file's content for a finished setup on `cluster` (genesis `genesis_hash`).
///
/// Example: `deployment_json("devnet", DEVNET_GENESIS, &targets)["series"][0]["address"]`.
pub fn deployment_json(cluster: &str, genesis_hash: &str, targets: &SetupTargets) -> Value {
    json!({
        "cluster": cluster,
        "genesis_hash": genesis_hash,
        "programs": programs_json(),
        "keeper": targets.keeper.to_string(),
        "collateral": {
            "mint": targets.mint.to_string(),
            "decimals": COLLATERAL_DECIMALS,
            "note": "test collateral minted by the keeper; no value",
            "amm_protocol_dao_account": targets.dao_collateral.to_string(),
        },
        "feeds": targets.feeds.iter().map(feed_json).collect::<Vec<Value>>(),
        "series": targets.series.iter().map(series_json).collect::<Vec<Value>>(),
        "derivations": derivations_json(),
    })
}

fn programs_json() -> Value {
    json!({
        "mintbeam_feeds": mintbeam_feeds::ID.to_string(),
        "mintbeam_predict": mintbeam_predict::ID.to_string(),
        "pm_amm": mintbeam_predict::pm_amm::ID.to_string(),
        "pyth_solana_receiver": pyth_solana_receiver_sdk::ID.to_string(),
        "wormhole_receiver": WORMHOLE_RECEIVER_ID.to_string(),
        "metaplex_token_metadata": METAPLEX_ID.to_string(),
        "amm_protocol_dao": AMM_PROTOCOL_DAO.to_string(),
    })
}

/// One registered Pyth feed as clients read it: symbol, address, Pyth id and limits.
///
/// Example: `feed_json(&FeedTarget { asset: ASSETS[0], address })["symbol"] == "BTC/USD"`.
pub fn feed_json(feed: &FeedTarget) -> Value {
    json!({
        "symbol": feed.asset.symbol,
        "address": feed.address.to_string(),
        "pyth_feed_id": feed.asset.pyth_feed_id,
        "limits": {
            "max_price_age_secs": FEED_LIMITS.max_price_age_secs,
            "max_boundary_lag_secs": FEED_LIMITS.max_boundary_lag_secs,
            "max_confidence_bps": FEED_LIMITS.max_confidence_bps,
        },
    })
}

fn series_json(series: &SeriesTarget) -> Value {
    let params = crate::config::series_params(&series.spec, &Default::default());
    json!({
        "label": series.spec.label(),
        "asset": series.spec.asset.symbol,
        "address": series.address.to_string(),
        "feed": series.feed.to_string(),
        "market_authority": series.market_authority.to_string(),
        "creator_fee_account": series.creator_fee_account.to_string(),
        "window_secs": params.window_secs,
        "void_grace_secs": params.void_grace_secs,
        "retention_secs": params.retention_secs,
        "max_open_ahead_secs": params.max_open_ahead_secs,
    })
}

fn derivations_json() -> Value {
    json!({
        "round": "PDA of mintbeam_predict, seeds [\"round\", series, start_ts as i64 little-endian]; start_ts is a multiple of window_secs",
        "amm_market": "PDA of pm_amm, seeds [\"market\", round.amm_market_id as u64 little-endian]",
        "observation": "PDA of mintbeam_feeds, seeds [\"observation\", feed, boundary_ts as i64 little-endian]",
    })
}

/// Write the file, pretty-printed, creating its folder.
///
/// Example: `write_deployment(Path::new("deployments/devnet.json"), &content)?`.
pub fn write_deployment(path: &Path, content: &Value) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
    }
    let text = serde_json::to_string_pretty(content).expect("a JSON value serializes") + "\n";
    std::fs::write(path, text).map_err(|e| format!("writing {}: {e}", path.display()))
}

/// A deployments file written by `setup`, as a JSON object.
///
/// Example: `read_deployment(Path::new("deployments/devnet.json"))?["keeper"]`.
pub fn read_deployment(path: &Path) -> Result<Value, String> {
    let shown = path.display();
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("reading {shown}: {e}, expected a deployments file from setup"))?;
    parse_deployment(&text, &shown.to_string())
}

/// The JSON object of a deployments file's text; `shown` names the file in errors.
///
/// Example: `parse_deployment(&text, "deployments/devnet.json")?["genesis_hash"]`.
pub fn parse_deployment(text: &str, shown: &str) -> Result<Value, String> {
    let content: Value =
        serde_json::from_str(text).map_err(|e| format!("{shown}: {e}, expected JSON"))?;
    match content.is_object() {
        true => Ok(content),
        false => Err(format!(
            "{shown} holds {content:.80}, expected a JSON object"
        )),
    }
}

/// The address the file records for the series `label`.
///
/// Example: `deployed_series_address(&content, "BTC/USD:300")?`.
pub fn deployed_series_address(content: &Value, label: &str) -> Result<Pubkey, String> {
    let listed = content["series"].as_array().cloned().unwrap_or_default();
    let entry = listed.iter().find(|series| series["label"] == label);
    let Some(entry) = entry else {
        let labels: Vec<&str> = listed.iter().filter_map(|s| s["label"].as_str()).collect();
        return Err(format!(
            "no series '{label}' in the deployments file, expected one of {labels:?}"
        ));
    };
    let address = entry["address"].as_str().unwrap_or_default();
    Pubkey::from_str(address).map_err(|e| {
        format!("series '{label}' has address '{address}' ({e}), expected a base58 pubkey")
    })
}

/// Refuse a file written for another cluster than the one the RPC reports.
///
/// Example: `check_deployment_genesis(&content, &rpc.genesis_hash()?, path)?`.
pub fn check_deployment_genesis(content: &Value, genesis: &str, path: &Path) -> Result<(), String> {
    let recorded = content["genesis_hash"].as_str().unwrap_or_default();
    match recorded == genesis {
        true => Ok(()),
        false => Err(format!(
            "{} records genesis '{recorded}', the RPC reports '{genesis}', expected the same cluster",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_series_address_is_read_by_label() {
        let address = Pubkey::new_unique();
        let content = json!({"series": [{"label": "BTC/USD:300", "address": address.to_string()}]});
        assert_eq!(
            deployed_series_address(&content, "BTC/USD:300"),
            Ok(address)
        );
        let missing = deployed_series_address(&content, "ETH/USD:300").unwrap_err();
        assert!(
            missing.contains("'ETH/USD:300'") && missing.contains("[\"BTC/USD:300\"]"),
            "{missing}"
        );
        let bad = json!({"series": [{"label": "BTC/USD:300", "address": "nope"}]});
        let error = deployed_series_address(&bad, "BTC/USD:300").unwrap_err();
        assert!(error.contains("'nope'"), "{error}");
    }

    #[test]
    fn a_file_for_another_cluster_is_refused() {
        let content = json!({"genesis_hash": "devnet-hash"});
        let path = Path::new("deployments/devnet.json");
        assert!(check_deployment_genesis(&content, "devnet-hash", path).is_ok());
        let error = check_deployment_genesis(&content, "fork-hash", path).unwrap_err();
        assert!(
            error.contains("'devnet-hash'") && error.contains("'fork-hash'"),
            "{error}"
        );
    }

    #[test]
    fn only_a_json_object_is_a_deployments_file() {
        let content = parse_deployment(r#"{"cluster": "devnet"}"#, "d.json").unwrap();
        assert_eq!(content["cluster"], "devnet");
        assert!(parse_deployment("[1]", "d.json")
            .unwrap_err()
            .contains("expected a JSON object"));
        assert!(parse_deployment("{", "d.json")
            .unwrap_err()
            .contains("d.json"));
    }

    use crate::config::parse_series_spec;
    use crate::setup::setup_targets;

    #[test]
    fn the_file_lists_programs_mint_feeds_and_series() {
        let specs = [parse_series_spec("BTC/USD:300").unwrap()];
        let targets = setup_targets(&Pubkey::new_unique(), &Pubkey::new_unique(), &specs);
        let content = deployment_json("devnet", "genesis", &targets);
        assert_eq!(
            content["programs"]["mintbeam_predict"],
            mintbeam_predict::ID.to_string()
        );
        assert_eq!(content["collateral"]["mint"], targets.mint.to_string());
        assert_eq!(content["feeds"].as_array().unwrap().len(), 3);
        assert_eq!(content["series"][0]["label"], "BTC/USD:300");
        assert_eq!(content["series"][0]["retention_secs"], 420);
    }

    #[test]
    fn the_observation_derivation_matches_the_builder() {
        let feed = Pubkey::new_unique();
        let (expected, _) = Pubkey::find_program_address(
            &[b"observation", feed.as_ref(), &1_200i64.to_le_bytes()],
            &mintbeam_feeds::ID,
        );
        assert_eq!(
            crate::instructions::feeds::observation_address(&feed, 1_200),
            expected
        );
    }
}
