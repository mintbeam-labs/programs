//! Local-only on-demand demonstration. Run after deploying the release feeds build:
//! cargo run -p mintbeam_keeper --example dex_fork -- http://127.0.0.1:19899 tests/fixtures/keys/local-test-payer.json
use anchor_lang::{prelude::Pubkey, AnchorDeserialize};
use mintbeam_feeds::{
    asset_binding::*, instructions::DexRegistration, pool_source::PoolLayout, ObservedPrice,
    PriceSource, PriceSourceKind,
};
use mintbeam_keeper::{
    chain::{
        clock::SysvarClock, http_rpc::HttpSolanaRpc, sender::TransactionSender, ChainClock,
        SolanaRpc, ThreadWaiter,
    },
    cluster_guard::check_cluster,
    config::FEED_LIMITS,
    instructions::{dex_feeds::*, feeds::*},
    keypair_file::load_keypair,
    pool_addresses::push_price_address,
    pool_output::{major_quote, pool_json, price_json},
    pool_snapshot::{fetch_pool, FoundPool},
};
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match demonstrate(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn demonstrate(args: &[String]) -> Result<(), String> {
    let [url, path] = args else {
        return Err("expected LOCAL_URL THROWAWAY_KEYPAIR".into());
    };
    ensure_loopback(url)?;
    let rpc = HttpSolanaRpc::new(url);
    check_cluster(url, &rpc.genesis_hash().map_err(|e| e.to_string())?, true)?;
    let payer = load_keypair(Path::new(path))?;
    let sender = TransactionSender::new(&rpc, &ThreadWaiter, &payer);
    let major: Pubkey = register_major(&rpc, &sender, &payer)?;
    for (layout, mint, pool, label) in examples() {
        demonstrate_pool(&rpc, &sender, &payer, major, (layout, mint, pool, label))?;
    }
    Ok(())
}

fn ensure_loopback(url: &str) -> Result<(), String> {
    let port = url
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| url.strip_prefix("http://localhost:"));
    if port.and_then(|text| text.parse::<u16>().ok()).is_some() {
        return Ok(());
    }
    Err(format!(
        "endpoint={url}, expected http://127.0.0.1:PORT or http://localhost:PORT"
    ))
}

fn register_major(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    payer: &Keypair,
) -> Result<Pubkey, String> {
    let symbol = symbol_bytes("SOL/USD").unwrap();
    let feed: Pubkey = feed_address(&payer.pubkey(), &symbol);
    if rpc.accounts(&[feed]).map_err(|e| e.to_string())?[0].is_some() {
        return Ok(feed);
    }
    let source = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id: SOL_USD,
    };
    let ix = register_feed_ix(&payer.pubkey(), symbol, source, FEED_LIMITS);
    sender.send(&[ix], &[], &[]).map_err(|e| e.to_string())?;
    Ok(feed)
}

fn examples() -> [(PoolLayout, Pubkey, Pubkey, &'static str); 2] {
    use anchor_lang::prelude::pubkey;
    [
        (
            PoolLayout::PumpCurve,
            pubkey!("2GqU5XmeXxkkAUWNFYGJSsj9vWup3bybVmRCNz13pump"),
            pubkey!("7LYsx9MobffdYMpL4gviezXeAhxHJ49S6Fjn7qtq9NWs"),
            "CURVE/USD",
        ),
        (
            PoolLayout::PumpSwap,
            pubkey!("J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump"),
            pubkey!("9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV"),
            "LUCY/USD",
        ),
    ]
}

fn demonstrate_pool(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    payer: &Keypair,
    major: Pubkey,
    spec: (PoolLayout, Pubkey, Pubkey, &str),
) -> Result<(), String> {
    let (layout, mint, address, label) = spec;
    let pool: FoundPool =
        fetch_pool(rpc, layout, &address, &mint, &WRAPPED_SOL)?.ok_or("pool missing on fork")?;
    let params = demo_params(layout, label);
    let feed: Pubkey = feed_address(&payer.pubkey(), &params.symbol);
    let accounts = demo_accounts(&pool, major);
    ensure_demo_feed(rpc, sender, &feed, &accounts, params)?;
    print_read(rpc, sender, &feed, &accounts, &pool)
}

fn demo_accounts(pool: &FoundPool, major: Pubkey) -> DexAccounts {
    DexAccounts {
        pool: pool.pool,
        token: pool.token,
        paired: WRAPPED_SOL,
        major,
        vaults: pool.vaults.clone(),
    }
}

fn demo_params(layout: PoolLayout, label: &str) -> DexRegistration {
    DexRegistration {
        symbol: symbol_bytes(label).unwrap(),
        layout,
        limits: FEED_LIMITS,
        min_paired_reserve: 1_000_000_000,
    }
}

fn ensure_demo_feed(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    feed: &Pubkey,
    accounts: &DexAccounts,
    params: DexRegistration,
) -> Result<(), String> {
    if rpc.accounts(&[*feed]).map_err(|e| e.to_string())?[0].is_none() {
        let ix = register_dex_ix(&sender.payer(), accounts, params);
        sender.send(&[ix], &[], &[]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn print_read(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    feed: &Pubkey,
    accounts: &DexAccounts,
    pool: &FoundPool,
) -> Result<(), String> {
    let update: Pubkey = push_price_address(&WRAPPED_SOL)?;
    let now: i64 = SysvarClock::new(rpc)
        .unix_now()
        .map_err(|e| e.to_string())?;
    let major: ObservedPrice = major_quote(rpc, &WRAPPED_SOL, &update, now)?;
    let ix: Instruction = read_dex_ix(feed, accounts, &update);
    let sent = sender.send(&[ix], &[], &[]).map_err(|e| e.to_string())?;
    let quote = returned_quote(rpc, &sent.signature)?;
    let output = demo_output(pool, major, quote, update, sent.compute_units)?;
    println!("{output}");
    Ok(())
}

fn returned_quote(rpc: &dyn SolanaRpc, signature: &str) -> Result<ObservedPrice, String> {
    let meta = rpc
        .transaction_meta(signature)
        .map_err(|e| e.to_string())?
        .ok_or("missing read metadata")?;
    let returned = meta.return_data.ok_or("missing read return data")?;
    ObservedPrice::try_from_slice(&returned).map_err(|e| e.to_string())
}

fn demo_output(
    pool: &FoundPool,
    major: ObservedPrice,
    quote: ObservedPrice,
    update: Pubkey,
    compute_units: u64,
) -> Result<serde_json::Value, String> {
    let mut output = pool_json(pool, Some(major))?;
    output["onchain_usd"] = price_json(quote);
    output["major_price_account"] = serde_json::json!(update.to_string());
    output["compute_units"] = serde_json::json!(compute_units);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_only_accepts_bare_loopback_ports() {
        assert!(ensure_loopback("http://127.0.0.1:19899").is_ok());
        assert!(ensure_loopback("https://api.mainnet-beta.solana.com").is_err());
        assert!(ensure_loopback("http://127.0.0.1:80@evil.example").is_err());
        assert!(ensure_loopback("http://localhost:80/path").is_err());
    }
}
