//! Rehearsal only: two throwaway traders, one buying YES and one buying NO in a round,
//! then claiming after resolution. Refuses any non-local cluster.
//!
//! Usage: rehearsal_trader --url http://127.0.0.1:<port> --keypair <keeper> --start <ts> <buy|claim>

use std::process::ExitCode;

use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::chain::http_rpc::HttpSolanaRpc;
use mintbeam_keeper::chain::sender::TransactionSender;
use mintbeam_keeper::chain::{SolanaRpc, ThreadWaiter};
use mintbeam_keeper::cluster_guard::is_local_url;
use mintbeam_keeper::config::{parse_series_spec, DEFAULT_SERIES};
use mintbeam_keeper::instructions::amm::{
    buy_no_ix, buy_yes_ix, claim_winnings_ix, TraderAccounts, AMM_PROTOCOL_DAO,
};
use mintbeam_keeper::instructions::predict::{
    amm_market_addresses, round_address, AmmMarketAddresses,
};
use mintbeam_keeper::instructions::token::{
    compute_limit_ix, create_token_account_ix, mint_to_ix, token_account_address, token_amount,
    transfer_ix,
};
use mintbeam_keeper::keeper_session::series_context;
use mintbeam_keeper::keypair_file::load_keypair;
use mintbeam_keeper::round_snapshot::round_facts;
use mintbeam_keeper::round_transactions::SeriesContext;
use sha2::{Digest, Sha256};
use solana_keypair::Keypair;
use solana_signer::Signer;

const TRADER_LAMPORTS: u64 = 50_000_000;
const TRADER_COLLATERAL: u64 = 10_000_000;
const TRADE_AMOUNT: u64 = 1_000_000;
/// A pm-AMM swap or claim needs more than the default 200,000 compute units (fork, 2026-12-07).
const TRADE_UNITS: u32 = 600_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match trader_main(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rehearsal_trader: {error}");
            ExitCode::FAILURE
        }
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Result<&'a str, String> {
    let at = args
        .iter()
        .position(|a| a == name)
        .ok_or_else(|| format!("{name} is required"))?;
    args.get(at + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("{name} needs a value"))
}

fn trader_main(args: &[String]) -> Result<(), String> {
    let url = flag(args, "--url")?;
    if !is_local_url(url) {
        return Err(format!(
            "url '{}' is not local, expected a rehearsal fork on 127.0.0.1 or localhost",
            mintbeam_keeper::chain::http_rpc::endpoint_label(url)
        ));
    }
    let keeper = load_keypair(std::path::Path::new(flag(args, "--keypair")?))?;
    let start: i64 = flag(args, "--start")?
        .parse()
        .map_err(|_| "--start expects a unix timestamp".to_string())?;
    let rpc = HttpSolanaRpc::new(url);
    let ctx = series_context(&rpc, &keeper, &parse_series_spec(DEFAULT_SERIES)?)?;
    let amm = round_market(&rpc, &ctx, start)?;
    let sender = TransactionSender::new(&rpc, &ThreadWaiter, &keeper);
    match args.last().map(String::as_str) {
        Some("buy") => buy(&sender, &keeper, &ctx, &amm),
        Some("claim") => claim(&rpc, &keeper, &ctx, &amm),
        other => Err(format!("action {other:?}, expected buy or claim")),
    }
}

fn round_market(
    rpc: &dyn SolanaRpc,
    ctx: &SeriesContext,
    start: i64,
) -> Result<AmmMarketAddresses, String> {
    let address = round_address(&ctx.facts.address, start);
    let account = rpc
        .accounts(&[address])
        .map_err(|e| e.to_string())?
        .remove(0);
    let round = account
        .and_then(|a| round_facts(address, &a))
        .ok_or_else(|| format!("round {address} at {start} not found"))?;
    Ok(amm_market_addresses(round.amm_market_id))
}

/// Trader `side` (0 = YES buyer, 1 = NO buyer), derived from the keeper so reruns agree.
fn trader(keeper: &Keypair, side: u8) -> Keypair {
    let digest = Sha256::new()
        .chain_update(b"mintbeam-rehearsal-trader")
        .chain_update([side])
        .chain_update(keeper.secret_bytes())
        .finalize();
    Keypair::new_from_array(digest.into())
}

