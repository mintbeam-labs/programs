//! Command line of `publish-mainnet-prices`. The URL may come from `SOLANA_RPC_URL`. A daily
//! spending cap is always required; on mainnet so is a ledger file, which keeps the cap
//! across restarts. `--hermes-url` (a stand-in Hermes) is accepted only with `--rehearsal`,
//! so on mainnet the Hermes key can only travel to Pyth's own endpoint.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::pool_cli_args::flag_values;

/// The command's name on the keeper's command line.
pub const PUBLISH_COMMAND: &str = "publish-mainnet-prices";
/// Usage text for errors.
pub const PUBLISH_USAGE: &str = "publish-mainnet-prices --url RPC --keypair FILE \
--max-spend-lamports-per-day N --spend-ledger FILE [--every-secs 15] \
[--balance-floor-lamports 10000000] [--priority-fee-micro-lamports 1000] [--demand-url URL] \
[--deployments FILE] [--once] | add --rehearsal for a local fork, where --spend-ledger is \
optional and --hermes-url URL is accepted";
/// The owner's cadence (2026-12-10): BTC/USD and ETH/USD rewritten about every 15 s, 5,760
/// publications a day; a program that needs fresher passes its own verified update.
pub const DEFAULT_EVERY_SECS: i64 = 15;
/// Below this one publication (a Hermes request, then two transactions each confirmed
/// before the next is sent) could not end before the next tick; a tick that overruns
/// makes the next ones skip, never overlap.
pub const MIN_EVERY_SECS: i64 = 5;
/// 0.01 SOL: covers the payer's own rent exemption and an encoded VAA's rent in flight.
pub const DEFAULT_BALANCE_FLOOR_LAMPORTS: u64 = 10_000_000;
/// Above every priority fee landed on the three shard accounts in 150 recent mainnet
/// slots (all 0 at the 90th percentile, 50,000 at most; read 2026-12-10). About 200
/// lamports per publication (two limits near 100,000 units) beside 10,000 in signatures.
pub const DEFAULT_PRIORITY_FEE_MICRO_LAMPORTS: u64 = 1_000;
const MAINNET_DEPLOYMENTS: &str = "deployments/mainnet.json";
const VALUE_FLAGS: [&str; 10] = [
    "--url",
    "--keypair",
    "--max-spend-lamports-per-day",
    "--spend-ledger",
    "--every-secs",
    "--balance-floor-lamports",
    "--priority-fee-micro-lamports",
    "--demand-url",
    "--deployments",
    "--hermes-url",
];
const SWITCHES: [&str; 2] = ["--rehearsal", "--once"];

/// What `publish-mainnet-prices` was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishArgs {
    pub url: String,
    pub keypair: PathBuf,
    pub max_spend_lamports_per_day: u64,
    /// `None` only in a rehearsal: the cap then lives in memory.
    pub spend_ledger: Option<PathBuf>,
    pub every_secs: i64,
    pub balance_floor_lamports: u64,
    pub priority_fee_micro_lamports: u64,
    pub demand_url: Option<String>,
    /// Whose publisher and upgrade authority the hot key must not be.
    pub deployments: PathBuf,
    /// A stand-in Hermes; rehearsal only, and sent no key.
    pub hermes_url: Option<String>,
    pub rehearsal: bool,
    pub once: bool,
}

/// `None` when `args` is another command; `env_url` stands in for a missing `--url`.
///
/// Example: `parse_publish_args(&args, std::env::var(RPC_URL_VAR).ok())?`.
pub fn parse_publish_args(
    args: &[String],
    env_url: Option<String>,
) -> Result<Option<PublishArgs>, String> {
    match args.split_first() {
        Some((command, rest)) if command == PUBLISH_COMMAND => {
            publish_args(rest, env_url).map(Some)
        }
        _ => Ok(None),
    }
}

fn publish_args(rest: &[String], env_url: Option<String>) -> Result<PublishArgs, String> {
    let switch = |name: &str| rest.iter().any(|flag| flag == name);
    let values = flag_values(&without_switches(rest), &VALUE_FLAGS, PUBLISH_USAGE)?;
    let rehearsal = switch("--rehearsal");
    Ok(PublishArgs {
        url: rpc_url(&values, env_url)?,
        keypair: PathBuf::from(required(&values, "--keypair")?),
        max_spend_lamports_per_day: number(&values, "--max-spend-lamports-per-day", None)?,
        spend_ledger: spend_ledger(&values, rehearsal)?,
        every_secs: every_secs(&values)?,
        balance_floor_lamports: balance_floor(&values)?,
        priority_fee_micro_lamports: priority_fee_flag(&values)?,
        demand_url: values.get("--demand-url").cloned(),
        deployments: deployments_path(&values),
        hermes_url: hermes_url(&values, rehearsal)?,
        rehearsal,
        once: switch("--once"),
    })
}

fn without_switches(rest: &[String]) -> Vec<String> {
    let is_switch = |flag: &&String| SWITCHES.contains(&flag.as_str());
    rest.iter()
        .filter(|flag| !is_switch(flag))
        .cloned()
        .collect()
}

fn balance_floor(values: &BTreeMap<String, String>) -> Result<u64, String> {
    let default = Some(DEFAULT_BALANCE_FLOOR_LAMPORTS);
    number(values, "--balance-floor-lamports", default)
}

/// `--priority-fee-micro-lamports`, by default 1,000; `register-mainnet-majors` takes the same.
///
/// Example: `let micro_lamports_per_unit = priority_fee_flag(&values)?;`
pub fn priority_fee_flag(values: &BTreeMap<String, String>) -> Result<u64, String> {
    let Some(text) = values.get("--priority-fee-micro-lamports") else {
        return Ok(DEFAULT_PRIORITY_FEE_MICRO_LAMPORTS);
    };
    text.parse::<u64>().map_err(|_| {
        format!(
            "--priority-fee-micro-lamports got '{text}', expected micro-lamports per compute unit"
        )
    })
}

