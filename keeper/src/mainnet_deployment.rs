//! `deployments/mainnet.json`: the shape of `devnet.json` restricted to what mainnet has:
//! the Feeds program, its publisher and upgrade authority, the three majors, the Pyth
//! accounts they read and who keeps each one fresh. Written by `register-mainnet-majors`,
//! never by hand; public data only.

use anchor_lang::prelude::Pubkey;
use serde_json::{json, Value};

use crate::deployment_file::feed_json;
use crate::dex_deployment::keep_dex_feeds;
use crate::mainnet_guard::MajorsCluster;
use crate::mainnet_majors::MajorTarget;
use crate::publish_args::DEFAULT_EVERY_SECS;
use crate::publish_plan::SPONSORED_MAJORS;
use crate::setup::FeedTarget;

/// What one run of `register-mainnet-majors` found or made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainnetRecord {
    pub cluster: MajorsCluster,
    pub genesis_hash: String,
    pub publisher: Pubkey,
    pub upgrade_authority: Option<Pubkey>,
    pub majors: Vec<MajorTarget>,
}

/// The file's content; `dex_feeds` (rehearsal visitors' feeds) of `previous` are kept.
///
/// Example: `mainnet_deployment_json(&record, None)["feeds"][0]["price_account"]`.
pub fn mainnet_deployment_json(record: &MainnetRecord, previous: Option<&Value>) -> Value {
    let fresh = json!({
        "cluster": record.cluster.name(),
        "genesis_hash": record.genesis_hash,
        "programs": {
            "mintbeam_feeds": mintbeam_feeds::ID.to_string(),
            "pyth_solana_receiver": pyth_solana_receiver_sdk::ID.to_string(),
            "pyth_push_oracle": pyth_solana_receiver_sdk::PYTH_PUSH_ORACLE_ID.to_string(),
        },
        "publisher": record.publisher.to_string(),
        "upgrade_authority": record.upgrade_authority.map(|key| key.to_string()),
        "feeds": record.majors.iter().map(major_json).collect::<Vec<Value>>(),
        "derivations": derivations_json(),
    });
    keep_dex_feeds(fresh, previous)
}

fn major_json(major: &MajorTarget) -> Value {
    let target = FeedTarget {
        asset: major.asset,
        address: major.feed,
    };
    let mut entry = feed_json(&target);
    entry["price_account"] = json!(major.price_account.to_string());
    entry["price_refresh"] = price_refresh_json(major.asset.symbol);
    entry
}

/// Who rewrites the major's price account, and the promise a reader can rely on.
///
/// Example: `price_refresh_json("BTC/USD")["about_every_secs"] == 15`.
pub fn price_refresh_json(symbol: &str) -> Value {
    let anyone = "pyth_push_oracle update_price_feed is permissionless: a program that needs a \
fresher price passes its own verified update in the same transaction";
    if SPONSORED_MAJORS.contains(&symbol) {
        return json!({"by": "Pyth's sponsor, about every 55 s", "anyone": anyone,
            "fallback": "publish-mainnet-prices once the account is older than 60 s"});
    }
    json!({"by": "publish-mainnet-prices", "about_every_secs": DEFAULT_EVERY_SECS,
        "anyone": anyone})
}

fn derivations_json() -> Value {
    json!({
        "feed": "PDA of mintbeam_feeds, seeds [\"feed\", publisher, symbol as 16 bytes zero-padded]",
        "price_account": "PDA of pyth_push_oracle, seeds [shard 0 as u16 little-endian, pyth_feed_id]",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mainnet_majors::major_targets;

    fn record() -> MainnetRecord {
        let publisher = Pubkey::new_unique();
        MainnetRecord {
            cluster: MajorsCluster::Rehearsal,
            genesis_hash: "RehearsaLForkGenesisNotMainnet1111111111111".into(),
            publisher,
            upgrade_authority: Some(Pubkey::new_unique()),
            majors: major_targets(&publisher),
        }
    }

    #[test]
    fn the_file_names_the_program_the_publisher_and_three_majors_only() {
        let content = mainnet_deployment_json(&record(), None);
        assert_eq!(content["cluster"], "rehearsal");
        let programs = content["programs"].as_object().unwrap();
        assert_eq!(programs.len(), 3, "{content}");
        assert_eq!(programs["mintbeam_feeds"], mintbeam_feeds::ID.to_string());
        let symbols: Vec<&str> = content["feeds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|feed| feed["symbol"].as_str().unwrap())
            .collect();
        assert_eq!(symbols, ["BTC/USD", "SOL/USD", "ETH/USD"]);
        assert!(content["feeds"][0]["price_account"].is_string());
        for absent in ["keeper", "collateral", "series"] {
            assert!(content.get(absent).is_none(), "{absent} in {content}");
        }
    }

    /// Only the mainnet build compiles the deployed Feeds id the file records.
    #[cfg(feature = "mainnet")]
    #[test]
    fn the_committed_file_is_what_the_code_writes_for_its_own_record() {
        use std::str::FromStr;
        let committed: Value =
            serde_json::from_str(include_str!("../../deployments/mainnet.json")).unwrap();
        let key = |name: &str| Pubkey::from_str(committed[name].as_str().unwrap()).unwrap();
        let record = MainnetRecord {
            cluster: MajorsCluster::Mainnet,
            genesis_hash: committed["genesis_hash"].as_str().unwrap().into(),
            publisher: key("publisher"),
            upgrade_authority: Some(key("upgrade_authority")),
            majors: major_targets(&key("publisher")),
        };
        assert_eq!(
            mainnet_deployment_json(&record, Some(&committed)),
            committed
        );
    }

    #[test]
    fn sol_is_refreshed_by_its_sponsor_and_the_others_by_the_publisher() {
        assert_eq!(price_refresh_json("BTC/USD")["about_every_secs"], 15);
        assert_eq!(
            price_refresh_json("ETH/USD")["by"],
            "publish-mainnet-prices"
        );
        let sol = price_refresh_json("SOL/USD");
        assert!(
            sol["by"].as_str().unwrap().contains("sponsor")
                && sol.get("about_every_secs").is_none()
        );
    }

    #[test]
    fn a_rewrite_keeps_the_dex_feeds_of_the_previous_file() {
        let previous = json!({"dex_feeds": [{"symbol": "LUCY/USD"}]});
        let content = mainnet_deployment_json(&record(), Some(&previous));
        assert_eq!(content["dex_feeds"][0]["symbol"], "LUCY/USD");
    }
}
