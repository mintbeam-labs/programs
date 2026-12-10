//! Which cluster the keeper may write to: devnet, or a local fork when rehearsing.
//! Never mainnet. Mirrors `scripts/deploy-devnet.sh`. The keeper's `mainnet` build answers
//! to the mainnet Feeds id, so it writes only to a rehearsal through this guard; its one
//! path to mainnet is `register-mainnet-majors`, behind `crate::mainnet_guard`.

/// Genesis hashes read from the clusters with `solana genesis-hash` (2026-12-07).
pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

/// The cluster the guard accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClusterKind {
    Devnet,
    /// A local fork (surfpool); it may report its datasource's genesis hash.
    Rehearsal,
}

/// True for `http://127.0.0.1:<port>` and `http://localhost:<port>`.
///
/// Example: `is_local_url("http://127.0.0.1:18899")`.
pub fn is_local_url(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")
}

/// Accept devnet, or a local URL with `rehearsal`; refuse mainnet always.
///
/// Example: `check_cluster("https://api.devnet.solana.com", DEVNET_GENESIS, false) == Ok(ClusterKind::Devnet)`.
pub fn check_cluster(raw_url: &str, genesis: &str, rehearsal: bool) -> Result<ClusterKind, String> {
    check_cluster_for_build(raw_url, genesis, rehearsal, cfg!(feature = "mainnet"))
}

/// [`check_cluster`] for a keeper built with (`mainnet_build`) or without its `mainnet`
/// feature; the mainnet build accepts only a rehearsal.
///
/// Example: `check_cluster_for_build(url, DEVNET_GENESIS, false, true).is_err()`.
pub fn check_cluster_for_build(
    raw_url: &str,
    genesis: &str,
    rehearsal: bool,
    mainnet_build: bool,
) -> Result<ClusterKind, String> {
    // Messages name only scheme and host: a private RPC URL may carry an API key.
    let url = crate::chain::http_rpc::endpoint_label(raw_url);
    if genesis == MAINNET_GENESIS {
        return Err(format!(
            "'{url}' reports mainnet's genesis hash {genesis}; the keeper never writes to mainnet"
        ));
    }
    if mainnet_build && !rehearsal {
        return Err(format!(
            "this keeper is the mainnet build (Feeds {}): outside --rehearsal it writes only \
             through register-mainnet-majors; use the default build for '{url}'",
            mintbeam_feeds::ID
        ));
    }
    if rehearsal {
        return match is_local_url(raw_url) {
            true => Ok(ClusterKind::Rehearsal),
            false => Err(format!(
                "--rehearsal needs a local RPC, got '{url}', expected http://127.0.0.1:<port>"
            )),
        };
    }
    if is_local_url(raw_url) {
        return Err(format!(
            "'{url}' is a local cluster, expected a devnet RPC; add --rehearsal to target it"
        ));
    }
    match genesis == DEVNET_GENESIS {
        true => Ok(ClusterKind::Devnet),
        false => Err(format!(
            "genesis hash '{genesis}' at '{url}', expected devnet's {DEVNET_GENESIS}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "http://127.0.0.1:18899";
    const DEVNET: &str = "https://api.devnet.solana.com";

    #[test]
    fn errors_never_show_the_path_or_query_of_the_url() {
        let url = "https://rpc.example.com/v1/k3y?api-key=s3cret";
        let error = check_cluster(url, MAINNET_GENESIS, false).unwrap_err();
        assert!(
            error.contains("https://rpc.example.com")
                && !error.contains("s3cret")
                && !error.contains("k3y"),
            "{error}"
        );
    }

    #[test]
    fn devnet_is_accepted_by_its_genesis_hash() {
        assert_eq!(
            check_cluster_for_build(DEVNET, DEVNET_GENESIS, false, false),
            Ok(ClusterKind::Devnet)
        );
        let testnet = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";
        assert!(check_cluster_for_build(DEVNET, testnet, false, false)
            .unwrap_err()
            .contains(testnet));
    }

    #[test]
    fn the_mainnet_build_writes_through_this_guard_only_to_a_rehearsal() {
        let refused = check_cluster_for_build(DEVNET, DEVNET_GENESIS, false, true).unwrap_err();
        assert!(refused.contains("register-mainnet-majors"), "{refused}");
        assert_eq!(
            check_cluster_for_build(LOCAL, DEVNET_GENESIS, true, true),
            Ok(ClusterKind::Rehearsal)
        );
        assert!(check_cluster_for_build(LOCAL, MAINNET_GENESIS, true, true).is_err());
    }

    #[test]
    fn mainnet_is_refused_even_when_rehearsing() {
        assert!(check_cluster(LOCAL, MAINNET_GENESIS, true)
            .unwrap_err()
            .contains("never writes to mainnet"));
        assert!(check_cluster(DEVNET, MAINNET_GENESIS, false).is_err());
    }

    #[test]
    fn a_local_fork_needs_the_rehearsal_flag_and_the_flag_needs_a_local_url() {
        assert!(check_cluster(LOCAL, DEVNET_GENESIS, false)
            .unwrap_err()
            .contains("--rehearsal"));
        assert_eq!(
            check_cluster(LOCAL, DEVNET_GENESIS, true),
            Ok(ClusterKind::Rehearsal)
        );
        assert!(check_cluster(DEVNET, DEVNET_GENESIS, true)
            .unwrap_err()
            .contains("needs a local RPC"));
    }
}
