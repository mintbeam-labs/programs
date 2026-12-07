//! `mintbeam-keeper setup|run`: wiring only. Every decision lives in the library and is
//! unit tested there. JSON action lines go to stdout; plain progress text to stderr.

use std::path::Path;
use std::process::ExitCode;

use mintbeam_keeper::action_log::{ActionLog, JsonLinesLog};
use mintbeam_keeper::chain::clock::SysvarClock;
use mintbeam_keeper::chain::http_rpc::{endpoint_label, HttpSolanaRpc};
use mintbeam_keeper::chain::sender::TransactionSender;
use mintbeam_keeper::chain::{ChainClock, SolanaRpc, ThreadWaiter};
use mintbeam_keeper::cli_args::{parse_args, Command, KeeperArgs};
use mintbeam_keeper::cluster_guard::{check_cluster, ClusterKind};
use mintbeam_keeper::deployment_file::{deployment_json, write_deployment};
use mintbeam_keeper::hermes_client::{ApiKey, HttpHermesClient, HERMES_PUBLIC_BASE};
use mintbeam_keeper::hermes_throttle::PostThrottle;
use mintbeam_keeper::keeper_session::{plan_limits, series_context};
use mintbeam_keeper::keypair_file::load_keypair;
use mintbeam_keeper::round_executor::RoundExecutor;
use mintbeam_keeper::round_runner::RoundRunner;
use mintbeam_keeper::round_snapshot::SnapshotReader;
use mintbeam_keeper::setup_runner::run_setup;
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
    if run_pool_cli(raw)? {
        return Ok(());
    }
    let args = parse_args(raw)?;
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
        Command::Run => run(&args, &rpc, &keeper, &log),
    }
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
    let name = if cluster == ClusterKind::Devnet {
        "devnet"
    } else {
        "rehearsal"
    };
    let content = deployment_json(name, genesis, &targets);
    match &args.deployments {
        Some(path) => {
            write_deployment(path, &content).map(|_| eprintln!("written:  {}", path.display()))
        }
        None if cluster == ClusterKind::Devnet => {
            write_deployment(Path::new("deployments/devnet.json"), &content)
        }
        None => {
            let text = serde_json::to_string_pretty(&content).unwrap_or_default();
            eprintln!("{text}");
            Ok(())
        }
    }
}

fn run(
    args: &KeeperArgs,
    rpc: &HttpSolanaRpc,
    keeper: &Keypair,
    log: &dyn ActionLog,
) -> Result<(), String> {
    let [spec] = &args.series[..] else {
        return Err(format!("run takes one --series, got {}", args.series.len()));
    };
    let ctx = series_context(rpc, keeper, spec)?;
    let limits =
        plan_limits(rpc, args.windows_ahead, args.seed_amount).map_err(|e| e.to_string())?;
    let key = std::env::var("PYTH_API_KEY").map_err(|_| {
        "PYTH_API_KEY is not set, expected the Hermes key in the environment".to_string()
    })?;
    let hermes = HttpHermesClient::new(HERMES_PUBLIC_BASE, ApiKey::new(key));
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
    let stop_at = match args.run_secs {
        Some(secs) => Some(clock.unix_now().map_err(|e| e.to_string())? + secs),
        None => None,
    };
    eprintln!(
        "series:   {} at {}, open cost bound {} lamports",
        ctx.label, ctx.facts.address, limits.open_cost
    );
    let runner = RoundRunner {
        executor,
        reader,
        clock: &clock,
        waiter: &ThreadWaiter,
        log,
        limits,
    };
    runner.run(stop_at);
    Ok(())
}
