//! Command line of `register-dex` and `read-dex`. Cluster, key and deployments file are
//! explicit; a fork registration must name its own deployments file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::SYMBOL_LEN;

use crate::dex_register::DexFeedRequest;
use crate::instructions::feeds::symbol_bytes;
use crate::pool_addresses::push_price_address;
use crate::pool_cli_args::{flag_values, paired_option, parse_key, pool_option};

/// Usage text for errors.
pub const DEX_USAGE: &str = "register-dex <MINT> --url RPC --keypair FILE --symbol SYMBOL \
--floor UNITS [--paired MINT] [--pool LAYOUT:ADDRESS] [--major-price ADDRESS] \
[--deployments FILE] [--rehearsal] | read-dex <SYMBOL|FEED> --url RPC [--deployments FILE]";
const DEVNET_DEPLOYMENTS: &str = "deployments/devnet.json";
const REGISTER_FLAGS: [&str; 8] = [
    "--url",
    "--keypair",
    "--symbol",
    "--floor",
    "--paired",
    "--pool",
    "--major-price",
    "--deployments",
];
const READ_FLAGS: [&str; 2] = ["--url", "--deployments"];

/// `register-dex`: sign with `keypair`, send, record in `deployments`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DexRegisterArgs {
    pub url: String,
    pub keypair: PathBuf,
    pub deployments: PathBuf,
    pub rehearsal: bool,
    pub request: DexFeedRequest,
}

/// `read-dex`: simulate the read of one entry of `deployments`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DexReadArgs {
    pub url: String,
    pub deployments: PathBuf,
    /// Symbol or feed address of a `dex_feeds` entry.
    pub feed: String,
}

/// A parsed DEX command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DexCommand {
    Register(DexRegisterArgs),
    Read(DexReadArgs),
}

/// `None` when `args` is another command. Example: `parse_dex_args(&args)?`.
pub fn parse_dex_args(args: &[String]) -> Result<Option<DexCommand>, String> {
    let Some((command, rest)) = args.split_first() else {
        return Ok(None);
    };
    match command.as_str() {
        "register-dex" => register_args(rest).map(|a| Some(DexCommand::Register(a))),
        "read-dex" => read_args(rest).map(|a| Some(DexCommand::Read(a))),
        _ => Ok(None),
    }
}

fn register_args(rest: &[String]) -> Result<DexRegisterArgs, String> {
    let (mint, flags) = rest
        .split_first()
        .ok_or_else(|| format!("register-dex needs a token mint; {DEX_USAGE}"))?;
    let rehearsal = flags.iter().any(|flag| flag == "--rehearsal");
    let plain: Vec<String> = flags
        .iter()
        .filter(|f| *f != "--rehearsal")
        .cloned()
        .collect();
    let values = flag_values(&plain, &REGISTER_FLAGS, DEX_USAGE)?;
    Ok(DexRegisterArgs {
        url: required(&values, "--url")?.to_string(),
        keypair: PathBuf::from(required(&values, "--keypair")?),
        deployments: register_deployments(&values, rehearsal)?,
        rehearsal,
        request: dex_request(parse_key(mint)?, &values)?,
    })
}

fn read_args(rest: &[String]) -> Result<DexReadArgs, String> {
    let (feed, flags) = rest
        .split_first()
        .ok_or_else(|| format!("read-dex needs a symbol or feed address; {DEX_USAGE}"))?;
    let values = flag_values(flags, &READ_FLAGS, DEX_USAGE)?;
    let deployments = values
        .get("--deployments")
        .map_or(DEVNET_DEPLOYMENTS, String::as_str);
    Ok(DexReadArgs {
        url: required(&values, "--url")?.to_string(),
        deployments: PathBuf::from(deployments),
        feed: feed.clone(),
    })
}

fn register_deployments(
    values: &BTreeMap<String, String>,
    rehearsal: bool,
) -> Result<PathBuf, String> {
    match (values.get("--deployments"), rehearsal) {
        (Some(path), _) => Ok(PathBuf::from(path)),
        (None, false) => Ok(PathBuf::from(DEVNET_DEPLOYMENTS)),
        (None, true) => Err(format!(
            "--rehearsal needs --deployments FILE, expected a fork's own file, not {DEVNET_DEPLOYMENTS}"
        )),
    }
}