fn deployments_path(values: &BTreeMap<String, String>) -> PathBuf {
    let given = values.get("--deployments").map(String::as_str);
    PathBuf::from(given.unwrap_or(MAINNET_DEPLOYMENTS))
}

fn rpc_url(values: &BTreeMap<String, String>, env_url: Option<String>) -> Result<String, String> {
    let from_env = env_url.filter(|url| !url.is_empty());
    values
        .get("--url")
        .cloned()
        .or(from_env)
        .ok_or_else(|| format!("missing --url (or SOLANA_RPC_URL); {PUBLISH_USAGE}"))
}

fn spend_ledger(
    values: &BTreeMap<String, String>,
    rehearsal: bool,
) -> Result<Option<PathBuf>, String> {
    match (values.get("--spend-ledger"), rehearsal) {
        (Some(path), _) => Ok(Some(PathBuf::from(path))),
        (None, true) => Ok(None),
        (None, false) => Err(format!(
            "--spend-ledger is required on mainnet, expected a file that keeps the daily cap across restarts; {PUBLISH_USAGE}"
        )),
    }
}

fn every_secs(values: &BTreeMap<String, String>) -> Result<i64, String> {
    let secs = number(values, "--every-secs", Some(DEFAULT_EVERY_SECS as u64))?;
    match i64::try_from(secs) {
        Ok(secs) if secs >= MIN_EVERY_SECS => Ok(secs),
        _ => Err(format!(
            "--every-secs got {secs}, expected at least {MIN_EVERY_SECS}"
        )),
    }
}

fn hermes_url(
    values: &BTreeMap<String, String>,
    rehearsal: bool,
) -> Result<Option<String>, String> {
    match (values.get("--hermes-url"), rehearsal) {
        (Some(_), false) => Err(format!(
            "--hermes-url needs --rehearsal, expected Pyth's own Hermes on mainnet; {PUBLISH_USAGE}"
        )),
        (url, _) => Ok(url.cloned()),
    }
}

/// The whole number given for `flag`, else `default`; no default means required.
fn number(
    values: &BTreeMap<String, String>,
    flag: &str,
    default: Option<u64>,
) -> Result<u64, String> {
    let Some(text) = values.get(flag) else {
        return default.ok_or_else(|| format!("missing {flag}; {PUBLISH_USAGE}"));
    };
    text.parse::<u64>()
        .map_err(|_| format!("{flag} got '{text}', expected a whole number"))
}

fn required<'a>(values: &'a BTreeMap<String, String>, flag: &str) -> Result<&'a str, String> {
    values
        .get(flag)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {flag}; {PUBLISH_USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Result<PublishArgs, String> {
        let args: Vec<String> = text.split_whitespace().map(String::from).collect();
        parse_publish_args(&args, None).map(|found| found.expect("the publish command"))
    }

    const MAINNET: &str = "publish-mainnet-prices --url u --keypair k --max-spend-lamports-per-day 900000 --spend-ledger l";

    #[test]
    fn mainnet_needs_a_cap_and_a_ledger_and_takes_the_defaults() {
        let ok = parsed(MAINNET).unwrap();
        assert_eq!(
            (
                ok.every_secs,
                ok.balance_floor_lamports,
                ok.priority_fee_micro_lamports
            ),
            (15, 10_000_000, 1_000)
        );
        assert_eq!(
            (ok.max_spend_lamports_per_day, ok.deployments.clone()),
            (900_000, PathBuf::from("deployments/mainnet.json"))
        );
        assert!(!ok.rehearsal && !ok.once && ok.demand_url.is_none());
        let no_cap =
            parsed("publish-mainnet-prices --url u --keypair k --spend-ledger l").unwrap_err();
        assert!(
            no_cap.contains("missing --max-spend-lamports-per-day"),
            "{no_cap}"
        );
        let no_ledger =
            parsed("publish-mainnet-prices --url u --keypair k --max-spend-lamports-per-day 1")
                .unwrap_err();
        assert!(
            no_ledger.contains("--spend-ledger is required"),
            "{no_ledger}"
        );
    }

    #[test]
    fn a_stand_in_hermes_is_for_rehearsals_only() {
        let refused = parsed(&format!("{MAINNET} --hermes-url http://127.0.0.1:1")).unwrap_err();
        assert!(
            refused.contains("--hermes-url needs --rehearsal"),
            "{refused}"
        );
        let text = "publish-mainnet-prices --rehearsal --url u --keypair k --max-spend-lamports-per-day 1 --hermes-url h --once";
        let rehearsal = parsed(text).unwrap();
        assert_eq!(
            (
                rehearsal.hermes_url.as_deref(),
                rehearsal.spend_ledger.clone()
            ),
            (Some("h"), None)
        );
        assert!(rehearsal.once);
    }

    #[test]
    fn numbers_are_checked_and_named() {
        let fast = parsed(&format!("{MAINNET} --every-secs 2")).unwrap_err();
        assert!(
            fast.contains("--every-secs got 2, expected at least 5"),
            "{fast}"
        );
        let typo = parsed(&format!("{MAINNET} --priority-fee-micro-lamports 1e3")).unwrap_err();
        assert!(typo.contains("'1e3'"), "{typo}");
        let demand = parsed(&format!("{MAINNET} --demand-url https://app/demand")).unwrap();
        assert_eq!(demand.demand_url.as_deref(), Some("https://app/demand"));
    }

    #[test]
    fn other_commands_are_left_alone() {
        let args = vec!["run".to_string()];
        assert_eq!(parse_publish_args(&args, None), Ok(None));
    }
}
