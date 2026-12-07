/// Seed prefix of `FeedConfig`: `["feed", authority, symbol]`.
pub const FEED_SEED: &[u8] = b"feed";
/// Seed prefix of `PriceObservation`: `["observation", feed, boundary_ts_le]`.
pub const OBSERVATION_SEED: &[u8] = b"observation";

/// Bytes reserved for a feed symbol such as `BTC/USD`.
pub const SYMBOL_LEN: usize = 16;

/// Upper bound of `max_price_age_secs` for plain reads.
pub const MAX_PRICE_AGE_LIMIT_SECS: u32 = 3_600;
/// Upper bound of `max_boundary_lag_secs`. Five seconds is the first value used.
pub const MAX_BOUNDARY_LAG_LIMIT_SECS: u32 = 60;
/// Confidence is expressed in basis points of the price (50 = 0.5%).
pub const BPS_DENOMINATOR: u16 = 10_000;
