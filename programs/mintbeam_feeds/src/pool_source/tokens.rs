//! SPL and Token-2022 share their base layouts; the interface validates initialization.
use crate::{errors::FeedsError, guard::ensure};
use anchor_lang::{prelude::*, Owners};
use anchor_spl::token_interface::{Mint, TokenAccount};

/// Authenticate mint decimals from chain state. Example: `mint_decimals(&mint_account)?`.
pub fn mint_decimals(account: &AccountInfo) -> Result<u8> {
    check_token_owner(account.owner)?;
    let bytes = account.try_borrow_data()?;
    let mint: Mint = Mint::try_deserialize(&mut bytes.as_ref())
        .map_err(|error| token_decode_error(account, bytes.len(), "initialized mint", error))?;
    ensure(mint.decimals <= 18, FeedsError::InvalidDecimals, || {
        format!(
            "mint={} decimals={}, expected 0..=18",
            account.key, mint.decimals
        )
    })?;
    Ok(mint.decimals)
}

/// Validate the vault key, token program and mint before reading its amount.
/// Example: `vault_amount(&account, &pool.vaults[0], &pool.mints[0])?`.
pub fn vault_amount(account: &AccountInfo, expected: &Pubkey, mint: &Pubkey) -> Result<u64> {
    ensure(
        account.key == expected,
        FeedsError::WrongPoolReference,
        || format!("vault={}, expected {expected}", account.key),
    )?;
    check_token_owner(account.owner)?;
    let bytes = account.try_borrow_data()?;
    let vault: TokenAccount =
        TokenAccount::try_deserialize(&mut bytes.as_ref()).map_err(|error| {
            token_decode_error(account, bytes.len(), "initialized token account", error)
        })?;
    ensure(vault.mint == *mint, FeedsError::WrongPoolMints, || {
        format!("vault mint={}, expected {mint}", vault.mint)
    })?;
    Ok(vault.amount)
}

fn token_decode_error(
    account: &AccountInfo,
    length: usize,
    expected: &str,
    cause: anchor_lang::error::Error,
) -> anchor_lang::error::Error {
    crate::guard::log_rejection(&format!(
        "account={} length={length}: {cause}, expected {expected}",
        account.key
    ));
    error!(FeedsError::UndecodableSource)
}

fn check_token_owner(owner: &Pubkey) -> Result<()> {
    ensure(
        TokenAccount::owners().contains(owner),
        FeedsError::WrongSourceOwner,
        || format!("token owner={owner}, expected {:?}", TokenAccount::owners()),
    )
}
