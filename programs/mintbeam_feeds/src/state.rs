use anchor_lang::prelude::*;

use crate::constants::SYMBOL_LEN;

/// Where a feed's price comes from. The owning oracle program follows from the
/// kind and is compiled in, so a registrar cannot point a feed at a look-alike.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub enum PriceSourceKind {
    /// TEST DOUBLE: an account of the `mock_oracle` program. Local tests only.
    MockOracle,
    /// Pyth Core pull: a `PriceUpdateV2` account of the Solana receiver.
    PythPull,
    /// Authenticated DEX marginal spot; never accepted for round observations.
    DexPoolSpot,
}

/// The source kind plus the oracle's identifier of the asset pair.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub struct PriceSource {
    pub kind: PriceSourceKind,
    /// Pyth feed id for majors, e.g. BTC/USD `e62df6c8…5b43`.
    pub feed_id: [u8; 32],
}

/// Acceptance limits fixed at registration.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub struct FeedLimits {
    /// `read_price` rejects prices older than this.
    pub max_price_age_secs: u32,
    /// An observation for boundary T needs `publish_time - T <= max_boundary_lag_secs`.
    pub max_boundary_lag_secs: u32,
    /// Reject when `conf > price * max_confidence_bps / 10_000` (50 = 0.5%).
    pub max_confidence_bps: u16,
}

/// One registered price reference. PDA `["feed", authority, symbol]`.
#[account]
#[derive(InitSpace)]
pub struct FeedConfig {
    pub authority: Pubkey,
    pub symbol: [u8; SYMBOL_LEN],
    pub source: PriceSource,
    pub limits: FeedLimits,
    pub bump: u8,
    /// Canonical underlying mint, derived from an audited Pyth binding for majors.
    pub asset_mint: Pubkey,
    pub dex: Option<crate::pool_source::DexFeedConfig>,
}

impl FeedConfig {
    /// The symbol without its zero padding, e.g. `"BTC/USD"`.
    /// Registration guarantees printable ASCII, so this never fails in practice.
    ///
    /// Example: `msg!("feed {}", feed.symbol_str())` logs `feed BTC/USD`.
    pub fn symbol_str(&self) -> &str {
        symbol_text(&self.symbol)
    }
}

/// Text of a zero-padded symbol. Example: `symbol_text(b"SOL/USD\0\0...") == "SOL/USD"`.
pub fn symbol_text(symbol: &[u8; SYMBOL_LEN]) -> &str {
    let len = symbol.iter().position(|b| *b == 0).unwrap_or(SYMBOL_LEN);
    core::str::from_utf8(&symbol[..len]).unwrap_or("")
}

/// A price as the oracle published it. Returned by `read_price` and
/// `record_observation`, and stored in observations and rounds.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub struct ObservedPrice {
    pub price: i64,
    pub conf: u64,
    pub expo: i32,
    pub publish_time: i64,
    pub prev_publish_time: i64,
}

/// The accepted price for one boundary of one feed. Written once.
/// PDA `["observation", feed, boundary_ts]`.
#[account]
#[derive(InitSpace)]
pub struct PriceObservation {
    pub feed: Pubkey,
    pub boundary_ts: i64,
    pub price: ObservedPrice,
    pub recorded_at: i64,
    pub bump: u8,
    /// Paid the rent; `close_observation` returns it here.
    pub rent_payer: Pubkey,
    /// Signed the first recording and alone may close the observation. It decides
    /// when nothing depends on it any more (`mintbeam_predict` signs with a series PDA).
    pub close_authority: Pubkey,
}

impl PriceObservation {
    /// True once a price was stored; a fresh `init_if_needed` account is all zeros.
    ///
    /// Example: `if observation.is_recorded() { return Ok(observation.price); }`.
    pub fn is_recorded(&self) -> bool {
        self.feed != Pubkey::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn padded(text: &str) -> [u8; SYMBOL_LEN] {
        let mut symbol = [0u8; SYMBOL_LEN];
        symbol[..text.len()].copy_from_slice(text.as_bytes());
        symbol
    }

    #[test]
    fn symbol_text_trims_padding() {
        assert_eq!(symbol_text(&padded("BTC/USD")), "BTC/USD");
    }

    #[test]
    fn symbol_text_keeps_a_full_width_symbol() {
        assert_eq!(symbol_text(&padded("ABCDEFGHIJKLMNOP")), "ABCDEFGHIJKLMNOP");
    }

    #[test]
    fn observation_is_recorded_only_with_a_feed() {
        let price = ObservedPrice {
            price: 1,
            conf: 0,
            expo: 0,
            publish_time: 1,
            prev_publish_time: 0,
        };
        let mut observation = PriceObservation {
            feed: Pubkey::default(),
            boundary_ts: 0,
            price,
            recorded_at: 0,
            bump: 0,
            rent_payer: Pubkey::default(),
            close_authority: Pubkey::default(),
        };
        assert!(!observation.is_recorded());
        observation.feed = Pubkey::new_unique();
        assert!(observation.is_recorded());
    }

    #[test]
    fn feed_config_symbol_str_uses_symbol_text() {
        let config = FeedConfig {
            authority: Pubkey::default(),
            symbol: padded("ETH/USD"),
            source: PriceSource {
                kind: PriceSourceKind::PythPull,
                feed_id: [0; 32],
            },
            limits: FeedLimits {
                max_price_age_secs: 1,
                max_boundary_lag_secs: 1,
                max_confidence_bps: 1,
            },
            bump: 0,
            asset_mint: Pubkey::default(),
            dex: None,
        };
        assert_eq!(config.symbol_str(), "ETH/USD");
    }
}
