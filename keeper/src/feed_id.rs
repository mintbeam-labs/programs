//! Pyth feed identifiers (32 bytes, written as 64 hex characters).

use std::fmt;

/// A Pyth price feed id, e.g. BTC/USD `e62df6c8…415b43`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeedId(pub [u8; 32]);

impl FeedId {
    /// Parse 64 hex characters, with or without a `0x` prefix.
    ///
    /// Example: `FeedId::from_hex("e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43")?`.
    pub fn from_hex(text: &str) -> Result<Self, String> {
        let digits = text.strip_prefix("0x").unwrap_or(text);
        let bytes = hex::decode(digits)
            .map_err(|e| format!("feed id {text:?}: {e}, expected 64 hex chars"))?;
        let id: [u8; 32] = bytes
            .try_into()
            .map_err(|b: Vec<u8>| format!("feed id {text:?} has {} bytes, expected 32", b.len()))?;
        Ok(FeedId(id))
    }

    /// Lower-case hex without prefix, as Hermes writes it.
    ///
    /// Example: `assert_eq!(FeedId([0; 32]).to_hex().len(), 64);`
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

impl fmt::Debug for FeedId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FeedId({})", self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BTC: &str = "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43";

    #[test]
    fn hex_round_trips_with_and_without_prefix() {
        let plain = FeedId::from_hex(BTC).unwrap();
        assert_eq!(FeedId::from_hex(&format!("0x{BTC}")).unwrap(), plain);
        assert_eq!(plain.to_hex(), BTC);
    }

    #[test]
    fn wrong_length_is_refused_with_the_length() {
        let error = FeedId::from_hex("abcd").unwrap_err();
        assert!(error.contains("has 2 bytes, expected 32"), "{error}");
    }

    #[test]
    fn non_hex_is_refused() {
        assert!(FeedId::from_hex(&"zz".repeat(32)).is_err());
    }
}
