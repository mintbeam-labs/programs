//! `mintbeam-keeper setup|run|register-mainnet-majors|publish-mainnet-prices|...`: wiring only. Every decision lives in the library and is
//! unit tested there. JSON action lines go to stdout; plain progress text to stderr.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::action_log::{ActionLog, JsonLinesLog};
use mintbeam_keeper::chain::clock::SysvarClock;
use mintbeam_keeper::chain::http_rpc::{endpoint_label, HttpSolanaRpc};
use mintbeam_keeper::chain::sender::TransactionSender;
use mintbeam_keeper::chain::{ChainClock, SolanaRpc, ThreadWaiter};
use mintbeam_keeper::cli_args::{parse_args_with_env_url, Command, KeeperArgs, RPC_URL_VAR};
use mintbeam_keeper::cluster_guard::{check_cluster, ClusterKind};
use mintbeam_keeper::config::SeriesSpec;
use mintbeam_keeper::demand_client::{DemandToken, HttpDemandClient, DEMAND_TOKEN_VAR};
use mintbeam_keeper::demand_poller::{DemandPoller, DEMAND_POLL_INTERVAL_MS};
use mintbeam_keeper::deployment_file::{
    check_deployment_genesis, deployed_series_address, deployment_json, read_deployment,
    write_deployment,
};
use mintbeam_keeper::dex_cli::{run_read_dex, run_register_dex};
use mintbeam_keeper::dex_cli_args::{parse_dex_args, DexCommand};
use mintbeam_keeper::dex_deployment::keep_dex_feeds;
use mintbeam_keeper::hermes_client::{ApiKey, HttpHermesClient, HERMES_PUBLIC_BASE};
use mintbeam_keeper::hermes_throttle::PostThrottle;
use mintbeam_keeper::keeper_session::{plan_limits, series_context, series_context_at};
use mintbeam_keeper::keypair_file::load_keypair;
use mintbeam_keeper::mainnet_guard::MajorsCluster;
use mintbeam_keeper::mainnet_majors_args::parse_majors_args;
use mintbeam_keeper::mainnet_majors_cli::run_mainnet_majors;
use mintbeam_keeper::open_control::OpenControl;
use mintbeam_keeper::open_gate::SpendingBounds;
use mintbeam_keeper::open_ledger::{opened_round_starts, OpenLedger};
use mintbeam_keeper::publish_args::{parse_publish_args, PublishArgs};
use mintbeam_keeper::publish_cli::run_publisher;
use mintbeam_keeper::publish_guard::check_publish_target;
use mintbeam_keeper::publish_tick::{TickDeps, FEEDS_DEMAND_LABEL};
use mintbeam_keeper::round_executor::RoundExecutor;
use mintbeam_keeper::round_planner::PlanLimits;
use mintbeam_keeper::round_runner::RoundRunner;
use mintbeam_keeper::round_snapshot::SnapshotReader;
use mintbeam_keeper::round_transactions::SeriesContext;
use mintbeam_keeper::setup_runner::run_setup;
use mintbeam_keeper::spend_ledger::{FileLedgerStore, LedgerStore, MemoryLedgerStore, SpendLedger};
use mintbeam_keeper::vaa_rotation::publication_vaa_addresses;
use mintbeam_keeper::wall_clock::{SystemWallClock, WallClock};
use serde_json::Value;
use solana_keypair::Keypair;
use solana_signer::Signer;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match keeper_main(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mintbeam-keeper: {error}");
            ExitCode::FAILURE
        }
    }
}

fn keeper_main(raw: &[String]) -> Result<(), String> {
    if run_majors_cli(raw)? || run_publish_cli(raw)? || run_dex_cli(raw)? || run_pool_cli(raw)? {
        return Ok(());
    }
    let args = parse_args_with_env_url(raw, std::env::var(RPC_URL_VAR).ok())?;
    let keeper = load_keypair(&args.keypair)?;
    let rpc = HttpSolanaRpc::new(&args.url);
    let genesis = rpc.genesis_hash().map_err(|e| e.to_string())?;
    let cluster = check_cluster(&args.url, &genesis, args.rehearsal)?;
    eprintln!(
        "cluster:  {} ({cluster:?}, genesis {genesis})",
        endpoint_label(&args.url)
    );
    eprintln!("keeper:   {}", keeper.pubkey());
    let log = JsonLinesLog::new(std::io::stdout());
    match args.command {
        Command::Setup => setup(&args, &rpc, &keeper, &log, cluster, &genesis),
        Command::Run => run(&args, &rpc, &keeper, &log, &genesis),
    }
}

