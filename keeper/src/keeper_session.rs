//! What `run` reads from the chain before its loop starts: the series it runs and the
//! loop limits that depend on the cluster's rent.

use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::chain::{RpcError, SolanaRpc};
use crate::config::{SeriesSpec, FEED_LIMITS};
use crate::feed_id::FeedId;
use crate::instructions::token::token_account_address;
use crate::posting_keys::collateral_mint_keypair;
use crate::round_planner::PlanLimits;
use crate::round_snapshot::series_facts;
use crate::round_transactions::SeriesContext;
use crate::setup::setup_targets;

/// Data sizes of the six accounts each open makes the AMM create: market, YES mint,
/// NO mint, vault, YES metadata, NO metadata (read from accounts on the fork).
pub const AMM_ACCOUNT_SIZES: [usize; 6] = [443, 82, 82, 165, 607, 607];
/// Lamports Metaplex may charge per metadata account created, on top of rent. Kept as
/// an upper bound until the fork measurement replaces it.
pub const METAPLEX_CREATE_FEE_BOUND: u64 = 10_000_000;
/// Seconds after a boundary before asking Hermes: the update needs a moment to exist.
pub const POST_DELAY_SECS: i64 = 2;

/// Lamports one open takes from the market authority: rent of the six accounts plus
/// the Metaplex fee bound for each of the two metadata accounts.
///
/// Example: `open_cost(&rpc)? > 2 * METAPLEX_CREATE_FEE_BOUND`.
pub fn open_cost(rpc: &dyn SolanaRpc) -> Result<u64, RpcError> {
    let mut total = 2 * METAPLEX_CREATE_FEE_BOUND;
    for size in AMM_ACCOUNT_SIZES {
        total += rpc.rent_minimum(size)?;
    }
    Ok(total)
}

/// Example: `plan_limits(&rpc, 2, 100_000_000)?.windows_ahead == 2`.
pub fn plan_limits(
    rpc: &dyn SolanaRpc,
    windows_ahead: u32,
    seed_amount: u64,
) -> Result<PlanLimits, RpcError> {
    Ok(PlanLimits {
        windows_ahead,
        seed_amount,
        open_cost: open_cost(rpc)?,
        authority_reserve: rpc.rent_minimum(0)?,
        post_delay_secs: POST_DELAY_SECS,
    })
}

/// The context of `spec`'s series as `setup` created it for `keeper`.
///
/// Example: `let ctx = series_context(&rpc, &keeper, &spec)?;`
pub fn series_context(
    rpc: &dyn SolanaRpc,
    keeper: &Keypair,
    spec: &SeriesSpec,
) -> Result<SeriesContext, String> {
    let mint = collateral_mint_keypair(keeper).pubkey();
    let target = setup_targets(&keeper.pubkey(), &mint, std::slice::from_ref(spec))
        .series
        .remove(0);
    let label = format!("{}:{}", spec.asset.symbol, spec.window_secs);
    let account = rpc
        .accounts(&[target.address])
        .map_err(|e| e.to_string())?
        .remove(0);
    let account = account.ok_or_else(|| {
        format!(
            "series {label} not found at {}, expected it created by setup",
            target.address
        )
    })?;
    let facts = series_facts(target.address, &account)?;
    Ok(SeriesContext {
        label,
        keeper_collateral: token_account_address(&keeper.pubkey(), &facts.collateral_mint),
        facts,
        keeper: keeper.pubkey(),
        pyth_feed_id: FeedId::from_hex(spec.asset.pyth_feed_id)?,
        limits: FEED_LIMITS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::{FakeSolanaRpc, FAKE_RENT_PER_BYTE};
    use crate::config::parse_series_spec;

    #[test]
    fn an_open_costs_the_rent_of_six_accounts_plus_two_metaplex_fees() {
        let rpc = FakeSolanaRpc::default();
        let rent: u64 = AMM_ACCOUNT_SIZES
            .iter()
            .map(|s| (128 + *s as u64) * FAKE_RENT_PER_BYTE)
            .sum();
        assert_eq!(open_cost(&rpc).unwrap(), rent + 20_000_000);
        assert_eq!(
            plan_limits(&rpc, 2, 5).unwrap().authority_reserve,
            128 * FAKE_RENT_PER_BYTE
        );
    }

    #[test]
    fn a_series_setup_never_created_is_reported_with_its_address() {
        let rpc = FakeSolanaRpc::default();
        let spec = parse_series_spec("BTC/USD:300").unwrap();
        let error = series_context(&rpc, &Keypair::new(), &spec).unwrap_err();
        assert!(
            error.contains("series BTC/USD:300 not found") && error.contains("created by setup"),
            "{error}"
        );
    }
}
