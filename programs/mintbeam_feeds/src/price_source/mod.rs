//! The price-source interface: the only place that knows oracle account layouts.
//!
//! `QuoteDecoder` turns one oracle account into an `OracleQuote`. Instructions call
//! `load_quote`, which picks the decoder from the feed's `PriceSourceKind`, checks the
//! account owner and the feed id, and returns the quote. Adding an oracle means a new
//! decoder and one match arm in `decoder_for`; instructions and `mintbeam_predict`
//! do not change.

#[cfg(feature = "mock-oracle")]
mod mock_decoder;
mod pyth_decoder;

use anchor_lang::prelude::*;

#[cfg(feature = "mock-oracle")]
pub use mock_decoder::MockOracleDecoder;
pub use pyth_decoder::PythPullDecoder;

use crate::errors::FeedsError;
use crate::guard::ensure;
use crate::state::{ObservedPrice, PriceSource, PriceSourceKind};

/// One decoded oracle price with the oracle's identifier of the asset pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OracleQuote {
    pub feed_id: [u8; 32],
    pub observed: ObservedPrice,
}

/// Reads one oracle's account layout. Implementations must reject data they cannot
/// authenticate (wrong discriminator, partial verification), not just bad bytes.
pub trait QuoteDecoder {
    /// Program that must own the source account.
    fn owner_program(&self) -> Pubkey;
    /// Decode the raw account data.
    fn decode(&self, data: &[u8]) -> Result<OracleQuote>;
}

/// Decoder for single-account oracles; DEX reads use the multi-account `dex_read` path.
///
/// Example: `decoder_for(PriceSourceKind::PythPull)?.owner_program() == pyth_solana_receiver_sdk::ID`.
pub fn decoder_for(kind: PriceSourceKind) -> Result<&'static dyn QuoteDecoder> {
    match kind {
        PriceSourceKind::MockOracle => mock_decoder(),
        PriceSourceKind::PythPull => Ok(&PythPullDecoder),
        PriceSourceKind::DexPoolSpot => {
            crate::guard::log_rejection(&format!("source kind={kind:?}, expected single-account oracle; DEX requires pool and major references"));
            err!(FeedsError::SourceKindNotImplemented)
        }
    }
}

/// The test-double decoder, present only in builds with the `mock-oracle` feature.
#[cfg(feature = "mock-oracle")]
fn mock_decoder() -> Result<&'static dyn QuoteDecoder> {
    Ok(&MockOracleDecoder)
}

/// Release builds compile the mock out, so a mock price account can never be read.
#[cfg(not(feature = "mock-oracle"))]
fn mock_decoder() -> Result<&'static dyn QuoteDecoder> {
    msg!("source kind=MockOracle: compiled out of this build, expected PythPull");
    err!(FeedsError::SourceKindDisabled)
}

/// Authenticate and decode `data` (owned by `owner`) with an explicit decoder.
/// Split from `load_quote` so tests can inject a fake decoder.
///
/// Example: `quote_from_parts(&PythPullDecoder, &source, &account_owner, &data)?`.
pub fn quote_from_parts(
    decoder: &dyn QuoteDecoder,
    source: &PriceSource,
    owner: &Pubkey,
    data: &[u8],
) -> Result<OracleQuote> {
    check_owner(owner, &decoder.owner_program())?;
    let quote = decoder.decode(data)?;
    check_feed_id(&quote.feed_id, &source.feed_id)?;
    Ok(quote)
}

/// Only the source's own program may have written the account (anti-spoofing).
fn check_owner(owner: &Pubkey, expected: &Pubkey) -> Result<()> {
    ensure(*owner == *expected, FeedsError::WrongSourceOwner, || {
        format!("owner={owner}, expected {expected}")
    })
}

/// A genuine update for another asset must not price this feed.
fn check_feed_id(actual: &[u8; 32], expected: &[u8; 32]) -> Result<()> {
    ensure(actual == expected, FeedsError::WrongFeedId, || {
        format!("feed_id={}, expected {}", hex_of(actual), hex_of(expected))
    })
}