/// `register-mainnet-majors`, the keeper's one path to mainnet (its `mainnet` build only).
/// One JSON object on stdout; plain progress on stderr.
fn run_majors_cli(raw: &[String]) -> Result<bool, String> {
    let Some(args) = parse_majors_args(raw, std::env::var(RPC_URL_VAR).ok())? else {
        return Ok(false);
    };
    let publisher = load_keypair(&args.keypair)?;
    let rpc = HttpSolanaRpc::new(&args.url);
    eprintln!("cluster:  {}", endpoint_label(&args.url));
    let output = run_mainnet_majors(&args, &rpc, &ThreadWaiter, &publisher)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&output).expect("JSON output")
    );
    Ok(true)
}

/// `publish-mainnet-prices` (the keeper's `mainnet` build only): keeps the majors' public
/// Pyth accounts fresh with a separate hot key. JSON lines on stdout; settings on stderr.
fn run_publish_cli(raw: &[String]) -> Result<bool, String> {
    let Some(args) = parse_publish_args(raw, std::env::var(RPC_URL_VAR).ok())? else {
        return Ok(false);
    };
    let hot = load_keypair(&args.keypair)?;
    let rpc = HttpSolanaRpc::new(&args.url);
    let cluster = checked_publish_target(&args, &rpc, &hot.pubkey())?;
    let hermes = publisher_hermes(&args)?;
    let store = publisher_ledger_store(args.spend_ledger.clone());
    let ledger = SpendLedger::load(store.as_ref())?;
    print_publish_settings(&args, cluster.name(), &hot.pubkey(), &ledger);
    publish_until_stopped(&args, &rpc, &hot, &hermes, &ledger)?;
    Ok(true)
}

/// The cluster `rpc` serves, once the build, the deployments file and the hot key pass.
fn checked_publish_target(
    args: &PublishArgs,
    rpc: &HttpSolanaRpc,
    hot: &Pubkey,
) -> Result<MajorsCluster, String> {
    let genesis = rpc.genesis_hash().map_err(|e| e.to_string())?;
    let deployment = publisher_deployment(args, &genesis)?;
    let mainnet_build = cfg!(feature = "mainnet");
    check_publish_target(args, &genesis, hot, mainnet_build, deployment.as_ref())
}

/// The ledger file `--spend-ledger` names, or one in memory for a rehearsal without it.
fn publisher_ledger_store(path: Option<PathBuf>) -> Box<dyn LedgerStore> {
    match path {
        Some(path) => Box::new(FileLedgerStore::new(path)),
        None => Box::new(MemoryLedgerStore::default()),
    }
}

/// Ticks until `--once` is done or a tick stops the command (the balance floor, the ledger).
fn publish_until_stopped(
    args: &PublishArgs,
    rpc: &HttpSolanaRpc,
    hot: &Keypair,
    hermes: &HttpHermesClient,
    ledger: &SpendLedger,
) -> Result<(), String> {
    let demand = args.demand_url.as_deref().map(demand_client);
    let poller = demand.as_ref().map(feeds_poller);
    let sender = TransactionSender::new(rpc, &ThreadWaiter, hot);
    let deps = TickDeps {
        rpc,
        sender: &sender,
        publisher: hot,
        hermes,
        demand: poller.as_ref(),
        ledger,
        wall: &SystemWallClock,
    };
    run_publisher(&deps, args, &ThreadWaiter, &mut |line| println!("{line}"))
}

/// The app's demand answer for the `feeds` label, polled on the system clock.
fn feeds_poller(client: &HttpDemandClient) -> DemandPoller<'_> {
    DemandPoller::new(client, &SystemWallClock, FEEDS_DEMAND_LABEL)
}

/// The deployments file, when there is one, checked to describe the RPC's cluster.
fn publisher_deployment(args: &PublishArgs, genesis: &str) -> Result<Option<Value>, String> {
    if !args.deployments.exists() {
        return Ok(None);
    }
    let content = read_deployment(&args.deployments)?;
    check_deployment_genesis(&content, genesis, &args.deployments)?;
    Ok(Some(content))
}

/// Pyth's Hermes with the key from the environment, or a rehearsal's stand-in with no key.
fn publisher_hermes(args: &PublishArgs) -> Result<HttpHermesClient, String> {
    match &args.hermes_url {
        Some(url) => Ok(HttpHermesClient::without_key(url)),
        None => Ok(HttpHermesClient::new(
            HERMES_PUBLIC_BASE,
            ApiKey::new(hermes_key()?),
        )),
    }
}

