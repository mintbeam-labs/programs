//! The keeper's only paths that write to mainnet, both from its `mainnet` build:
//! `register-mainnet-majors`, signed by the owner's publisher key under a program whose
//! upgrade authority is the owner's, and `publish-mainnet-prices` (`crate::publish_guard`),
//! signed by a separate hot key that posts Pyth updates only. A rehearsal targets a local
//! fork with throwaway keys. Everything else stays behind `crate::cluster_guard`, which
//! refuses mainnet always.

use anchor_lang::prelude::Pubkey;

use crate::chain::http_rpc::endpoint_label;
use crate::cluster_guard::{is_local_url, DEVNET_GENESIS, MAINNET_GENESIS};

/// The publisher the owner created for mainnet (public address): it pays for and signs
/// the three majors, and the feed addresses derive from it.
pub const MAINNET_PUBLISHER: &str = "3JUPTgTadJ7E16gDF6c1VuSNCyqwAjKAFzThVp7tL8q9";
/// The upgrade authority the owner created (public address); the deployed program must name it.
pub const MAINNET_UPGRADE_AUTHORITY: &str = "CJ841sEqsA3rKPauVL7YPJpnSpjaG2xfwsqBWkZKqEwz";

/// The cluster `register-mainnet-majors` accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MajorsCluster {
    Mainnet,
    /// A local fork (surfpool) with throwaway keys and a stand-in program id.
    Rehearsal,
}

impl MajorsCluster {
    /// The `cluster` field of the deployments file. Example: `MajorsCluster::Mainnet.name()`.
    pub fn name(self) -> &'static str {
        match self {
            MajorsCluster::Mainnet => "mainnet-beta",
            MajorsCluster::Rehearsal => "rehearsal",
        }
    }
}

/// Refuse `command` from a keeper built without its `mainnet` feature: its Feeds id is devnet's.
///
/// Example: `check_mainnet_build("register-mainnet-majors", cfg!(feature = "mainnet"))?`.
pub fn check_mainnet_build(command: &str, mainnet_build: bool) -> Result<(), String> {
    if mainnet_build {
        return Ok(());
    }
    Err(format!(
        "{command} needs the keeper's mainnet build (cargo build -p \
         mintbeam_keeper --release --features mainnet); this build answers to Feeds {}",
        mintbeam_feeds::ID
    ))
}

/// Accept mainnet by its genesis hash on a remote URL, or a local URL with `rehearsal`.
///
/// Example: `check_majors_cluster(url, MAINNET_GENESIS, false) == Ok(MajorsCluster::Mainnet)`.
pub fn check_majors_cluster(
    raw_url: &str,
    genesis: &str,
    rehearsal: bool,
) -> Result<MajorsCluster, String> {
    // Messages name only scheme and host: a private RPC URL may carry an API key.
    let url = endpoint_label(raw_url);
    if rehearsal {
        return match is_local_url(raw_url) {
            true => Ok(MajorsCluster::Rehearsal),
            false => Err(format!(
                "--rehearsal needs a local RPC, got '{url}', expected http://127.0.0.1:<port>"
            )),
        };
    }
    if is_local_url(raw_url) {
        return Err(format!(
            "'{url}' is a local cluster, expected a mainnet RPC; add --rehearsal to target it"
        ));
    }
    check_mainnet_genesis(&url, genesis)
}

fn check_mainnet_genesis(url: &str, genesis: &str) -> Result<MajorsCluster, String> {
    if genesis == MAINNET_GENESIS {
        return Ok(MajorsCluster::Mainnet);
    }
    let devnet = if genesis == DEVNET_GENESIS {
        " (devnet)"
    } else {
        ""
    };
    Err(format!(
        "genesis hash '{genesis}'{devnet} at '{url}', expected mainnet's {MAINNET_GENESIS}"
    ))
}

