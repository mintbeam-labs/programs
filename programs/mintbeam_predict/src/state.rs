use anchor_lang::prelude::*;
use mintbeam_feeds::ObservedPrice;

/// Arguments of `create_series`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeriesParams {
    /// Window length in seconds; 300 for the first product.
    pub window_secs: u32,
    /// Passed to the AMM: 0 = its 50/50 default, else 100..=9900.
    pub initial_price_bps: u16,
    pub max_open_ahead_secs: u32,
    /// Observations may arrive until `end_ts + void_grace_secs`; then Void.
    pub void_grace_secs: u32,
    /// A resolved round and its observations may be closed `retention_secs` after
    /// resolution; at least `window_secs + void_grace_secs`, so no neighbour still captures.
    pub retention_secs: u32,
    /// Key allowed to open rounds.
    pub keeper: Pubkey,
}

/// Rounds of one feed with one window length. PDA `["series", admin, feed, window_secs]`.
#[account]
#[derive(InitSpace)]
pub struct RoundSeries {
    pub admin: Pubkey,
    pub keeper: Pubkey,
    /// Pinned `mintbeam_feeds::FeedConfig`.
    pub feed: Pubkey,
    pub collateral_mint: Pubkey,
    pub window_secs: u32,
    pub initial_price_bps: u16,
    pub max_open_ahead_secs: u32,
    pub void_grace_secs: u32,
    pub retention_secs: u32,
    /// Collateral token account that receives withdrawn creator fees. Fixed at creation.
    pub fee_destination: Pubkey,
    pub bump: u8,
    /// Bump of the market authority PDA `["market_authority", series]`.
    pub authority_bump: u8,
}

/// Signer seeds of the market authority PDA of `series`.
///
/// Example: `let bump = [series.authority_bump]; let seeds = market_authority_seeds(&key, &bump);`
pub fn market_authority_seeds<'a>(series: &'a Pubkey, bump: &'a [u8; 1]) -> [&'a [u8]; 3] {
    [
        crate::constants::MARKET_AUTHORITY_SEED,
        series.as_ref(),
        bump,
    ]
}

/// What a round's prices showed. Up resolves the AMM market YES; the rest NO.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub enum RoundOutcome {
    Pending,
    Up,
    Down,
    Tie,
    Void,
}

/// Which end of the window an observation belongs to.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundBoundary {
    Open,
    Close,
}

/// An accepted observation, copied from `mintbeam_feeds` with its address.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq, InitSpace)]
pub struct CapturedObservation {
    pub observation: Pubkey,
    pub price: ObservedPrice,
}

/// One Up/Down round and the AMM market it controls. PDA `["round", series, start_ts]`.
#[account]
#[derive(InitSpace)]
pub struct RoundWindow {
    pub series: Pubkey,
    pub feed: Pubkey,
    pub start_ts: i64,
    pub end_ts: i64,
    pub amm_market: Pubkey,
    pub amm_market_id: u64,
    pub open: Option<CapturedObservation>,
    pub close: Option<CapturedObservation>,
    pub outcome: RoundOutcome,
    pub resolved_at: i64,
    pub bump: u8,
    /// Paid this account's rent in `open_round`; `close_round` returns it here.
    pub rent_payer: Pubkey,
}

impl RoundWindow {
    /// Scheduled timestamp of `boundary`.
    ///
    /// Example: `round.boundary_ts(RoundBoundary::Close) == round.end_ts`.
    pub fn boundary_ts(&self, boundary: RoundBoundary) -> i64 {
        match boundary {
            RoundBoundary::Open => self.start_ts,
            RoundBoundary::Close => self.end_ts,
        }
    }

    /// Observation slot of `boundary`.
    ///
    /// Example: `round.captured(RoundBoundary::Open).is_none()` before the open is captured.
    pub fn captured(&self, boundary: RoundBoundary) -> Option<&CapturedObservation> {
        match boundary {
            RoundBoundary::Open => self.open.as_ref(),
            RoundBoundary::Close => self.close.as_ref(),
        }
    }

    /// Store the observation of `boundary`.
    ///
    /// Example: `round.store_capture(RoundBoundary::Open, CapturedObservation { observation, price })`.
    pub fn store_capture(&mut self, boundary: RoundBoundary, capture: CapturedObservation) {
        match boundary {
            RoundBoundary::Open => self.open = Some(capture),
            RoundBoundary::Close => self.close = Some(capture),
        }
    }
}

/// A round from 600 to 900 with the given observations and outcome, for unit tests.
///
/// Example: `test_round(None, None, RoundOutcome::Pending)`.
#[cfg(test)]
pub(crate) fn test_round(
    open: Option<CapturedObservation>,
    close: Option<CapturedObservation>,
    outcome: RoundOutcome,
) -> RoundWindow {
    RoundWindow {
        series: Pubkey::default(),
        feed: Pubkey::default(),
        start_ts: 600,
        end_ts: 900,
        amm_market: Pubkey::default(),
        amm_market_id: 0,
        open,
        close,
        outcome,
        resolved_at: 0,
        bump: 0,
        rent_payer: Pubkey::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_round() -> RoundWindow {
        test_round(None, None, RoundOutcome::Pending)
    }

    fn capture(price: i64) -> CapturedObservation {
        let price = ObservedPrice {
            price,
            conf: 0,
            expo: 0,
            publish_time: 1,
            prev_publish_time: 0,
        };
        CapturedObservation {
            observation: Pubkey::new_unique(),
            price,
        }
    }

    #[test]
    fn boundary_ts_maps_open_to_start_and_close_to_end() {
        let round = blank_round();
        assert_eq!(round.boundary_ts(RoundBoundary::Open), 600);
        assert_eq!(round.boundary_ts(RoundBoundary::Close), 900);
    }

    #[test]
    fn store_capture_fills_only_the_named_slot() {
        let mut round = blank_round();
        let open = capture(5);
        round.store_capture(RoundBoundary::Open, open);
        assert_eq!(round.captured(RoundBoundary::Open), Some(&open));
        assert_eq!(round.captured(RoundBoundary::Close), None);
    }

    #[test]
    fn market_authority_seeds_are_prefix_series_bump() {
        let series = Pubkey::new_unique();
        let bump = [254u8];
        let seeds = market_authority_seeds(&series, &bump);
        assert_eq!(
            seeds,
            [b"market_authority".as_ref(), series.as_ref(), &[254u8][..]]
        );
    }
}