fn print_publish_settings(args: &PublishArgs, cluster: &str, hot: &Pubkey, ledger: &SpendLedger) {
    let spent = ledger.spent_in_day(SystemWallClock.unix_ms());
    let [vaa_a, vaa_b] = publication_vaa_addresses(hot);
    eprintln!("cluster:  {} ({cluster})", endpoint_label(&args.url));
    eprintln!("hot key:  {hot}");
    eprintln!("vaas:     {vaa_a} {vaa_b} (its encoded VAA addresses, in turn)");
    eprintln!(
        "bounds:   {spent} of {} lamports spent in the last 24 h ({}), balance floor {} lamports",
        args.max_spend_lamports_per_day,
        ledger_label(args),
        args.balance_floor_lamports
    );
    eprintln!(
        "ticks:    every {} s, priority fee {} micro-lamports per unit, hermes {}",
        args.every_secs,
        args.priority_fee_micro_lamports,
        args.hermes_url
            .as_deref()
            .map_or(HERMES_PUBLIC_BASE.to_string(), endpoint_label)
    );
}

/// Where the spend ledger lives, as the settings lines show it.
fn ledger_label(args: &PublishArgs) -> String {
    let path = args.spend_ledger.as_ref();
    path.map_or("in memory".to_string(), |path| path.display().to_string())
}

/// `register-dex` signs and sends; `read-dex` only simulates. One JSON object on stdout.
fn run_dex_cli(raw: &[String]) -> Result<bool, String> {
    let Some(command) = parse_dex_args(raw)? else {
        return Ok(false);
    };
    let output = match command {
        DexCommand::Register(args) => {
            let keeper = load_keypair(&args.keypair)?;
            let rpc = HttpSolanaRpc::new(&args.url);
            eprintln!("cluster:  {}", endpoint_label(&args.url));
            run_register_dex(&args, &rpc, &ThreadWaiter, &keeper)?
        }
        DexCommand::Read(args) => run_read_dex(&args, &HttpSolanaRpc::new(&args.url))?,
    };
    println!("{output}");
    Ok(true)
}

fn run_pool_cli(raw: &[String]) -> Result<bool, String> {
    if !raw
        .first()
        .is_some_and(|command| command == "find-pool" || command == "register-pool")
    {
        return Ok(false);
    }
    let args = mintbeam_keeper::pool_cli_args::parse_pool_args(raw)?;
    let rpc = HttpSolanaRpc::new(&args.url);
    let output = mintbeam_keeper::pool_cli::run_pool_command(&args, &rpc)?;
    println!("{output}");
    Ok(true)
}

fn setup(
    args: &KeeperArgs,
    rpc: &HttpSolanaRpc,
    keeper: &Keypair,
    log: &dyn ActionLog,
    cluster: ClusterKind,
    genesis: &str,
) -> Result<(), String> {
    let sender = TransactionSender::new(rpc, &ThreadWaiter, keeper);
    let targets = run_setup(rpc, &sender, keeper, &args.series, log)?;
    let name = match cluster {
        ClusterKind::Devnet => "devnet",
        ClusterKind::Rehearsal => "rehearsal",
    };
    let content = deployment_json(name, genesis, &targets);
    match setup_file(args, cluster) {
        Some(path) => write_setup_file(&path, content),
        None => Ok(eprintln!(
            "{}",
            serde_json::to_string_pretty(&content).unwrap_or_default()
        )),
    }
}

fn write_setup_file(path: &Path, content: Value) -> Result<(), String> {
    // A rerun of setup must not drop the DEX feeds `register-dex` recorded.
    let previous = read_deployment(path).ok();
    write_deployment(path, &keep_dex_feeds(content, previous.as_ref()))
        .map(|_| eprintln!("written:  {}", path.display()))
}

/// Where `setup` writes: `--deployments`, else `deployments/devnet.json` on devnet only.
fn setup_file(args: &KeeperArgs, cluster: ClusterKind) -> Option<PathBuf> {
    match (&args.deployments, cluster) {
        (Some(path), _) => Some(path.clone()),
        (None, ClusterKind::Devnet) => Some(PathBuf::from("deployments/devnet.json")),
        (None, ClusterKind::Rehearsal) => None,
    }
}