/// On mainnet the signing key must be the owner's publisher; a rehearsal's is throwaway.
///
/// Example: `check_publisher(MajorsCluster::Mainnet, &keypair.pubkey())?`.
pub fn check_publisher(cluster: MajorsCluster, publisher: &Pubkey) -> Result<(), String> {
    if cluster == MajorsCluster::Rehearsal || publisher.to_string() == MAINNET_PUBLISHER {
        return Ok(());
    }
    Err(format!(
        "--keypair holds {publisher}, expected the mainnet publisher {MAINNET_PUBLISHER}"
    ))
}

/// On mainnet the deployed program's upgrade authority must be the owner's.
///
/// Example: `check_upgrade_authority(MajorsCluster::Mainnet, Some(authority))?`.
pub fn check_upgrade_authority(
    cluster: MajorsCluster,
    authority: Option<Pubkey>,
) -> Result<(), String> {
    let shown = authority.map_or("none (immutable)".to_string(), |key| key.to_string());
    if cluster == MajorsCluster::Rehearsal || shown == MAINNET_UPGRADE_AUTHORITY {
        return Ok(());
    }
    Err(format!(
        "Feeds {} has upgrade authority {shown}, expected {MAINNET_UPGRADE_AUTHORITY}",
        mintbeam_feeds::ID
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    const LOCAL: &str = "http://127.0.0.1:28899";
    const KEYED: &str = "https://rpc.example.com/v1/k3y?api-key=s3cret";

    #[test]
    fn mainnet_is_accepted_by_its_genesis_hash_only() {
        assert_eq!(
            check_majors_cluster(KEYED, MAINNET_GENESIS, false),
            Ok(MajorsCluster::Mainnet)
        );
        let devnet = check_majors_cluster(KEYED, DEVNET_GENESIS, false).unwrap_err();
        assert!(
            devnet.contains("(devnet)") && devnet.contains(MAINNET_GENESIS),
            "{devnet}"
        );
        assert!(
            !devnet.contains("s3cret") && !devnet.contains("k3y"),
            "{devnet}"
        );
    }

    #[test]
    fn a_rehearsal_needs_a_local_url_and_a_local_url_needs_the_flag() {
        assert_eq!(
            check_majors_cluster(LOCAL, MAINNET_GENESIS, true),
            Ok(MajorsCluster::Rehearsal)
        );
        assert!(check_majors_cluster(KEYED, MAINNET_GENESIS, true)
            .unwrap_err()
            .contains("needs a local RPC"));
        assert!(check_majors_cluster(LOCAL, MAINNET_GENESIS, false)
            .unwrap_err()
            .contains("--rehearsal"));
    }

    #[test]
    fn only_the_mainnet_build_runs_the_command() {
        assert!(check_mainnet_build("register-mainnet-majors", true).is_ok());
        let refused = check_mainnet_build("publish-mainnet-prices", false).unwrap_err();
        assert!(refused.contains("--features mainnet"), "{refused}");
        assert!(
            refused.starts_with("publish-mainnet-prices needs"),
            "{refused}"
        );
    }

    #[test]
    fn mainnet_needs_the_owners_publisher_and_upgrade_authority() {
        let publisher = Pubkey::from_str(MAINNET_PUBLISHER).unwrap();
        let authority = Pubkey::from_str(MAINNET_UPGRADE_AUTHORITY).unwrap();
        let other = Pubkey::new_unique();
        assert!(check_publisher(MajorsCluster::Mainnet, &publisher).is_ok());
        assert!(check_publisher(MajorsCluster::Mainnet, &other).is_err());
        assert!(check_publisher(MajorsCluster::Rehearsal, &other).is_ok());
        assert!(check_upgrade_authority(MajorsCluster::Mainnet, Some(authority)).is_ok());
        let held = check_upgrade_authority(MajorsCluster::Mainnet, Some(other)).unwrap_err();
        assert!(held.contains(&other.to_string()), "{held}");
        assert!(check_upgrade_authority(MajorsCluster::Mainnet, None).is_err());
        assert!(check_upgrade_authority(MajorsCluster::Rehearsal, None).is_ok());
    }
}
