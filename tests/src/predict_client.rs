//! Instruction builders for `mintbeam_predict`, including the AMM and Metaplex
//! addresses that `open_round` passes through to the pm-AMM.

use anchor_lang::prelude::Pubkey;
use anchor_lang::{system_program, InstructionData, ToAccountMetas};
use solana_instruction::Instruction;

use mintbeam_predict::pm_amm;
use mintbeam_predict::{
    RoundBoundary, SeriesParams, MARKET_AUTHORITY_SEED, ROUND_SEED, SERIES_SEED,
};

use crate::feeds_client::observation_address;
use crate::fixtures::METAPLEX_ID;

const RENT_SYSVAR: Pubkey = anchor_lang::pubkey!("SysvarRent111111111111111111111111111111111");
const TOKEN_PROGRAM: Pubkey = anchor_lang::pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");

/// The accounts the pm-AMM derives for one market id.
#[derive(Clone, Copy, Debug)]
pub struct AmmMarketAddresses {
    pub market: Pubkey,
    pub yes_mint: Pubkey,
    pub no_mint: Pubkey,
    pub vault: Pubkey,
    pub yes_metadata: Pubkey,
    pub no_metadata: Pubkey,
}

/// AMM PDAs (`["market", id]`, `["yes_mint", market]`, …) and Metaplex metadata PDAs.
pub fn amm_market_addresses(market_id: u64) -> AmmMarketAddresses {
    let market = amm_pda(&[b"market", &market_id.to_le_bytes()]);
    let yes_mint = amm_pda(&[b"yes_mint", market.as_ref()]);
    let no_mint = amm_pda(&[b"no_mint", market.as_ref()]);
    let vault = amm_pda(&[b"vault", market.as_ref()]);
    AmmMarketAddresses {
        market,
        yes_mint,
        no_mint,
        vault,
        yes_metadata: metadata_pda(&yes_mint),
        no_metadata: metadata_pda(&no_mint),
    }
}

fn amm_pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &pm_amm::ID).0
}

fn metadata_pda(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[b"metadata", METAPLEX_ID.as_ref(), mint.as_ref()],
        &METAPLEX_ID,
    )
    .0
}

pub fn series_address(admin: &Pubkey, feed: &Pubkey, window_secs: u32) -> Pubkey {
    let seeds: &[&[u8]] = &[
        SERIES_SEED,
        admin.as_ref(),
        feed.as_ref(),
        &window_secs.to_le_bytes(),
    ];
    Pubkey::find_program_address(seeds, &mintbeam_predict::ID).0
}

pub fn market_authority_address(series: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[MARKET_AUTHORITY_SEED, series.as_ref()],
        &mintbeam_predict::ID,
    )
    .0
}

pub fn round_address(series: &Pubkey, start_ts: i64) -> Pubkey {
    Pubkey::find_program_address(
        &[ROUND_SEED, series.as_ref(), &start_ts.to_le_bytes()],
        &mintbeam_predict::ID,
    )
    .0
}

/// `create_series`; `fee_destination` is the collateral account fixed for creator fees.
///
/// Example: `create_series_ix(&admin, &feed, &mint, &treasury_usdc, params)`.
pub fn create_series_ix(
    admin: &Pubkey,
    feed: &Pubkey,
    collateral_mint: &Pubkey,
    fee_destination: &Pubkey,
    params: SeriesParams,
) -> Instruction {
    let series = series_address(admin, feed, params.window_secs);
    let accounts = mintbeam_predict::accounts::CreateSeries {
        admin: *admin,
        feed: *feed,
        collateral_mint: *collateral_mint,
        series,
        market_authority: market_authority_address(&series),
        fee_destination: *fee_destination,
        system_program: system_program::ID,
    };
    let data = mintbeam_predict::instruction::CreateSeries { params }.data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}

/// Who and what `open_round` touches, apart from the AMM addresses.
pub struct OpenRoundKeys {
    pub keeper: Pubkey,
    pub series: Pubkey,
    pub feed: Pubkey,
    pub collateral_mint: Pubkey,
    pub market_authority: Pubkey,
}

pub fn open_round_ix(keys: &OpenRoundKeys, start_ts: i64, amm_market_id: u64) -> Instruction {
    let amm = amm_market_addresses(amm_market_id);
    let accounts = open_round_accounts(keys, &round_address(&keys.series, start_ts), &amm);
    let data = mintbeam_predict::instruction::OpenRound {
        start_ts,
        amm_market_id,
    }
    .data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}