fn run(
    args: &KeeperArgs,
    rpc: &HttpSolanaRpc,
    keeper: &Keypair,
    log: &dyn ActionLog,
    genesis: &str,
) -> Result<(), String> {
    let [spec] = &args.series[..] else {
        return Err(format!("run takes one --series, got {}", args.series.len()));
    };
    let ctx = run_context(args, rpc, keeper, spec, genesis)?;
    let limits =
        plan_limits(rpc, args.windows_ahead, args.seed_amount).map_err(|e| e.to_string())?;
    let hermes = HttpHermesClient::new(HERMES_PUBLIC_BASE, ApiKey::new(hermes_key()?));
    let (sender, throttle, clock) = (
        TransactionSender::new(rpc, &ThreadWaiter, keeper),
        PostThrottle::default(),
        SysvarClock::new(rpc),
    );
    let executor = RoundExecutor {
        ctx: &ctx,
        keeper,
        rpc,
        sender: &sender,
        hermes: &hermes,
        throttle: &throttle,
        log,
        seed_amount: args.seed_amount,
    };
    let reader = SnapshotReader {
        rpc,
        keeper,
        windows_ahead: args.windows_ahead,
    };
    let now = clock.unix_now().map_err(|e| e.to_string())?;
    let stop_at = args.run_secs.map(|secs| now + secs);
    let ledger = open_ledger(rpc, keeper, &ctx, now, args.windows_ahead)?;
    let demand_client = args.demand_url.as_deref().map(demand_client);
    let poller = demand_client
        .as_ref()
        .map(|client| DemandPoller::new(client, &SystemWallClock, &ctx.label));
    let opening = OpenControl::new(
        poller.as_ref(),
        spending_bounds(args),
        ledger,
        log,
        &ctx.label,
    );
    print_run_settings(&ctx, &limits, args);
    let runner = RoundRunner {
        executor,
        reader,
        clock: &clock,
        waiter: &ThreadWaiter,
        log,
        limits,
        opening,
    };
    runner.run(stop_at);
    Ok(())
}

/// The series `run` drives: at the `--deployments` address, else derived from the keypair.
fn run_context(
    args: &KeeperArgs,
    rpc: &HttpSolanaRpc,
    keeper: &Keypair,
    spec: &SeriesSpec,
    genesis: &str,
) -> Result<SeriesContext, String> {
    match &args.deployments {
        Some(path) => series_context_at(rpc, keeper, spec, deployed_series(path, genesis, spec)?),
        None => series_context(rpc, keeper, spec),
    }
}

/// The series address `--deployments` records for `spec`, once the file's cluster is checked.
fn deployed_series(path: &Path, genesis: &str, spec: &SeriesSpec) -> Result<Pubkey, String> {
    let content = read_deployment(path)?;
    check_deployment_genesis(&content, genesis, path)?;
    deployed_series_address(&content, &spec.label())
}

fn hermes_key() -> Result<String, String> {
    std::env::var("PYTH_API_KEY")
        .map_err(|_| "PYTH_API_KEY is not set, expected the Hermes key in the environment".into())
}

/// The demand URL's client, with the bearer token from the environment if one is set.
fn demand_client(url: &str) -> HttpDemandClient {
    let token = DemandToken::from_env_value(std::env::var(DEMAND_TOKEN_VAR).ok());
    eprintln!(
        "demand:   {} every {} s, token {}",
        endpoint_label(url),
        DEMAND_POLL_INTERVAL_MS / 1_000,
        if token.is_some() { "set" } else { "not set" }
    );
    HttpDemandClient::new(url, token)
}

fn spending_bounds(args: &KeeperArgs) -> SpendingBounds {
    SpendingBounds {
        max_opens_per_day: args.max_opens_per_day,
        balance_floor_lamports: args.balance_floor_lamports,
    }
}

/// The rounds opened in the last day, read from chain so a restart keeps the daily cap.
fn open_ledger(
    rpc: &HttpSolanaRpc,
    keeper: &Keypair,
    ctx: &SeriesContext,
    now: i64,
    windows_ahead: u32,
) -> Result<OpenLedger, String> {
    let starts = opened_round_starts(rpc, keeper, &ctx.facts, now, windows_ahead)
        .map_err(|e| e.to_string())?;
    eprintln!("opened:   {} rounds in the last 24 h", starts.len());
    Ok(OpenLedger::with_starts(starts))
}

fn print_run_settings(ctx: &SeriesContext, limits: &PlanLimits, args: &KeeperArgs) {
    eprintln!(
        "series:   {} at {}, open cost bound {} lamports",
        ctx.label, ctx.facts.address, limits.open_cost
    );
    eprintln!(
        "bounds:   at most {} opens per 24 h, balance floor {} lamports, {} window(s) ahead",
        args.max_opens_per_day, args.balance_floor_lamports, args.windows_ahead
    );
}
