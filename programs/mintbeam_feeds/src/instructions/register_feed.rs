use anchor_lang::prelude::*;

use crate::constants::{FEED_SEED, SYMBOL_LEN};
use crate::errors::FeedsError;
use crate::guard::ensure;
use crate::price_source::decoder_for;
use crate::quote_rules::check_feed_limits;
use crate::state::{FeedConfig, FeedLimits, PriceSource};

#[derive(Accounts)]
#[instruction(symbol: [u8; SYMBOL_LEN])]
pub struct RegisterFeed<'info> {
    /// Owner of the feed namespace; part of the PDA seed.
    pub authority: Signer<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(
        init,
        payer = payer,
        space = 8 + FeedConfig::INIT_SPACE,
        seeds = [FEED_SEED, authority.key().as_ref(), symbol.as_ref()],
        bump,
    )]
    pub feed: Account<'info, FeedConfig>,
    pub system_program: Program<'info, System>,
}

/// Validate and store a new feed.
///
/// Example: `register_feed(symbol("BTC/USD"), PriceSource { kind: PythPull, feed_id }, limits)`.
pub fn handle_register_feed(
    ctx: Context<RegisterFeed>,
    symbol: [u8; SYMBOL_LEN],
    source: PriceSource,
    limits: FeedLimits,
) -> Result<()> {
    check_symbol(&symbol)?;
    decoder_for(source.kind)?;
    check_feed_limits(&limits)?;
    let feed = &mut ctx.accounts.feed;
    feed.authority = ctx.accounts.authority.key();
    feed.symbol = symbol;
    feed.source = source;
    feed.limits = limits;
    feed.bump = ctx.bumps.feed;
    feed.asset_mint = crate::asset_binding::asset_mint(&source);
    feed.dex = None;
    Ok(())
}

/// A symbol is 1-16 printable ASCII bytes followed only by zero padding.
///
/// Example: `check_symbol(b"BTC/USD\0\0\0\0\0\0\0\0\0")` is `Ok(())`.
pub fn check_symbol(symbol: &[u8; SYMBOL_LEN]) -> Result<()> {
    let len = symbol.iter().position(|b| *b == 0).unwrap_or(SYMBOL_LEN);
    let text_ok = len > 0 && symbol[..len].iter().all(|b| b.is_ascii_graphic());
    let padding_ok = symbol[len..].iter().all(|b| *b == 0);
    ensure(text_ok && padding_ok, FeedsError::InvalidSymbol, || {
        format!("symbol bytes={symbol:?}, expected 1-{SYMBOL_LEN} printable ASCII then zeros")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn padded(bytes: &[u8]) -> [u8; SYMBOL_LEN] {
        let mut symbol = [0u8; SYMBOL_LEN];
        symbol[..bytes.len()].copy_from_slice(bytes);
        symbol
    }

    #[test]
    fn accepts_a_pair_symbol() {
        assert!(check_symbol(&padded(b"BTC/USD")).is_ok());
    }

    #[test]
    fn rejects_an_empty_symbol() {
        assert_eq!(
            check_symbol(&[0; SYMBOL_LEN]).unwrap_err(),
            FeedsError::InvalidSymbol.into()
        );
    }

    #[test]
    fn rejects_spaces_and_bytes_after_the_padding() {
        assert_eq!(
            check_symbol(&padded(b"BTC USD")).unwrap_err(),
            FeedsError::InvalidSymbol.into()
        );
        let mut gap = padded(b"BTC");
        gap[5] = b'X';
        assert_eq!(
            check_symbol(&gap).unwrap_err(),
            FeedsError::InvalidSymbol.into()
        );
    }
}