fn dex_request(token: Pubkey, values: &BTreeMap<String, String>) -> Result<DexFeedRequest, String> {
    let paired = paired_option(values)?;
    let text = required(values, "--symbol")?;
    let symbol = symbol_bytes(text)
        .ok_or_else(|| format!("symbol={text}, expected at most {SYMBOL_LEN} bytes"))?;
    let major_price = match values.get("--major-price") {
        Some(address) => parse_key(address)?,
        None => push_price_address(&paired)?,
    };
    Ok(DexFeedRequest {
        token,
        paired,
        extra_pools: pool_option(values)?,
        symbol,
        floor: positive(required(values, "--floor")?)?,
        major_price,
    })
}

fn positive(text: &str) -> Result<u64, String> {
    match text.parse::<u64>() {
        Ok(value) if value > 0 => Ok(value),
        _ => Err(format!(
            "floor={text}, expected a whole number of base units > 0"
        )),
    }
}

fn required<'a>(values: &'a BTreeMap<String, String>, flag: &str) -> Result<&'a str, String> {
    values
        .get(flag)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {flag}; {DEX_USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mintbeam_feeds::asset_binding::WRAPPED_SOL;

    const MINT: &str = "J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump";

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn other_commands_are_not_dex_commands() {
        assert_eq!(parse_dex_args(&args("run --url u")), Ok(None));
        assert_eq!(parse_dex_args(&[]), Ok(None));
    }

    #[test]
    fn register_defaults_to_wrapped_sol_and_the_public_sol_account() {
        let text =
            format!("register-dex {MINT} --url u --keypair k.json --symbol LUCY/USD --floor 5");
        let Some(DexCommand::Register(parsed)) = parse_dex_args(&args(&text)).unwrap() else {
            panic!("expected register-dex");
        };
        assert_eq!(
            (parsed.request.paired, parsed.request.floor),
            (WRAPPED_SOL, 5)
        );
        assert_eq!(
            parsed.request.major_price,
            push_price_address(&WRAPPED_SOL).unwrap()
        );
        assert_eq!(parsed.deployments, PathBuf::from(DEVNET_DEPLOYMENTS));
        assert!(!parsed.rehearsal);
    }

    #[test]
    fn a_fork_registration_must_name_its_file() {
        let base =
            format!("register-dex {MINT} --url u --keypair k --symbol S --floor 5 --rehearsal");
        assert!(parse_dex_args(&args(&base))
            .unwrap_err()
            .contains("--rehearsal needs --deployments"));
        let named = format!("{base} --deployments deployments/rehearsal.json");
        let Some(DexCommand::Register(parsed)) = parse_dex_args(&args(&named)).unwrap() else {
            panic!("expected register-dex");
        };
        assert!(parsed.rehearsal);
    }

    #[test]
    fn bad_values_name_the_offending_input() {
        let zero = format!("register-dex {MINT} --url u --keypair k --symbol S --floor 0");
        assert!(parse_dex_args(&args(&zero))
            .unwrap_err()
            .contains("floor=0"));
        let long =
            format!("register-dex {MINT} --url u --keypair k --symbol ABCDEFGHIJKLMNOPQ --floor 1");
        assert!(parse_dex_args(&args(&long))
            .unwrap_err()
            .contains("ABCDEFGHIJKLMNOPQ"));
        let no_key = "register-dex {MINT} --url u --symbol S --floor 1".replace("{MINT}", MINT);
        assert!(parse_dex_args(&args(&no_key))
            .unwrap_err()
            .contains("--keypair"));
    }

    #[test]
    fn read_takes_a_name_and_defaults_to_the_devnet_file() {
        let Some(DexCommand::Read(parsed)) =
            parse_dex_args(&args("read-dex LUCY/USD --url u")).unwrap()
        else {
            panic!("expected read-dex");
        };
        assert_eq!(
            (parsed.feed.as_str(), parsed.url.as_str()),
            ("LUCY/USD", "u")
        );
        assert_eq!(parsed.deployments, PathBuf::from(DEVNET_DEPLOYMENTS));
        assert!(parse_dex_args(&args("read-dex LUCY/USD --url u --keypair k")).is_err());
    }
}
