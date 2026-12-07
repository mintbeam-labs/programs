//! Decoder for the TEST DOUBLE oracle (`mock_oracle`). Local tests only.

use anchor_lang::prelude::*;
use mock_oracle::MockPriceFeed;

use super::{OracleQuote, QuoteDecoder};
use crate::errors::FeedsError;
use crate::state::ObservedPrice;

/// Reads `mock_oracle::MockPriceFeed` accounts.
pub struct MockOracleDecoder;

impl QuoteDecoder for MockOracleDecoder {
    fn owner_program(&self) -> Pubkey {
        mock_oracle::ID
    }

    fn decode(&self, data: &[u8]) -> Result<OracleQuote> {
        let feed = MockPriceFeed::try_deserialize(&mut &data[..]).map_err(|error| {
            msg!(
                "mock feed data of {} bytes did not decode: {error}",
                data.len()
            );
            error!(FeedsError::UndecodableSource)
        })?;
        Ok(quote_of(&feed))
    }
}

/// Map the mock account's fields onto the common quote shape.
fn quote_of(feed: &MockPriceFeed) -> OracleQuote {
    let observed = ObservedPrice {
        price: feed.price,
        conf: feed.conf,
        expo: feed.expo,
        publish_time: feed.publish_time,
        prev_publish_time: feed.prev_publish_time,
    };
    OracleQuote {
        feed_id: feed.feed_id,
        observed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_feed() -> MockPriceFeed {
        MockPriceFeed {
            authority: Pubkey::new_unique(),
            feed_id: [3; 32],
            price: 9_700_000_000_000,
            conf: 1_000_000,
            expo: -8,
            publish_time: 1_796_567_101,
            prev_publish_time: 1_796_567_099,
            bump: 255,
        }
    }

    fn encoded(feed: &MockPriceFeed) -> Vec<u8> {
        let mut data = Vec::new();
        feed.try_serialize(&mut data).unwrap();
        data
    }

    #[test]
    fn decodes_every_price_field() {
        let feed = sample_feed();
        let quote = MockOracleDecoder.decode(&encoded(&feed)).unwrap();
        assert_eq!(quote, quote_of(&feed));
        assert_eq!(quote.observed.prev_publish_time, 1_796_567_099);
    }

    #[test]
    fn rejects_data_without_the_account_discriminator() {
        let mut data = encoded(&sample_feed());
        data[0] ^= 0xff;
        assert_eq!(
            MockOracleDecoder.decode(&data).unwrap_err(),
            FeedsError::UndecodableSource.into()
        );
    }

    #[test]
    fn owner_is_the_mock_oracle_program() {
        assert_eq!(MockOracleDecoder.owner_program(), mock_oracle::ID);
    }
}
