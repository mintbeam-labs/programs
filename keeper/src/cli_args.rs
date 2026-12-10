//! Command line of `mintbeam-keeper`. Cluster and key are always explicit: there is
//! no default URL and no default keypair path. The URL may come from `SOLANA_RPC_URL`
//! instead of `--url`, so that a keyed RPC URL stays out of a container's arguments.

use std::path::PathBuf;

use crate::config::{parse_series_spec, SeriesSpec, DEFAULT_SERIES};
use crate::open_gate::{DEFAULT_BALANCE_FLOOR_LAMPORTS, DEFAULT_MAX_OPENS_PER_DAY};

/// What to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Setup,
    Run,
}

/// Parsed arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeeperArgs {
    pub command: Command,
    pub url: String,
    pub keypair: PathBuf,
    pub series: Vec<SeriesSpec>,
    pub rehearsal: bool,
    /// Where `setup` writes the public addresses; `run` reads its series address there
    /// (else it derives it from the keypair, as `setup` made it).
    pub deployments: Option<PathBuf>,
    pub windows_ahead: u32,
    /// First deposit per market, in collateral base units (6 decimals).
    pub seed_amount: u64,
    /// Stop `run` after this many seconds of chain time.
    pub run_secs: Option<i64>,
    /// Most rounds `run` opens in any rolling 24 hours.
    pub max_opens_per_day: u32,
    /// `run` opens only while the payer keeps at least this many lamports after the open.
    pub balance_floor_lamports: u64,
    /// When set, `run` opens rounds only while this URL says the series is wanted.
    pub demand_url: Option<String>,
}

/// Usage text for errors and `--help`.
pub const USAGE: &str = "usage: mintbeam-keeper <setup|run> --url <rpc> --keypair <file> \
[--series SYMBOL:WINDOW_SECS]... [--rehearsal] [--deployments <file>] \
[--windows-ahead N] [--seed <base units>] [--run-secs N] [--max-opens-per-day N] \
[--balance-floor-lamports N] [--demand-url <url>]";

/// Read for the RPC URL when `--url` is absent.
pub const RPC_URL_VAR: &str = "SOLANA_RPC_URL";

const DEFAULT_WINDOWS_AHEAD: u32 = 2;
/// With demand, one window ahead: demand that appears inside a window can only open the
/// next one anyway (a round opens before its start), and nothing is opened further ahead
/// than a visitor will see.
const DEMAND_WINDOWS_AHEAD: u32 = 1;
/// 100 test-collateral units: small liquidity.
const DEFAULT_SEED_AMOUNT: u64 = 100_000_000;

/// Example: `parse_args(&["run", "--url", url, "--keypair", path])?.command == Command::Run`.
pub fn parse_args(args: &[String]) -> Result<KeeperArgs, String> {
    parse_args_with_env_url(args, None)
}

/// `parse_args`, with `env_url` (the value of `SOLANA_RPC_URL`) used when `--url` is absent.
/// An empty value counts as unset; `--url` wins when both are given.
///
/// Example: `parse_args_with_env_url(&args, std::env::var(RPC_URL_VAR).ok())?.url`.
pub fn parse_args_with_env_url(
    args: &[String],
    env_url: Option<String>,
) -> Result<KeeperArgs, String> {
    let (command, rest) = args
        .split_first()
        .ok_or_else(|| format!("no command given; {USAGE}"))?;
    let command = parse_command(command)?;
    let mut parsed = Partial::default();
    let mut index = 0;
    while index < rest.len() {
        index += parsed.take(&rest[index], rest.get(index + 1))?;
    }
    parsed.url = parsed.url.or(env_url.filter(|url| !url.is_empty()));
    parsed.finish(command)
}

/// Example: `parse_command("run")? == Command::Run`.
fn parse_command(word: &str) -> Result<Command, String> {
    match word {
        "setup" => Ok(Command::Setup),
        "run" => Ok(Command::Run),
        other => Err(format!(
            "unknown command '{other}', expected setup or run; {USAGE}"
        )),
    }
}

#[derive(Default)]
struct Partial {
    url: Option<String>,
    keypair: Option<PathBuf>,
    series: Vec<SeriesSpec>,
    rehearsal: bool,
    deployments: Option<PathBuf>,
    windows_ahead: Option<u32>,
    seed_amount: Option<u64>,
    run_secs: Option<i64>,
    max_opens_per_day: Option<u32>,
    balance_floor_lamports: Option<u64>,
    demand_url: Option<String>,
}

impl Partial {
    /// Consume one flag (and its value); returns how many arguments it used.
    fn take(&mut self, flag: &str, value: Option<&String>) -> Result<usize, String> {
        if flag == "--rehearsal" {
            self.rehearsal = true;
            return Ok(1);
        }
        let value = value.ok_or_else(|| format!("flag '{flag}' needs a value; {USAGE}"))?;
        match flag {
            "--url" => self.url = Some(value.clone()),
            "--demand-url" => self.demand_url = Some(value.clone()),
            "--keypair" => self.keypair = Some(PathBuf::from(value)),
            "--series" => self.series.push(parse_series_spec(value)?),
            "--deployments" => self.deployments = Some(PathBuf::from(value)),
            "--windows-ahead" => self.windows_ahead = Some(number(flag, value)?),
            "--seed" => self.seed_amount = Some(number(flag, value)?),
            "--run-secs" => self.run_secs = Some(number(flag, value)?),
            "--max-opens-per-day" => self.max_opens_per_day = Some(number(flag, value)?),
            "--balance-floor-lamports" => self.balance_floor_lamports = Some(number(flag, value)?),
            _ => return Err(format!("unknown flag '{flag}'; {USAGE}")),
        }
        Ok(2)
    }

