//! Idempotent setup: the test collateral mint and its token accounts, one feed per
//! asset, one series per (asset, window). Every address is derived, so a rerun reads
//! what exists and creates only what is missing.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::{PriceSource, PriceSourceKind};
use solana_instruction::Instruction;

use crate::config::{series_params, Asset, SeriesSpec, ASSETS, FEED_LIMITS};
use crate::feed_id::FeedId;
use crate::instructions::amm::AMM_PROTOCOL_DAO;
use crate::instructions::feeds::{feed_address, register_feed_ix, symbol_bytes};
use crate::instructions::predict::{create_series_ix, market_authority_address, series_address};
use crate::instructions::token::{create_mint_ixs, create_token_account_ix, token_account_address};

/// One feed `setup` registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedTarget {
    pub asset: Asset,
    pub address: Pubkey,
}

/// One series `setup` creates, with the accounts its swaps need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesTarget {
    pub spec: SeriesSpec,
    pub feed: Pubkey,
    pub address: Pubkey,
    pub market_authority: Pubkey,
    /// Collateral account of the market authority: the AMM pays creator fees into it.
    pub creator_fee_account: Pubkey,
}

/// Everything `setup` makes sure exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupTargets {
    pub keeper: Pubkey,
    pub mint: Pubkey,
    pub keeper_collateral: Pubkey,
    /// Collateral account of the pm-AMM protocol DAO: every swap pays its fee there.
    pub dao_collateral: Pubkey,
    pub feeds: Vec<FeedTarget>,
    pub series: Vec<SeriesTarget>,
}

/// One setup transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    /// Create the mint (if missing) and the keeper and DAO collateral accounts.
    CreateCollateral {
        mint_missing: bool,
    },
    RegisterFeed {
        index: usize,
    },
    /// Create the series (if missing) and its creator fee account.
    CreateSeries {
        index: usize,
        series_missing: bool,
    },
}

/// The addresses of a setup for `keeper`, collateral `mint` and `specs`.
///
/// Example: `setup_targets(&keeper, &mint, &[parse_series_spec("BTC/USD:300")?])`.
pub fn setup_targets(keeper: &Pubkey, mint: &Pubkey, specs: &[SeriesSpec]) -> SetupTargets {
    let feeds: Vec<FeedTarget> = ASSETS
        .iter()
        .map(|asset| FeedTarget {
            asset: *asset,
            address: major_feed_address(keeper, asset),
        })
        .collect();
    let series = specs
        .iter()
        .map(|spec| series_target(keeper, mint, spec))
        .collect();
    SetupTargets {
        keeper: *keeper,
        mint: *mint,
        keeper_collateral: token_account_address(keeper, mint),
        dao_collateral: token_account_address(&AMM_PROTOCOL_DAO, mint),
        feeds,
        series,
    }
}

/// The feed of `asset` under `keeper` (or a mainnet publisher): PDA `["feed", keeper, symbol]`.
///
/// Example: `major_feed_address(&publisher, &ASSETS[0])`.
pub fn major_feed_address(keeper: &Pubkey, asset: &Asset) -> Pubkey {
    feed_address(
        keeper,
        &symbol_bytes(asset.symbol).expect("asset symbols fit"),
    )
}

fn series_target(keeper: &Pubkey, mint: &Pubkey, spec: &SeriesSpec) -> SeriesTarget {
    let feed = major_feed_address(keeper, &spec.asset);
    let address = series_address(keeper, &feed, spec.window_secs);
    let market_authority = market_authority_address(&address);
    SeriesTarget {
        spec: spec.clone(),
        feed,
        address,
        market_authority,
        creator_fee_account: token_account_address(&market_authority, mint),
    }
}

/// The accounts to read, in the order [`plan_setup`] expects their existence.
///
/// Example: `rpc.accounts(&setup_addresses(&targets))?`.
pub fn setup_addresses(targets: &SetupTargets) -> Vec<Pubkey> {
    let mut addresses = vec![
        targets.mint,
        targets.keeper_collateral,
        targets.dao_collateral,
    ];
    addresses.extend(targets.feeds.iter().map(|f| f.address));
    addresses.extend(
        targets
            .series
            .iter()
            .flat_map(|s| [s.address, s.creator_fee_account]),
    );
    addresses
}

/// The transactions still needed, given which of [`setup_addresses`] exist.
///
/// Example: `plan_setup(&targets, &exists)` is empty after a complete setup.
pub fn plan_setup(targets: &SetupTargets, exists: &[bool]) -> Vec<SetupStep> {
    let feeds_at = 3;
    let series_at = feeds_at + targets.feeds.len();
    let mut steps = Vec::new();
    if !exists[..3].iter().all(|e| *e) {
        steps.push(SetupStep::CreateCollateral {
            mint_missing: !exists[0],
        });
    }
    let missing_feeds = (0..targets.feeds.len()).filter(|i| !exists[feeds_at + i]);
    steps.extend(missing_feeds.map(|index| SetupStep::RegisterFeed { index }));
    for index in 0..targets.series.len() {
        let (series, fee_account) = (
            exists[series_at + 2 * index],
            exists[series_at + 2 * index + 1],
        );
        if !(series && fee_account) {
            steps.push(SetupStep::CreateSeries {
                index,
                series_missing: !series,
            });
        }
    }
    steps
}

