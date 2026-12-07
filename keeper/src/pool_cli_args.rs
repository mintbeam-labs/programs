//! Read-only discovery/build commands need no keypair and cannot send transactions.
use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::{asset_binding::WRAPPED_SOL, pool_source::PoolLayout};
use std::{collections::BTreeMap, str::FromStr};

pub const POOL_USAGE: &str = "find-pool|register-pool <mint> [--url RPC] [--paired MINT] [--pool LAYOUT:ADDRESS] [--major-price ADDRESS]; register-pool additionally requires --authority KEY --major-feed KEY --symbol SYMBOL --floor UNITS (builds unsigned transaction only)";
const POOL_FLAGS: [&str; 8] = [
    "--url",
    "--paired",
    "--pool",
    "--major-price",
    "--authority",
    "--major-feed",
    "--symbol",
    "--floor",
];

#[derive(Debug)]
pub struct PoolCliArgs {
    pub register: bool,
    pub token: Pubkey,
    pub paired: Pubkey,
    pub url: String,
    pub extra: Vec<(PoolLayout, Pubkey)>,
    pub values: BTreeMap<String, String>,
}

/// Parse the independent DEX command surface. Example: `parse_pool_args(&args)?`.
pub fn parse_pool_args(args: &[String]) -> Result<PoolCliArgs, String> {
    let register: bool = match args.first().map(String::as_str) {
        Some("find-pool") => false,
        Some("register-pool") => true,
        other => return Err(format!("command={other:?}, expected {POOL_USAGE}")),
    };
    let token = parse_key(args.get(1).ok_or(POOL_USAGE)?)?;
    let values: BTreeMap<String, String> = flag_values(&args[2..], &POOL_FLAGS, POOL_USAGE)?;
    finish_pool_args(register, token, values)
}

fn finish_pool_args(
    register: bool,
    token: Pubkey,
    values: BTreeMap<String, String>,
) -> Result<PoolCliArgs, String> {
    let paired: Pubkey = paired_option(&values)?;
    let extra = pool_option(&values)?;
    let url = values
        .get("--url")
        .cloned()
        .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".into());
    Ok(PoolCliArgs {
        register,
        token,
        paired,
        url,
        extra,
        values,
    })
}

/// The `--pool LAYOUT:ADDRESS` hint, if given. Example: `pool_option(&values)?`.
pub fn pool_option(values: &BTreeMap<String, String>) -> Result<Vec<(PoolLayout, Pubkey)>, String> {
    let candidate = values.get("--pool").map(|s| parse_pool(s)).transpose()?;
    Ok(candidate.into_iter().collect())
}

/// `--paired`, wrapped SOL by default. Example: `paired_option(&values)? == WRAPPED_SOL`.
pub fn paired_option(values: &BTreeMap<String, String>) -> Result<Pubkey, String> {
    let paired = values
        .get("--paired")
        .map(|s| parse_key(s))
        .transpose()?
        .unwrap_or(WRAPPED_SOL);
    Ok(paired)
}

/// `--flag value` pairs, each flag one of `allowed` and given once; errors end with `usage`.
/// Example: `flag_values(&args[2..], &POOL_FLAGS, POOL_USAGE)?.get("--url")`.
pub fn flag_values(
    args: &[String],
    allowed: &[&str],
    usage: &str,
) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for chunk in args.chunks(2) {
        let [flag, value] = chunk else {
            return Err(format!(
                "option={chunk:?}, expected flag and value; {usage}"
            ));
        };
        if !allowed.contains(&flag.as_str()) {
            return Err(format!("flag={flag}, expected {usage}"));
        }
        if values.insert(flag.clone(), value.clone()).is_some() {
            return Err(format!("duplicate {flag}, expected one value"));
        }
    }
    Ok(values)
}

/// Parse an explicit pool hint, authenticated like derived/search results.
/// Example: `parse_pool("pump-swap:ADDRESS")?`.
pub fn parse_pool(text: &str) -> Result<(PoolLayout, Pubkey), String> {
    let (layout, address) = text
        .split_once(':')
        .ok_or_else(|| format!("pool={text}, expected LAYOUT:ADDRESS"))?;
    let layout = match layout {
        "pump-curve" => PoolLayout::PumpCurve,
        "pump-swap" => PoolLayout::PumpSwap,
        "raydium-cpmm" => PoolLayout::RaydiumCpmm,
        _ => {
            return Err(format!(
                "layout={layout}, expected pump-curve, pump-swap or raydium-cpmm"
            ))
        }
    };
    Ok((layout, parse_key(address)?))
}

/// Public key parser with offending input. Example: `parse_key(address)?`.
pub fn parse_key(text: &str) -> Result<Pubkey, String> {
    Pubkey::from_str(text)
        .map_err(|error| format!("key={text}: {error}, expected base58 public key"))
}

/// Required registration field. Example: `required(&args, "--floor")?`.
pub fn required<'a>(args: &'a PoolCliArgs, flag: &str) -> Result<&'a str, String> {
    args.values
        .get(flag)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {flag}, expected {POOL_USAGE}"))
}