    fn finish(self, command: Command) -> Result<KeeperArgs, String> {
        let url = self.url.ok_or_else(|| {
            format!("--url is required (or {RPC_URL_VAR} in the environment); {USAGE}")
        })?;
        let keypair = self
            .keypair
            .ok_or_else(|| format!("--keypair is required; {USAGE}"))?;
        let series = match self.series.is_empty() {
            true => vec![parse_series_spec(DEFAULT_SERIES)?],
            false => self.series,
        };
        Ok(KeeperArgs {
            command,
            url,
            keypair,
            series,
            rehearsal: self.rehearsal,
            deployments: self.deployments,
            windows_ahead: self
                .windows_ahead
                .unwrap_or_else(|| default_windows_ahead(self.demand_url.is_some())),
            seed_amount: self.seed_amount.unwrap_or(DEFAULT_SEED_AMOUNT),
            run_secs: self.run_secs,
            max_opens_per_day: self.max_opens_per_day.unwrap_or(DEFAULT_MAX_OPENS_PER_DAY),
            balance_floor_lamports: self
                .balance_floor_lamports
                .unwrap_or(DEFAULT_BALANCE_FLOOR_LAMPORTS),
            demand_url: self.demand_url,
        })
    }
}

/// One window ahead with a demand URL, two without.
///
/// Example: `default_windows_ahead(true) == 1`.
fn default_windows_ahead(demand_mode: bool) -> u32 {
    match demand_mode {
        true => DEMAND_WINDOWS_AHEAD,
        false => DEFAULT_WINDOWS_AHEAD,
    }
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("flag '{flag}' got '{value}', expected a non-negative whole number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn defaults_are_btc_five_minutes_two_ahead() {
        let parsed = parse_args(&args("run --url http://127.0.0.1:8899 --keypair k.json")).unwrap();
        assert_eq!(parsed.command, Command::Run);
        assert_eq!(
            (parsed.series[0].asset.symbol, parsed.series[0].window_secs),
            ("BTC/USD", 300)
        );
        assert_eq!(
            (parsed.windows_ahead, parsed.seed_amount, parsed.rehearsal),
            (2, 100_000_000, false)
        );
        assert_eq!(
            (parsed.max_opens_per_day, parsed.balance_floor_lamports),
            (24, 250_000_000)
        );
    }

    #[test]
    fn demand_mode_keeps_one_window_ahead_unless_told_otherwise() {
        let text = "run --url u --keypair k --demand-url https://site.example/demand";
        let parsed = parse_args(&args(text)).unwrap();
        assert_eq!(
            parsed.demand_url.as_deref(),
            Some("https://site.example/demand")
        );
        assert_eq!(parsed.windows_ahead, 1);
        let told = parse_args(&args(&format!("{text} --windows-ahead 2"))).unwrap();
        assert_eq!(told.windows_ahead, 2);
        let without = parse_args(&args("run --url u --keypair k")).unwrap();
        assert_eq!((without.demand_url, without.windows_ahead), (None, 2));
    }

    #[test]
    fn url_and_keypair_are_required() {
        assert!(parse_args(&args("run --keypair k.json"))
            .unwrap_err()
            .contains("--url is required"));
        assert!(parse_args(&args("setup --url u"))
            .unwrap_err()
            .contains("--keypair is required"));
    }

    #[test]
    fn the_environment_url_stands_in_for_a_missing_flag_only() {
        let env_url = || Some("https://rpc.example/keyed".to_string());
        let from_env = parse_args_with_env_url(&args("run --keypair k.json"), env_url()).unwrap();
        assert_eq!(from_env.url, "https://rpc.example/keyed");
        let flag_wins =
            parse_args_with_env_url(&args("run --url u --keypair k.json"), env_url()).unwrap();
        assert_eq!(flag_wins.url, "u");
        let empty = parse_args_with_env_url(&args("run --keypair k.json"), Some(String::new()));
        assert!(empty.unwrap_err().contains("SOLANA_RPC_URL"));
    }

    #[test]
    fn parse_command_knows_setup_and_run_only() {
        assert_eq!(parse_command("setup").unwrap(), Command::Setup);
        assert_eq!(parse_command("run").unwrap(), Command::Run);
        assert!(parse_command("deploy")
            .unwrap_err()
            .contains("unknown command 'deploy'"));
    }

    #[test]
    fn bad_input_names_the_offending_value() {
        assert!(parse_args(&args("deploy"))
            .unwrap_err()
            .contains("unknown command 'deploy'"));
        let error = parse_args(&args("run --url u --keypair k --windows-ahead two")).unwrap_err();
        assert!(error.contains("'two'"), "{error}");
        assert!(parse_args(&args("run --url"))
            .unwrap_err()
            .contains("needs a value"));
    }

    #[test]
    fn every_flag_is_read() {
        let text = "setup --url u --keypair k --series ETH/USD:900 --rehearsal --deployments d.json --windows-ahead 1 --seed 5 --run-secs 60 --max-opens-per-day 3 --balance-floor-lamports 7";
        let parsed = parse_args(&args(text)).unwrap();
        assert_eq!(parsed.series[0].window_secs, 900);
        assert_eq!(parsed.deployments, Some(PathBuf::from("d.json")));
        assert_eq!(
            (
                parsed.windows_ahead,
                parsed.seed_amount,
                parsed.run_secs,
                parsed.rehearsal
            ),
            (1, 5, Some(60), true)
        );
        assert_eq!(
            (parsed.max_opens_per_day, parsed.balance_floor_lamports),
            (3, 7)
        );
    }
}
