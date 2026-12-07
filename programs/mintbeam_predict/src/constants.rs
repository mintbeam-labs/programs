/// Seed prefix of `RoundSeries`: `["series", admin, feed, window_secs_le]`.
pub const SERIES_SEED: &[u8] = b"series";
/// Seed prefix of `RoundWindow`: `["round", series, start_ts_le]`.
pub const ROUND_SEED: &[u8] = b"round";
/// Seed prefix of the per-series AMM market authority: `["market_authority", series]`.
pub const MARKET_AUTHORITY_SEED: &[u8] = b"market_authority";

/// Mirror of the pm-AMM rule `end_ts > now + MIN_DURATION_SECS` (300) in
/// `anchor/programs/pm_amm/src/instructions/initialize_market.rs`, commit d5b407b,
/// checked here first so a late `open_round` fails with a named error.
pub const AMM_MIN_DURATION_SECS: i64 = 300;
/// pm-AMM accepts `initial_price_bps` of 0 (50/50) or 100..=9900 (same file).
pub const AMM_MIN_PRICE_BPS: u16 = 100;
pub const AMM_MAX_PRICE_BPS: u16 = 9_900;

/// Window length bounds. 300 s is the first value used.
pub const MIN_WINDOW_SECS: u32 = 60;
pub const MAX_WINDOW_SECS: u32 = 86_400;
/// How far ahead a round may be opened (the product shows about ten windows).
pub const MAX_OPEN_AHEAD_LIMIT_SECS: u32 = 7 * 86_400;
/// Longest delay after a round's end during which observations may still arrive.
pub const MAX_VOID_GRACE_SECS: u32 = 86_400;
/// Longest wait after resolution before a round and its observations may be closed.
pub const MAX_RETENTION_SECS: u32 = 30 * 86_400;