fn accounts_of(trader: &Pubkey, ctx: &SeriesContext, amm: &AmmMarketAddresses) -> TraderAccounts {
    let mint = ctx.facts.collateral_mint;
    TraderAccounts {
        trader: *trader,
        collateral: token_account_address(trader, &mint),
        yes: token_account_address(trader, &amm.yes_mint),
        no: token_account_address(trader, &amm.no_mint),
        dao_fee: token_account_address(&AMM_PROTOCOL_DAO, &mint),
        creator_fee: token_account_address(&ctx.facts.market_authority, &mint),
    }
}

fn buy(
    sender: &TransactionSender,
    keeper: &Keypair,
    ctx: &SeriesContext,
    amm: &AmmMarketAddresses,
) -> Result<(), String> {
    let mint = ctx.facts.collateral_mint;
    for side in 0..2u8 {
        let who = trader(keeper, side);
        let accounts = accounts_of(&who.pubkey(), ctx, amm);
        let fund = vec![
            transfer_ix(&keeper.pubkey(), &who.pubkey(), TRADER_LAMPORTS),
            create_token_account_ix(&keeper.pubkey(), &who.pubkey(), &mint),
            create_token_account_ix(&keeper.pubkey(), &who.pubkey(), &amm.yes_mint),
            create_token_account_ix(&keeper.pubkey(), &who.pubkey(), &amm.no_mint),
            mint_to_ix(
                &mint,
                &accounts.collateral,
                &keeper.pubkey(),
                TRADER_COLLATERAL,
            ),
        ];
        report("fund_trader", side, sender.send(&fund, &[], &[]))?;
        let trade = if side == 0 {
            buy_yes_ix(&accounts, amm, &mint, TRADE_AMOUNT)
        } else {
            buy_no_ix(&accounts, amm, &mint, TRADE_AMOUNT)
        };
        report(
            if side == 0 { "buy_yes" } else { "buy_no" },
            side,
            sender.send(&[compute_limit_ix(TRADE_UNITS), trade], &[&who], &[]),
        )?;
    }
    Ok(())
}

fn claim(
    rpc: &dyn SolanaRpc,
    keeper: &Keypair,
    ctx: &SeriesContext,
    amm: &AmmMarketAddresses,
) -> Result<(), String> {
    for side in 0..2u8 {
        let who = trader(keeper, side);
        let accounts = accounts_of(&who.pubkey(), ctx, amm);
        let balances = rpc
            .accounts(&[accounts.yes, accounts.no, accounts.collateral])
            .map_err(|e| e.to_string())?;
        let held: Vec<u64> = balances
            .iter()
            .map(|a| a.as_ref().and_then(|a| token_amount(&a.data)).unwrap_or(0))
            .collect();
        println!(
            "{}",
            serde_json::json!({"action": "trader_balances", "side": side, "yes": held[0], "no": held[1], "collateral": held[2]})
        );
        let amount = held[0].max(held[1]);
        let own_sender = TransactionSender::new(rpc, &ThreadWaiter, &who);
        let _ = report(
            "claim",
            side,
            own_sender.send(
                &[
                    compute_limit_ix(TRADE_UNITS),
                    claim_winnings_ix(&accounts, amm, &ctx.facts.collateral_mint, amount),
                ],
                &[],
                &[],
            ),
        );
    }
    Ok(())
}

fn report<T: std::fmt::Debug, E: std::fmt::Display>(
    action: &str,
    side: u8,
    outcome: Result<T, E>,
) -> Result<(), String> {
    match outcome {
        Ok(sent) => {
            let line = serde_json::json!({"action": action, "side": side, "status": "ok", "sent": format!("{sent:?}")});
            println!("{line}");
            Ok(())
        }
        Err(error) => {
            println!(
                "{}",
                serde_json::json!({"action": action, "side": side, "status": "failed", "detail": error.to_string()})
            );
            Err(format!("{action} for side {side} failed: {error}"))
        }
    }
}
