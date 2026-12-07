use crate::{
    chain::{clock::SysvarClock, ChainClock, SolanaRpc},
    config::FEED_LIMITS,
    instructions::{
        dex_feeds::*,
        feeds::{feed_address, symbol_bytes},
    },
    pool_cli_args::*,
    pool_discovery::find_pools,
    pool_output::{major_quote, pool_json},
    pool_snapshot::{account_info, required_accounts, FoundPool},
};
use anchor_lang::prelude::Pubkey;
use base64::{engine::general_purpose::STANDARD, Engine};
use mintbeam_feeds::{instructions::DexRegistration, ObservedPrice};
use serde_json::{json, Value};
use solana_message::Message;
use solana_transaction::Transaction;

/// Execute read-only discovery or build an unsigned registration; no sending path exists.
/// Example: `run_pool_command(&args, rpc)?`.
pub fn run_pool_command(args: &PoolCliArgs, rpc: &dyn SolanaRpc) -> Result<Value, String> {
    let mut search = find_pools(rpc, &args.token, &args.paired, &args.extra)?;
    let major: Option<ObservedPrice> = optional_major(args, rpc, &mut search.warnings);
    let pools: Vec<Value> = search
        .pools
        .iter()
        .map(|pool| pool_json(pool, major))
        .collect::<Result<_, _>>()?;
    let selected = search.pools.first();
    let registration: Option<Value> = registration_output(args, rpc, selected)?;
    Ok(
        json!({"selected":pools.first(),"alternatives":pools.iter().skip(1).collect::<Vec<_>>(),
        "paired_mint":args.paired.to_string(),"major_feed":args.values.get("--major-feed"),
        "major_price_account":major_account_key(args).ok().map(|key| key.to_string()),
        "warnings":search.warnings,"registration":registration}),
    )
}

fn registration_output(
    args: &PoolCliArgs,
    rpc: &dyn SolanaRpc,
    pool: Option<&FoundPool>,
) -> Result<Option<Value>, String> {
    if !args.register {
        return Ok(None);
    }
    let pool = pool.ok_or("no validated pool found, expected at least one")?;
    build_registration(args, rpc, pool).map(Some)
}

fn optional_major(
    args: &PoolCliArgs,
    rpc: &dyn SolanaRpc,
    warnings: &mut Vec<String>,
) -> Option<ObservedPrice> {
    let address = major_account_key(args);
    let result = address.and_then(|key| current_major(rpc, &args.paired, &key));
    match result {
        Ok(quote) => Some(quote),
        Err(error) => {
            warnings.push(format!("USD unavailable: {error}"));
            None
        }
    }
}

fn major_account_key(args: &PoolCliArgs) -> Result<Pubkey, String> {
    match args.values.get("--major-price") {
        Some(text) => parse_key(text),
        None => crate::pool_addresses::push_price_address(&args.paired),
    }
}

fn current_major(
    rpc: &dyn SolanaRpc,
    paired: &Pubkey,
    key: &Pubkey,
) -> Result<ObservedPrice, String> {
    let now = SysvarClock::new(rpc)
        .unix_now()
        .map_err(|e| e.to_string())?;
    major_quote(rpc, paired, key, now)
}

fn build_registration(
    args: &PoolCliArgs,
    rpc: &dyn SolanaRpc,
    pool: &FoundPool,
) -> Result<Value, String> {
    let authority: Pubkey = parse_key(required(args, "--authority")?)?;
    let major: Pubkey = parse_key(required(args, "--major-feed")?)?;
    let params: DexRegistration = registration_params(args, pool)?;
    check_registration_major(rpc, &major, &pool.paired)?;
    let accounts: DexAccounts = registration_accounts(pool, major);
    let ix = register_dex_ix(&authority, &accounts, params);
    let wire: Vec<u8> = unsigned_wire(rpc, &authority, ix)?;
    Ok(
        json!({"feed":feed_address(&authority, &params.symbol).to_string(),
        "unsigned_transaction_base64":STANDARD.encode(wire),"sent":false}),
    )
}

fn registration_params(args: &PoolCliArgs, pool: &FoundPool) -> Result<DexRegistration, String> {
    let text = required(args, "--symbol")?;
    let symbol = symbol_bytes(text).ok_or_else(|| format!("symbol={text}, expected <=16 bytes"))?;
    mintbeam_feeds::instructions::check_symbol(&symbol).map_err(|e| e.to_string())?;
    let floor: u64 = registration_floor(args, pool.reserves.liquidity)?;
    Ok(DexRegistration {
        symbol,
        layout: pool.layout,
        limits: FEED_LIMITS,
        min_paired_reserve: floor,
    })
}

fn registration_floor(args: &PoolCliArgs, liquidity: u64) -> Result<u64, String> {
    let floor_text = required(args, "--floor")?;
    let floor: u64 = floor_text
        .parse()
        .map_err(|_| format!("floor={floor_text}, expected u64 > 0"))?;
    check_floor(floor, liquidity)
}

/// A nonzero floor that the pool's real paired liquidity meets now.
/// Example: `check_floor(1_000_000_000, pool.reserves.liquidity)?`.
pub fn check_floor(floor: u64, liquidity: u64) -> Result<u64, String> {
    if floor == 0 {
        return Err(format!("floor={floor}, expected > 0"));
    }
    if liquidity < floor {
        return Err(format!(
            "liquidity={liquidity} floor={floor}, expected liquidity >= floor"
        ));
    }
    Ok(floor)
}

/// Registration references of a discovered pool and a registered major feed.
/// Example: `register_dex_ix(&authority, &registration_accounts(&pool, major), params)`.
pub fn registration_accounts(pool: &FoundPool, major: Pubkey) -> DexAccounts {
    DexAccounts {
        pool: pool.pool,
        token: pool.token,
        paired: pool.paired,
        major,
        vaults: pool.vaults.clone(),
    }
}

fn unsigned_wire(
    rpc: &dyn SolanaRpc,
    authority: &Pubkey,
    ix: solana_instruction::Instruction,
) -> Result<Vec<u8>, String> {
    let blockhash = rpc.latest_blockhash().map_err(|e| e.to_string())?.hash;
    let transaction = Transaction::new_unsigned(Message::new_with_blockhash(
        &[ix],
        Some(authority),
        &blockhash,
    ));
    bincode::serialize(&transaction).map_err(|e| e.to_string())
}

/// The program's own major check: a registered Pyth feed bound to the paired mint.
/// Example: `check_registration_major(rpc, &sol_feed, &wrapped_sol)?`.
pub fn check_registration_major(
    rpc: &dyn SolanaRpc,
    key: &Pubkey,
    paired: &Pubkey,
) -> Result<(), String> {
    let mut accounts = required_accounts(rpc, &[*key])?;
    mintbeam_feeds::dex_read::checked_major(&account_info(key, &mut accounts[0]), paired)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