/// Read the quote of `account` for the feed's configured `source`.
///
/// Example: `let quote = load_quote(&ctx.accounts.feed.source, &ctx.accounts.price_source)?;`
pub fn load_quote(source: &PriceSource, account: &AccountInfo) -> Result<OracleQuote> {
    let decoder = decoder_for(source.kind)?;
    let account_bytes = account.try_borrow_data()?;
    quote_from_parts(decoder, source, account.owner, &account_bytes)
}

/// Lower-case hex of a 32-byte id, for log messages.
///
/// Example: `msg!("feed_id={}", hex_of(&quote.feed_id))`.
pub fn hex_of(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Named fake: a decoder that returns a fixed quote and claims a fixed owner.
    struct FakeQuoteDecoder {
        owner: Pubkey,
        quote: OracleQuote,
    }

    impl QuoteDecoder for FakeQuoteDecoder {
        fn owner_program(&self) -> Pubkey {
            self.owner
        }
        fn decode(&self, _data: &[u8]) -> Result<OracleQuote> {
            Ok(self.quote)
        }
    }

    const PRICE: ObservedPrice = ObservedPrice {
        price: 5,
        conf: 0,
        expo: 0,
        publish_time: 2,
        prev_publish_time: 1,
    };

    fn fake(owner: Pubkey, feed_id: [u8; 32]) -> FakeQuoteDecoder {
        FakeQuoteDecoder {
            owner,
            quote: OracleQuote {
                feed_id,
                observed: PRICE,
            },
        }
    }

    fn source(feed_id: [u8; 32]) -> PriceSource {
        PriceSource {
            kind: PriceSourceKind::MockOracle,
            feed_id,
        }
    }

    #[test]
    fn quote_from_parts_accepts_matching_owner_and_feed() {
        let owner = Pubkey::new_unique();
        let quote = quote_from_parts(&fake(owner, [7; 32]), &source([7; 32]), &owner, &[]).unwrap();
        assert_eq!(quote.observed, PRICE);
    }

    #[test]
    fn quote_from_parts_rejects_a_foreign_owner() {
        let decoder = fake(Pubkey::new_unique(), [7; 32]);
        let result = quote_from_parts(&decoder, &source([7; 32]), &Pubkey::new_unique(), &[]);
        assert_eq!(result.unwrap_err(), FeedsError::WrongSourceOwner.into());
    }

    #[test]
    fn quote_from_parts_rejects_another_feed_id() {
        let owner = Pubkey::new_unique();
        let result = quote_from_parts(&fake(owner, [8; 32]), &source([7; 32]), &owner, &[]);
        assert_eq!(result.unwrap_err(), FeedsError::WrongFeedId.into());
    }

    #[cfg(feature = "mock-oracle")]
    #[test]
    fn decoder_for_maps_the_mock_kind_to_the_mock_program_in_test_builds() {
        let decoder = decoder_for(PriceSourceKind::MockOracle).unwrap();
        assert_eq!(decoder.owner_program(), mock_oracle::ID);
    }

    #[cfg(not(feature = "mock-oracle"))]
    #[test]
    fn decoder_for_refuses_the_mock_kind_in_release_builds() {
        let result = decoder_for(PriceSourceKind::MockOracle).map(|_| ());
        assert_eq!(result.unwrap_err(), FeedsError::SourceKindDisabled.into());
    }

    #[test]
    fn decoder_for_maps_the_pyth_kind_to_the_receiver() {
        assert_eq!(
            decoder_for(PriceSourceKind::PythPull)
                .unwrap()
                .owner_program(),
            pyth_solana_receiver_sdk::ID
        );
    }

    #[test]
    fn single_account_decoder_refuses_multi_account_dex_kind() {
        let result = decoder_for(PriceSourceKind::DexPoolSpot).map(|_| ());
        assert_eq!(
            result.unwrap_err(),
            FeedsError::SourceKindNotImplemented.into()
        );
    }

    #[test]
    fn hex_of_formats_lowercase_pairs() {
        let mut id = [0u8; 32];
        id[0] = 0xe6;
        id[31] = 0x0a;
        let text = hex_of(&id);
        assert!(text.starts_with("e600") && text.ends_with("000a") && text.len() == 64);
    }
}