/// The instructions of one step; `mint_rent` funds a new mint account.
///
/// Example: `setup_instructions(&step, &targets, rpc.rent_minimum(82)?)`.
pub fn setup_instructions(
    step: &SetupStep,
    targets: &SetupTargets,
    mint_rent: u64,
) -> Vec<Instruction> {
    let keeper = &targets.keeper;
    match *step {
        SetupStep::CreateCollateral { mint_missing } => {
            let mint =
                mint_missing.then(|| create_mint_ixs(keeper, &targets.mint, keeper, mint_rent));
            let accounts = [*keeper, AMM_PROTOCOL_DAO]
                .map(|owner| create_token_account_ix(keeper, &owner, &targets.mint));
            mint.into_iter().flatten().chain(accounts).collect()
        }
        SetupStep::RegisterFeed { index } => {
            vec![register_major_ix(keeper, &targets.feeds[index].asset)]
        }
        SetupStep::CreateSeries {
            index,
            series_missing,
        } => series_instructions(targets, index, series_missing),
    }
}

/// `register_feed` of `asset` on its Pyth pull feed id with [`FEED_LIMITS`], signed and paid
/// by `keeper` (setup on devnet, `register-mainnet-majors` on mainnet).
///
/// Example: `register_major_ix(&publisher, &ASSETS[0])`.
pub fn register_major_ix(keeper: &Pubkey, asset: &Asset) -> Instruction {
    let feed_id = FeedId::from_hex(asset.pyth_feed_id)
        .expect("configured feed ids are hex")
        .0;
    let source = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id,
    };
    register_feed_ix(
        keeper,
        symbol_bytes(asset.symbol).expect("asset symbols fit"),
        source,
        FEED_LIMITS,
    )
}

fn series_instructions(
    targets: &SetupTargets,
    index: usize,
    series_missing: bool,
) -> Vec<Instruction> {
    let (keeper, target) = (&targets.keeper, &targets.series[index]);
    let params = series_params(&target.spec, keeper);
    let create = series_missing.then(|| {
        create_series_ix(
            keeper,
            &target.feed,
            &targets.mint,
            &targets.keeper_collateral,
            params,
        )
    });
    let fee_account = create_token_account_ix(keeper, &target.market_authority, &targets.mint);
    create.into_iter().chain([fee_account]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse_series_spec;

    fn targets() -> SetupTargets {
        let specs = [parse_series_spec("BTC/USD:300").unwrap()];
        setup_targets(&Pubkey::new_unique(), &Pubkey::new_unique(), &specs)
    }

    #[test]
    fn a_fresh_cluster_needs_every_step() {
        let targets = targets();
        let exists = vec![false; setup_addresses(&targets).len()];
        let steps = plan_setup(&targets, &exists);
        assert_eq!(
            steps.len(),
            1 + 3 + 1,
            "collateral, three feeds, one series: {steps:?}"
        );
        assert_eq!(steps[0], SetupStep::CreateCollateral { mint_missing: true });
        assert_eq!(
            steps[4],
            SetupStep::CreateSeries {
                index: 0,
                series_missing: true
            }
        );
    }

    #[test]
    fn a_complete_setup_plans_nothing() {
        let targets = targets();
        let exists = vec![true; setup_addresses(&targets).len()];
        assert!(plan_setup(&targets, &exists).is_empty());
    }

    #[test]
    fn a_half_done_setup_finishes_only_what_is_missing() {
        let targets = targets();
        let mut exists = vec![true; setup_addresses(&targets).len()];
        exists[2] = false; // the DAO collateral account
        exists[4] = false; // SOL/USD feed
        *exists.last_mut().unwrap() = false; // the creator fee account
        let steps = plan_setup(&targets, &exists);
        let expected = vec![
            SetupStep::CreateCollateral {
                mint_missing: false,
            },
            SetupStep::RegisterFeed { index: 1 },
            SetupStep::CreateSeries {
                index: 0,
                series_missing: false,
            },
        ];
        assert_eq!(steps, expected);
        let collateral = setup_instructions(&steps[0], &targets, 1);
        assert_eq!(collateral.len(), 2, "no mint creation when the mint exists");
        assert_eq!(
            setup_instructions(&steps[2], &targets, 1).len(),
            1,
            "only the fee account"
        );
    }

    #[test]
    fn series_live_under_the_keepers_feed_of_their_asset() {
        let targets = targets();
        let series = &targets.series[0];
        assert_eq!(series.feed, targets.feeds[0].address);
        assert_eq!(
            series.creator_fee_account,
            token_account_address(&series.market_authority, &targets.mint)
        );
    }
}
