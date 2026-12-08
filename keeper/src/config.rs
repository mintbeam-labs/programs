//! What the keeper runs: the assets, the series asked for on the command line, and
//! the parameters the spec fixes (`.specs/predict-programs.md`, oracle decision AD-006).

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::FeedLimits;
use mintbeam_predict::SeriesParams;

/// One asset with its Pyth Core feed id (Pyth catalogue, checked 2026-12-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub symbol: &'static str,
    pub pyth_feed_id: &'static str,
}

/// The assets `setup` registers.
pub const ASSETS: [Asset; 3] = [
    Asset {
        symbol: "BTC/USD",
        pyth_feed_id: "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43",
    },
    Asset {
        symbol: "SOL/USD",
        pyth_feed_id: "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d",
    },
    Asset {
        symbol: "ETH/USD",
        pyth_feed_id: "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace",
    },
];

/// Feed limits of the oracle decision: reads at most 60 s old, boundary lag 5 s, 0.5% confidence.
pub const FEED_LIMITS: FeedLimits = FeedLimits {
    max_price_age_secs: 60,
    max_boundary_lag_secs: 5,
    max_confidence_bps: 50,
};

/// Series parameters used by the tests and the spec's first values.
pub const VOID_GRACE_SECS: u32 = 120;
pub const MAX_OPEN_AHEAD_SECS: u32 = 3_600;
/// 0 asks the AMM for its default first price, 50/50 (decision AD-004).
pub const INITIAL_PRICE_BPS: u16 = 0;
/// The series created when the command line names none.
pub const DEFAULT_SERIES: &str = "BTC/USD:300";

/// One series to run: an asset and a window length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesSpec {
    pub asset: Asset,
    pub window_secs: u32,
}

impl SeriesSpec {
    /// `SYMBOL:WINDOW_SECS`, the series' name in logs, deployments and demand answers.
    ///
    /// Example: `parse_series_spec("BTC/USD:300")?.label() == "BTC/USD:300"`.
    pub fn label(&self) -> String {
        format!("{}:{}", self.asset.symbol, self.window_secs)
    }
}

/// The asset named `symbol`.
///
/// Example: `asset("BTC/USD").unwrap().pyth_feed_id`.
pub fn asset(symbol: &str) -> Option<Asset> {
    ASSETS.iter().copied().find(|asset| asset.symbol == symbol)
}

/// Parse `SYMBOL:WINDOW_SECS`, such as `BTC/USD:300`.
///
/// Example: `parse_series_spec("ETH/USD:900")?.window_secs == 900`.
pub fn parse_series_spec(text: &str) -> Result<SeriesSpec, String> {
    let shape = "expected SYMBOL:WINDOW_SECS such as BTC/USD:300";
    let (symbol, window) = text
        .split_once(':')
        .ok_or_else(|| format!("series '{text}': {shape}"))?;
    let asset = asset(symbol).ok_or_else(|| {
        let known: Vec<&str> = ASSETS.iter().map(|a| a.symbol).collect();
        format!("series '{text}': unknown asset '{symbol}', expected one of {known:?}")
    })?;
    let window_secs = window
        .parse::<u32>()
        .map_err(|_| format!("series '{text}': window '{window}' is not a number of seconds"))?;
    Ok(SeriesSpec { asset, window_secs })
}

/// On-chain parameters of a series: the shortest retention the program allows
/// (`window + grace`), so finished rounds give their rent back as soon as possible.
///
/// Example: `series_params(&spec, &keeper).retention_secs == 420` for 300 s windows.
pub fn series_params(spec: &SeriesSpec, keeper: &Pubkey) -> SeriesParams {
    SeriesParams {
        window_secs: spec.window_secs,
        initial_price_bps: INITIAL_PRICE_BPS,
        max_open_ahead_secs: MAX_OPEN_AHEAD_SECS,
        void_grace_secs: VOID_GRACE_SECS,
        retention_secs: spec.window_secs + VOID_GRACE_SECS,
        keeper: *keeper,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_spec_names_an_asset_and_a_window() {
        let spec = parse_series_spec("SOL/USD:900").unwrap();
        assert_eq!((spec.asset.symbol, spec.window_secs), ("SOL/USD", 900));
    }

    #[test]
    fn a_label_reads_back_as_the_same_spec() {
        let spec = parse_series_spec("ETH/USD:900").unwrap();
        assert_eq!(spec.label(), "ETH/USD:900");
        assert_eq!(parse_series_spec(&spec.label()).unwrap(), spec);
    }

    #[test]
    fn bad_series_specs_name_the_offending_part() {
        assert!(parse_series_spec("BTC/USD")
            .unwrap_err()
            .contains("SYMBOL:WINDOW_SECS"));
        assert!(parse_series_spec("DOGE/USD:300")
            .unwrap_err()
            .contains("unknown asset 'DOGE/USD'"));
        assert!(parse_series_spec("BTC/USD:five")
            .unwrap_err()
            .contains("window 'five'"));
    }

    #[test]
    fn retention_is_the_shortest_the_program_allows() {
        let spec = parse_series_spec(DEFAULT_SERIES).unwrap();
        let params = series_params(&spec, &Pubkey::new_unique());
        assert_eq!(
            params.retention_secs,
            params.window_secs + params.void_grace_secs
        );
        assert_eq!(params.retention_secs, 420);
    }
}
