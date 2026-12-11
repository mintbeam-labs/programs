//! Command line of `register-mainnet-majors`. The URL may come from `SOLANA_RPC_URL`, so a
//! keyed URL stays out of the shell history. On mainnet a spending ceiling is required; a
//! rehearsal must name its own deployments file, so it never rewrites the real one.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::pool_cli_args::flag_values;
use crate::publish_args::DEFAULT_PRIORITY_FEE_MICRO_LAMPORTS;

/// The command's name on the keeper's command line.
pub const MAJORS_COMMAND: &str = "register-mainnet-majors";
/// Usage text for errors.
pub const MAJORS_USAGE: &str = "register-mainnet-majors --url RPC --keypair FILE \
--max-spend-lamports N [--deployments FILE] [--priority-fee-micro-lamports 1000] [--dry-run] | \
--rehearsal --url http://127.0.0.1:PORT --keypair FILE --deployments FILE \
[--max-spend-lamports N] [--priority-fee-micro-lamports 1000] [--dry-run]";
const MAINNET_DEPLOYMENTS: &str = "deployments/mainnet.json";
const VALUE_FLAGS: [&str; 5] = [
    "--url",
    "--keypair",
    "--deployments",
    "--max-spend-lamports",
    "--priority-fee-micro-lamports",
];
const SWITCHES: [&str; 2] = ["--dry-run", "--rehearsal"];

/// What `register-mainnet-majors` was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MajorsArgs {
    pub url: String,
    pub keypair: PathBuf,
    pub deployments: PathBuf,
    pub dry_run: bool,
    pub rehearsal: bool,
    /// Lamports the publisher may spend in this run; required outside a rehearsal.
    pub max_spend_lamports: Option<u64>,
    /// Priority fee per compute unit, as `publish-mainnet-prices` takes it.
    pub priority_fee_micro_lamports: u64,
}

/// `None` when `args` is another command; `env_url` stands in for a missing `--url`.
///
/// Example: `parse_majors_args(&args, std::env::var(RPC_URL_VAR).ok())?`.
pub fn parse_majors_args(
    args: &[String],
    env_url: Option<String>,
) -> Result<Option<MajorsArgs>, String> {
    match args.split_first() {
        Some((command, rest)) if command == MAJORS_COMMAND => majors_args(rest, env_url).map(Some),
        _ => Ok(None),
    }
}

fn majors_args(rest: &[String], env_url: Option<String>) -> Result<MajorsArgs, String> {
    let switch = |name: &str| rest.iter().any(|flag| flag == name);
    let plain: Vec<String> = rest
        .iter()
        .filter(|flag| !SWITCHES.contains(&flag.as_str()))
        .cloned()
        .collect();
    let values = flag_values(&plain, &VALUE_FLAGS, MAJORS_USAGE)?;
    let rehearsal = switch("--rehearsal");
    Ok(MajorsArgs {
        url: rpc_url(&values, env_url)?,
        keypair: PathBuf::from(required(&values, "--keypair")?),
        deployments: deployments(&values, rehearsal)?,
        dry_run: switch("--dry-run"),
        rehearsal,
        max_spend_lamports: max_spend(&values, rehearsal)?,
        priority_fee_micro_lamports: priority_fee(&values)?,
    })
}

fn rpc_url(values: &BTreeMap<String, String>, env_url: Option<String>) -> Result<String, String> {
    let from_env = env_url.filter(|url| !url.is_empty());
    values
        .get("--url")
        .cloned()
        .or(from_env)
        .ok_or_else(|| format!("missing --url (or SOLANA_RPC_URL); {MAJORS_USAGE}"))
}

fn deployments(values: &BTreeMap<String, String>, rehearsal: bool) -> Result<PathBuf, String> {
    match (values.get("--deployments"), rehearsal) {
        (Some(path), _) => Ok(PathBuf::from(path)),
        (None, false) => Ok(PathBuf::from(MAINNET_DEPLOYMENTS)),
        (None, true) => Err(format!(
            "--rehearsal needs --deployments FILE, expected a fork's own file, not {MAINNET_DEPLOYMENTS}"
        )),
    }
}

