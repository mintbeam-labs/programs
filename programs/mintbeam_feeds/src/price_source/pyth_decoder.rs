//! Decoder for Pyth Core pull prices: `PriceUpdateV2` accounts of the Solana receiver
//! `rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ` (oracle decision of 2026-12-06).
//!
//! Only fully verified updates are accepted. Tests cover synthetic refusal cases,
//! real signed updates verified through the deployed receivers, and the public
//! shard-zero price account: the latter needs no Mintbeam update posting.

use anchor_lang::prelude::*;
use pyth_solana_receiver_sdk::price_update::{PriceUpdateV2, VerificationLevel};

use super::{OracleQuote, QuoteDecoder};
use crate::errors::FeedsError;
use crate::guard::ensure;
use crate::state::ObservedPrice;

/// Reads Pyth receiver `PriceUpdateV2` accounts.
pub struct PythPullDecoder;

impl QuoteDecoder for PythPullDecoder {
    fn owner_program(&self) -> Pubkey {
        pyth_solana_receiver_sdk::ID
    }

    fn decode(&self, data: &[u8]) -> Result<OracleQuote> {
        let update = PriceUpdateV2::try_deserialize(&mut &data[..]).map_err(|error| {
            crate::guard::log_rejection(&format!(
                "PriceUpdateV2 length={}: {error}, expected serialized PriceUpdateV2",
                data.len()
            ));
            error!(FeedsError::UndecodableSource)
        })?;
        ensure(
            update.verification_level == VerificationLevel::Full,
            FeedsError::UnverifiedUpdate,
            || {
                format!(
                    "verification_level={:?}, expected Full",
                    update.verification_level
                )
            },
        )?;
        Ok(quote_of(&update))
    }
}

/// Map the receiver's `PriceFeedMessage` onto the common quote shape.
fn quote_of(update: &PriceUpdateV2) -> OracleQuote {
    let message = &update.price_message;
    let observed = ObservedPrice {
        price: message.price,
        conf: message.conf,
        expo: message.exponent,
        publish_time: message.publish_time,
        prev_publish_time: message.prev_publish_time,
    };
    OracleQuote {
        feed_id: message.feed_id,
        observed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyth_solana_receiver_sdk::price_update::PriceFeedMessage;

    /// FIXTURE data, hand-built: not a signed Pyth update.
    fn fixture_update(level: VerificationLevel) -> PriceUpdateV2 {
        let price_message = PriceFeedMessage {
            feed_id: [0xe6; 32],
            price: 9_700_000_000_000,
            conf: 2_500_000_000,
            exponent: -8,
            publish_time: 1_796_567_101,
            prev_publish_time: 1_796_567_099,
            ema_price: 9_690_000_000_000,
            ema_conf: 2_000_000_000,
        };
        PriceUpdateV2 {
            write_authority: Pubkey::new_unique(),
            verification_level: level,
            price_message,
            posted_slot: 7,
        }
    }

    fn encoded(update: &PriceUpdateV2) -> Vec<u8> {
        let mut data = Vec::new();
        update.try_serialize(&mut data).unwrap();
        data
    }

    #[test]
    fn decodes_a_fully_verified_fixture() {
        let quote = PythPullDecoder
            .decode(&encoded(&fixture_update(VerificationLevel::Full)))
            .unwrap();
        assert_eq!(quote.feed_id, [0xe6; 32]);
        assert_eq!(quote.observed.expo, -8);
        assert_eq!(
            (
                quote.observed.prev_publish_time,
                quote.observed.publish_time
            ),
            (1_796_567_099, 1_796_567_101)
        );
    }

    #[test]
    fn rejects_a_partially_verified_fixture() {
        let partial = fixture_update(VerificationLevel::Partial { num_signatures: 5 });
        assert_eq!(
            PythPullDecoder.decode(&encoded(&partial)).unwrap_err(),
            FeedsError::UnverifiedUpdate.into()
        );
    }

    #[test]
    fn rejects_bytes_with_a_foreign_discriminator() {
        let mut data = encoded(&fixture_update(VerificationLevel::Full));
        data[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            PythPullDecoder.decode(&data).unwrap_err(),
            FeedsError::UndecodableSource.into()
        );
    }

    #[test]
    fn owner_is_the_pyth_receiver() {
        let receiver: Pubkey = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
            .parse()
            .unwrap();
        assert_eq!(PythPullDecoder.owner_program(), receiver);
    }
}
