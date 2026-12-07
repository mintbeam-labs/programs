//! `register-dex`: register a DEX feed signed by the keeper unless it already exists,
//! then describe it from chain state, so a rerun sends nothing and yields the same entry.

use anchor_lang::{prelude::Pubkey, AccountDeserialize};
use mintbeam_feeds::{
    instructions::DexRegistration, pool_source::PoolLayout, FeedConfig, SYMBOL_LEN,
};

use crate::chain::sender::{SentTransaction, TransactionSender};
use crate::chain::SolanaRpc;
use crate::config::FEED_LIMITS;
use crate::dex_deployment::{dex_feed_entry, dex_of, DexFeedEntry};
use crate::instructions::dex_feeds::register_dex_ix;
use crate::instructions::feeds::feed_address;
use crate::pool_cli::{check_floor, check_registration_major, registration_accounts};
use crate::pool_discovery::find_pools;
use crate::pool_snapshot::{fetch_pool, FoundPool};

/// One DEX feed to register: the token's deepest pool against `paired`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DexFeedRequest {
    pub token: Pubkey,
    pub paired: Pubkey,
    /// Candidate pools added to discovery, for RPCs that refuse searches.
    pub extra_pools: Vec<(PoolLayout, Pubkey)>,
    pub symbol: [u8; SYMBOL_LEN],
    /// Real paired base units the pool must keep for reads to succeed.
    pub floor: u64,
    /// The Pyth account the entry names for the major leg.
    pub major_price: Pubkey,
}

/// The feed's entry, and the registration when this call sent one.
#[derive(Clone, Debug)]
pub struct DexFeedOutcome {
    pub entry: DexFeedEntry,
    pub sent: Option<SentTransaction>,
}

/// Make sure the keeper's feed for `request.symbol` exists and prices `request.token`.
///
/// Example: `ensure_dex_feed(&rpc, &sender, sol_usd_feed, &request)?.entry`.
pub fn ensure_dex_feed(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    major_feed: Pubkey,
    request: &DexFeedRequest,
) -> Result<DexFeedOutcome, String> {
    let feed = feed_address(&sender.payer(), &request.symbol);
    let sent = match feed_config(rpc, &feed)? {
        Some(_) => None,
        None => Some(send_registration(rpc, sender, major_feed, request)?),
    };
    let config = feed_config(rpc, &feed)?
        .ok_or_else(|| format!("feed {feed} absent after registering, expected a FeedConfig"))?;
    let entry = describe_dex_feed(rpc, &feed, &config, &request.major_price)?;
    check_same_token(&entry, &request.token)?;
    Ok(DexFeedOutcome { entry, sent })
}

/// A feed account decoded, `None` when it does not exist.
///
/// Example: `feed_config(rpc, &feed)?.is_some()`.
pub fn feed_config(rpc: &dyn SolanaRpc, feed: &Pubkey) -> Result<Option<FeedConfig>, String> {
    let accounts = rpc.accounts(&[*feed]).map_err(|e| e.to_string())?;
    let Some(Some(account)) = accounts.into_iter().next() else {
        return Ok(None);
    };
    if account.owner != mintbeam_feeds::ID {
        let owner = account.owner;
        return Err(format!(
            "feed {feed} owner={owner}, expected {}",
            mintbeam_feeds::ID
        ));
    }
    FeedConfig::try_deserialize(&mut account.data.as_slice())
        .map(Some)
        .map_err(|e| format!("feed {feed}: {e}, expected a current FeedConfig"))
}

/// The entry of a registered DEX feed, its vaults read from the registered pool.
///
/// Example: `describe_dex_feed(rpc, &feed, &config, &push_sol)?.vaults`.
pub fn describe_dex_feed(
    rpc: &dyn SolanaRpc,
    feed: &Pubkey,
    config: &FeedConfig,
    major_price: &Pubkey,
) -> Result<DexFeedEntry, String> {
    let dex = dex_of(feed, config)?;
    let (token, paired) = (&config.asset_mint, &dex.paired_mint);
    let missing = || format!("pool {} absent, expected feed {feed}'s pool", dex.pool);
    let pool = fetch_pool(rpc, dex.layout, &dex.pool, token, paired)?.ok_or_else(missing)?;
    dex_feed_entry(feed, config, &pool.vaults, major_price)
}

fn send_registration(
    rpc: &dyn SolanaRpc,
    sender: &TransactionSender,
    major_feed: Pubkey,
    request: &DexFeedRequest,
) -> Result<SentTransaction, String> {
    let pool: FoundPool = deepest_pool(rpc, request)?;
    check_floor(request.floor, pool.reserves.liquidity)?;
    check_registration_major(rpc, &major_feed, &pool.paired)?;
    let authority = sender.payer();
    let accounts = registration_accounts(&pool, major_feed);
    let ix = register_dex_ix(&authority, &accounts, registration(request, &pool));
    sender
        .send(&[ix], &[], &[authority])
        .map_err(|e| format!("register_dex_feed for {}: {e}", request.token))
}

fn registration(request: &DexFeedRequest, pool: &FoundPool) -> DexRegistration {
    DexRegistration {
        symbol: request.symbol,
        layout: pool.layout,
        limits: FEED_LIMITS,
        min_paired_reserve: request.floor,
    }
}

fn deepest_pool(rpc: &dyn SolanaRpc, request: &DexFeedRequest) -> Result<FoundPool, String> {
    let search = find_pools(rpc, &request.token, &request.paired, &request.extra_pools)?;
    let warnings = search.warnings.clone();
    search.pools.into_iter().next().ok_or_else(|| {
        let (token, paired) = (request.token, request.paired);
        format!("token {token} has no validated pool paired with {paired}, expected one (warnings: {warnings:?})")
    })
}

fn check_same_token(entry: &DexFeedEntry, token: &Pubkey) -> Result<(), String> {
    if entry.token_mint == token.to_string() {
        return Ok(());
    }
    Err(format!(
        "feed {} ({}) already prices token {}, expected {token}; choose another --symbol",
        entry.address, entry.symbol, entry.token_mint
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::FakeSolanaRpc;
    use crate::chain::ChainAccount;

    fn refusal(result: Result<Option<FeedConfig>, String>) -> String {
        match result {
            Err(error) => error,
            Ok(_) => panic!("expected a refusal"),
        }
    }

    #[test]
    fn an_absent_feed_is_none_and_a_foreign_account_is_refused() {
        let (rpc, feed) = (FakeSolanaRpc::default(), Pubkey::new_unique());
        assert_eq!(feed_config(&rpc, &feed).unwrap().map(|c| c.bump), None);
        let owner = Pubkey::new_unique();
        rpc.put(
            feed,
            ChainAccount {
                lamports: 1,
                owner,
                data: vec![0; 240],
            },
        );
        let error = refusal(feed_config(&rpc, &feed));
        assert!(error.contains(&format!("owner={owner}")), "{error}");
    }

    #[test]
    fn a_feed_account_that_is_not_a_feed_config_is_refused() {
        let (rpc, feed) = (FakeSolanaRpc::default(), Pubkey::new_unique());
        let account = ChainAccount {
            lamports: 1,
            owner: mintbeam_feeds::ID,
            data: vec![7; 16],
        };
        rpc.put(feed, account);
        let error = refusal(feed_config(&rpc, &feed));
        assert!(error.contains("expected a current FeedConfig"), "{error}");
    }
}