/// The 17 accounts of `open_round`, in the order the AMM CPI needs them.
fn open_round_accounts(
    keys: &OpenRoundKeys,
    round: &Pubkey,
    amm: &AmmMarketAddresses,
) -> mintbeam_predict::accounts::OpenRound {
    mintbeam_predict::accounts::OpenRound {
        keeper: keys.keeper,
        series: keys.series,
        feed: keys.feed,
        round: *round,
        market_authority: keys.market_authority,
        amm_market: amm.market,
        collateral_mint: keys.collateral_mint,
        yes_mint: amm.yes_mint,
        no_mint: amm.no_mint,
        vault: amm.vault,
        yes_metadata: amm.yes_metadata,
        no_metadata: amm.no_metadata,
        token_metadata_program: METAPLEX_ID,
        token_program: TOKEN_PROGRAM,
        system_program: system_program::ID,
        rent: RENT_SYSVAR,
        amm_program: pm_amm::ID,
    }
}

/// Accounts of one capture; `boundary_ts` selects the observation PDA.
pub struct CaptureKeys {
    pub payer: Pubkey,
    pub series: Pubkey,
    pub market_authority: Pubkey,
    pub round: Pubkey,
    pub feed: Pubkey,
    pub price_source: Pubkey,
}

pub fn capture_ix(keys: &CaptureKeys, boundary: RoundBoundary, boundary_ts: i64) -> Instruction {
    let accounts = mintbeam_predict::accounts::CaptureObservation {
        payer: keys.payer,
        series: keys.series,
        round: keys.round,
        market_authority: keys.market_authority,
        feed: keys.feed,
        price_source: keys.price_source,
        observation: observation_address(&keys.feed, boundary_ts),
        feeds_program: mintbeam_feeds::ID,
        system_program: system_program::ID,
    };
    let data = mintbeam_predict::instruction::CaptureObservation { boundary }.data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}

pub fn resolve_round_ix(
    series: &Pubkey,
    round: &Pubkey,
    market_authority: &Pubkey,
    amm_market: &Pubkey,
) -> Instruction {
    let accounts = mintbeam_predict::accounts::ResolveRound {
        series: *series,
        round: *round,
        market_authority: *market_authority,
        amm_market: *amm_market,
        amm_program: pm_amm::ID,
    };
    let data = mintbeam_predict::instruction::ResolveRound {}.data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}

/// One captured observation passed to `close_round`: its address and its rent payer.
#[derive(Clone, Copy, Debug)]
pub struct ObservationToClose {
    pub observation: Pubkey,
    pub rent_payer: Pubkey,
}

/// Accounts of `close_round`; `None` for a boundary the round never captured.
pub struct CloseRoundKeys {
    pub series: Pubkey,
    pub round: Pubkey,
    pub rent_payer: Pubkey,
    pub open: Option<ObservationToClose>,
    pub close: Option<ObservationToClose>,
}

/// Example: `close_round_ix(&CloseRoundKeys { series, round, rent_payer: keeper, open, close })`.
pub fn close_round_ix(keys: &CloseRoundKeys) -> Instruction {
    let accounts = mintbeam_predict::accounts::CloseRound {
        series: keys.series,
        round: keys.round,
        rent_payer: keys.rent_payer,
        market_authority: market_authority_address(&keys.series),
        open_observation: keys.open.map(|o| o.observation),
        open_observation_payer: keys.open.map(|o| o.rent_payer),
        close_observation: keys.close.map(|o| o.observation),
        close_observation_payer: keys.close.map(|o| o.rent_payer),
        feeds_program: mintbeam_feeds::ID,
    };
    let data = mintbeam_predict::instruction::CloseRound {}.data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}

/// Accounts of `withdraw_creator_fees`.
pub struct WithdrawFeeKeys {
    pub admin: Pubkey,
    pub series: Pubkey,
    pub fee_account: Pubkey,
    pub fee_destination: Pubkey,
}

/// Example: `withdraw_creator_fees_ix(&WithdrawFeeKeys { admin, series, fee_account, fee_destination })`.
pub fn withdraw_creator_fees_ix(keys: &WithdrawFeeKeys) -> Instruction {
    let accounts = mintbeam_predict::accounts::WithdrawCreatorFees {
        admin: keys.admin,
        series: keys.series,
        market_authority: market_authority_address(&keys.series),
        fee_account: keys.fee_account,
        fee_destination: keys.fee_destination,
        token_program: TOKEN_PROGRAM,
    };
    let data = mintbeam_predict::instruction::WithdrawCreatorFees {}.data();
    Instruction::new_with_bytes(mintbeam_predict::ID, &data, accounts.to_account_metas(None))
}
