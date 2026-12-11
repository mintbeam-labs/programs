//! What `publish-mainnet-prices` checks before it reads anything else: the keeper's
//! `mainnet` build, the cluster (mainnet by genesis hash, or a local fork with
//! `--rehearsal`), and its key, which must be a separate hot key: never the owner's
//! publisher (`3JUPTgTa…`, the deploy payer) nor the upgrade authority (`CJ841sEq…`), nor
//! the publisher and upgrade authority the deployments file names, so neither ever sits on
//! a server. A rehearsal's file names its own throwaway pair, refused the same way.

use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use serde_json::Value;

use crate::mainnet_guard::{
    check_mainnet_build, check_majors_cluster, MajorsCluster, MAINNET_PUBLISHER,
    MAINNET_UPGRADE_AUTHORITY,
};
use crate::publish_args::{PublishArgs, PUBLISH_COMMAND};

/// Build, cluster and key, in that order; `genesis` is the RPC's, `deployment` the file.
///
/// Example: `check_publish_target(&args, &rpc.genesis_hash()?, &hot.pubkey(), true, file.as_ref())?`.
pub fn check_publish_target(
    args: &PublishArgs,
    genesis: &str,
    hot_key: &Pubkey,
    mainnet_build: bool,
    deployment: Option<&Value>,
) -> Result<MajorsCluster, String> {
    check_mainnet_build(PUBLISH_COMMAND, mainnet_build)?;
    let cluster = check_majors_cluster(&args.url, genesis, args.rehearsal)?;
    check_hot_key(hot_key, deployment)?;
    Ok(cluster)
}

/// Refuse a key that may deploy, upgrade or register: the publisher only posts prices.
///
/// Example: `check_hot_key(&hot.pubkey(), Some(&read_deployment(path)?))?`.
pub fn check_hot_key(hot_key: &Pubkey, deployment: Option<&Value>) -> Result<(), String> {
    let refused = refused_keys(deployment);
    match refused.iter().find(|(key, _)| key == hot_key) {
        None => Ok(()),
        Some((_, role)) => Err(format!(
            "--keypair holds {hot_key}, the {role}; expected a separate hot key that holds little SOL"
        )),
    }
}

/// The owner's two keys, then those the deployments file names.
fn refused_keys(deployment: Option<&Value>) -> Vec<(Pubkey, &'static str)> {
    let owner = [
        (MAINNET_PUBLISHER, "mainnet publisher and deploy payer"),
        (MAINNET_UPGRADE_AUTHORITY, "mainnet upgrade authority"),
    ];
    let named = owner
        .into_iter()
        .chain(deployment.map_or(Vec::new(), file_keys));
    named
        .filter_map(|(text, role)| Pubkey::from_str(text).ok().map(|key| (key, role)))
        .collect()
}

/// The publisher and upgrade authority a deployments file names (empty when absent).
fn file_keys(content: &Value) -> Vec<(&str, &'static str)> {
    let field = |name: &str| content[name].as_str().unwrap_or_default();
    vec![
        (field("publisher"), "deployments file's publisher"),
        (
            field("upgrade_authority"),
            "deployments file's upgrade authority",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster_guard::MAINNET_GENESIS;
    use serde_json::json;

    fn args(url: &str, rehearsal: bool) -> PublishArgs {
        PublishArgs {
            url: url.into(),
            keypair: "k".into(),
            max_spend_lamports_per_day: 1,
            spend_ledger: None,
            every_secs: 45,
            balance_floor_lamports: 0,
            priority_fee_micro_lamports: 0,
            demand_url: None,
            deployments: "d".into(),
            hermes_url: None,
            rehearsal,
            once: true,
        }
    }

    #[test]
    fn the_owners_keys_are_refused_by_name() {
        let publisher = Pubkey::from_str(MAINNET_PUBLISHER).unwrap();
        let authority = Pubkey::from_str(MAINNET_UPGRADE_AUTHORITY).unwrap();
        let payer = check_hot_key(&publisher, None).unwrap_err();
        assert!(
            payer.contains("mainnet publisher and deploy payer"),
            "{payer}"
        );
        let upgrade = check_hot_key(&authority, None).unwrap_err();
        assert!(upgrade.contains("upgrade authority"), "{upgrade}");
        assert!(check_hot_key(&Pubkey::new_unique(), None).is_ok());
    }

    #[test]
    fn the_deployments_files_keys_are_refused_too() {
        let (payer, authority) = (Pubkey::new_unique(), Pubkey::new_unique());
        let file =
            json!({"publisher": payer.to_string(), "upgrade_authority": authority.to_string()});
        assert!(check_hot_key(&payer, Some(&file))
            .unwrap_err()
            .contains("file's publisher"));
        assert!(check_hot_key(&authority, Some(&file))
            .unwrap_err()
            .contains("file's upgrade authority"));
        assert!(check_hot_key(
            &Pubkey::new_unique(),
            Some(&json!({"upgrade_authority": null}))
        )
        .is_ok());
    }

    #[test]
    fn build_then_cluster_then_key() {
        let hot = Pubkey::new_unique();
        let remote = args("https://rpc.example", false);
        assert!(
            check_publish_target(&remote, MAINNET_GENESIS, &hot, false, None)
                .unwrap_err()
                .contains("mainnet build")
        );
        assert_eq!(
            check_publish_target(&remote, MAINNET_GENESIS, &hot, true, None),
            Ok(MajorsCluster::Mainnet)
        );
        assert!(check_publish_target(&remote, "other", &hot, true, None).is_err());
        let local = args("http://127.0.0.1:28999", false);
        assert!(
            check_publish_target(&local, MAINNET_GENESIS, &hot, true, None)
                .unwrap_err()
                .contains("--rehearsal")
        );
        let rehearsal = args("http://127.0.0.1:28999", true);
        assert_eq!(
            check_publish_target(&rehearsal, "fork", &hot, true, None),
            Ok(MajorsCluster::Rehearsal)
        );
        let owner = Pubkey::from_str(MAINNET_PUBLISHER).unwrap();
        assert!(check_publish_target(&rehearsal, "fork", &owner, true, None).is_err());
    }
}