fn max_spend(values: &BTreeMap<String, String>, rehearsal: bool) -> Result<Option<u64>, String> {
    let Some(text) = values.get("--max-spend-lamports") else {
        return match rehearsal {
            true => Ok(None),
            false => Err(format!(
                "--max-spend-lamports is required on mainnet, expected the most this run may spend; {MAJORS_USAGE}"
            )),
        };
    };
    text.parse::<u64>()
        .map(Some)
        .map_err(|_| format!("--max-spend-lamports got '{text}', expected a whole number"))
}

/// `--priority-fee-micro-lamports`, by default the publisher's.
fn priority_fee(values: &BTreeMap<String, String>) -> Result<u64, String> {
    let Some(text) = values.get("--priority-fee-micro-lamports") else {
        return Ok(DEFAULT_PRIORITY_FEE_MICRO_LAMPORTS);
    };
    text.parse::<u64>().map_err(|_| {
        format!(
            "--priority-fee-micro-lamports got '{text}', expected micro-lamports per compute unit"
        )
    })
}

fn required<'a>(values: &'a BTreeMap<String, String>, flag: &str) -> Result<&'a str, String> {
    values
        .get(flag)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {flag}; {MAJORS_USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    fn parsed(text: &str) -> Result<MajorsArgs, String> {
        parse_majors_args(&args(text), None).map(|found| found.expect("the majors command"))
    }

    #[test]
    fn mainnet_defaults_to_its_deployments_file_and_needs_a_ceiling() {
        let ok =
            parsed("register-mainnet-majors --url u --keypair k.json --max-spend-lamports 9000")
                .unwrap();
        assert_eq!(ok.deployments, PathBuf::from("deployments/mainnet.json"));
        assert_eq!(ok.max_spend_lamports, Some(9_000));
        assert!(!ok.dry_run && !ok.rehearsal);
        let unbounded = parsed("register-mainnet-majors --url u --keypair k.json").unwrap_err();
        assert!(unbounded.contains("required on mainnet"), "{unbounded}");
        let typo = parsed("register-mainnet-majors --url u --keypair k --max-spend-lamports 1e9");
        assert!(typo.unwrap_err().contains("'1e9'"));
    }

    #[test]
    fn a_rehearsal_names_its_own_file_and_may_skip_the_ceiling() {
        let own = "register-mainnet-majors --rehearsal --url u --keypair k --deployments f.json --dry-run";
        let rehearsal = parsed(own).unwrap();
        assert!(rehearsal.rehearsal && rehearsal.dry_run);
        assert_eq!(rehearsal.max_spend_lamports, None);
        let shared = parsed("register-mainnet-majors --rehearsal --url u --keypair k").unwrap_err();
        assert!(shared.contains("needs --deployments"), "{shared}");
    }

    #[test]
    fn the_priority_fee_defaults_to_the_publishers() {
        let base = "register-mainnet-majors --url u --keypair k --max-spend-lamports 9";
        assert_eq!(parsed(base).unwrap().priority_fee_micro_lamports, 1_000);
        let set = parsed(&format!("{base} --priority-fee-micro-lamports 0")).unwrap();
        assert_eq!(set.priority_fee_micro_lamports, 0);
        let typo = parsed(&format!("{base} --priority-fee-micro-lamports 1k")).unwrap_err();
        assert!(typo.contains("'1k'"), "{typo}");
    }

    #[test]
    fn the_url_may_come_from_the_environment_and_other_commands_pass_through() {
        let text = args("register-mainnet-majors --keypair k --max-spend-lamports 1");
        let from_env = parse_majors_args(&text, Some("https://rpc.example.com".into()));
        assert_eq!(from_env.unwrap().unwrap().url, "https://rpc.example.com");
        assert!(parse_majors_args(&text, Some(String::new())).is_err());
        assert_eq!(parse_majors_args(&args("setup --url u"), None), Ok(None));
    }
}
