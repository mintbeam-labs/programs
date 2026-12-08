//! Whether a tick may open (and seed) new rounds. Three things can pause it: demand (when
//! a demand URL is set), the most rounds opened in any rolling 24 hours, and a floor under
//! the payer's balance. Settling what exists never pauses. A pure function: the caller
//! gathers the facts and logs the outcome ([`crate::open_control`]).

use serde_json::{json, Value};

use crate::demand_answer::DemandVerdict;
use crate::round_planner::OpenAllowance;

/// 24 five-minute rounds are two hours of play, about 0.7 SOL a day at the 0.029 SOL an
/// open costs on devnet: a forgotten keeper stays cheap.
pub const DEFAULT_MAX_OPENS_PER_DAY: u32 = 24;
/// 0.25 SOL: far more than settling the rounds in flight needs (fees, and posting rent
/// that comes back), and it stops a forgotten keeper well before the faucet is needed.
pub const DEFAULT_BALANCE_FLOOR_LAMPORTS: u64 = 250_000_000;

/// The spending limits of `run`, in every mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpendingBounds {
    pub max_opens_per_day: u32,
    /// The payer's balance never drops below this through an open.
    pub balance_floor_lamports: u64,
}

/// What the gate reads at one tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateFacts {
    /// `None` without a demand URL: always wanted, as before demand mode.
    pub demand: Option<DemandVerdict>,
    pub opened_in_day: u32,
    pub payer_lamports: u64,
    /// Upper bound of what one open takes from the payer (`PlanLimits::open_cost`).
    pub open_cost: u64,
}

/// Why opening is paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPause {
    Demand(DemandVerdict),
    DailyCap {
        opened: u32,
        max: u32,
    },
    BalanceFloor {
        payer: u64,
        floor: u64,
        open_cost: u64,
    },
}

impl OpenPause {
    /// A short stable name for logs, such as `demand:expired` or `daily_cap`.
    ///
    /// Example: `OpenPause::DailyCap { opened: 24, max: 24 }.kind() == "daily_cap"`.
    pub fn kind(&self) -> String {
        match self {
            OpenPause::Demand(verdict) => format!("demand:{}", verdict.kind()),
            OpenPause::DailyCap { .. } => "daily_cap".into(),
            OpenPause::BalanceFloor { .. } => "balance_floor".into(),
        }
    }

    /// One sentence with the numbers that decided it.
    ///
    /// Example: `pause.describe()`.
    pub fn describe(&self) -> String {
        match self {
            OpenPause::Demand(verdict) => format!("not opening: {}", verdict.describe()),
            OpenPause::DailyCap { opened, max } => format!(
                "not opening: {opened} rounds opened in the last 24 h, expected fewer than {max}"
            ),
            OpenPause::BalanceFloor { payer, floor, open_cost } => format!(
                "not opening: payer holds {payer} lamports, expected at least floor {floor} + open cost {open_cost}"
            ),
        }
    }

    /// The numbers as JSON, for the log line's `measured` field.
    ///
    /// Example: `pause.measured()["floor_lamports"]`.
    pub fn measured(&self) -> Value {
        match self {
            OpenPause::Demand(DemandVerdict::Expired { until_ms }) => {
                json!({ "wanted_until_ms": until_ms })
            }
            OpenPause::Demand(DemandVerdict::HttpStatus(code)) => json!({ "http_status": code }),
            OpenPause::Demand(_) => json!({}),
            OpenPause::DailyCap { opened, max } => {
                json!({ "opened_in_day": opened, "max_opens_per_day": max })
            }
            OpenPause::BalanceFloor {
                payer,
                floor,
                open_cost,
            } => json!({
                "payer_lamports": payer, "floor_lamports": floor, "open_cost_lamports": open_cost
            }),
        }
    }
}

/// How many rounds this tick may open, or why none. Demand is checked first, then the
/// daily cap, then the floor; the allowance is the smaller of what the cap and the
/// balance above the floor leave.
///
/// Example: `open_allowance(&facts, &bounds).unwrap_or(OpenAllowance::SETTLE_ONLY)`.
pub fn open_allowance(
    facts: &GateFacts,
    bounds: &SpendingBounds,
) -> Result<OpenAllowance, OpenPause> {
    if let Some(verdict) = facts.demand.as_ref().filter(|v| !v.is_wanted()) {
        return Err(OpenPause::Demand(verdict.clone()));
    }
    let left = bounds.max_opens_per_day.saturating_sub(facts.opened_in_day);
    if left == 0 {
        let (opened, max) = (facts.opened_in_day, bounds.max_opens_per_day);
        return Err(OpenPause::DailyCap { opened, max });
    }
    let opens = left.min(affordable_opens(facts, bounds)?);
    Ok(OpenAllowance { opens, seeds: true })
}

/// Opens the payer can pay for without dropping below the floor, or the floor's pause.
fn affordable_opens(facts: &GateFacts, bounds: &SpendingBounds) -> Result<u32, OpenPause> {
    let spare = facts
        .payer_lamports
        .saturating_sub(bounds.balance_floor_lamports);
    match spare / facts.open_cost.max(1) {
        0 => Err(OpenPause::BalanceFloor {
            payer: facts.payer_lamports,
            floor: bounds.balance_floor_lamports,
            open_cost: facts.open_cost,
        }),
        affordable => Ok(u32::try_from(affordable).unwrap_or(u32::MAX)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOL: u64 = 1_000_000_000;

    fn bounds() -> SpendingBounds {
        SpendingBounds {
            max_opens_per_day: 24,
            balance_floor_lamports: SOL / 4,
        }
    }

    fn facts() -> GateFacts {
        GateFacts {
            demand: None,
            opened_in_day: 0,
            payer_lamports: SOL,
            open_cost: 30_000_000,
        }
    }

    #[test]
    fn without_demand_mode_only_the_bounds_limit_opening() {
        let allowance = open_allowance(&facts(), &bounds()).unwrap();
        assert_eq!(
            allowance,
            OpenAllowance {
                opens: 24,
                seeds: true
            }
        );
    }

    #[test]
    fn a_series_not_wanted_opens_nothing_whatever_the_bounds() {
        let facts = GateFacts {
            demand: Some(DemandVerdict::NotListed),
            ..facts()
        };
        let pause = open_allowance(&facts, &bounds()).unwrap_err();
        assert_eq!(pause.kind(), "demand:not_listed");
        let wanted = GateFacts {
            demand: Some(DemandVerdict::Wanted { until_ms: 1 }),
            ..facts
        };
        assert!(open_allowance(&wanted, &bounds()).is_ok());
    }

    #[test]
    fn the_daily_cap_bites_at_its_maximum_and_limits_below_it() {
        let at_cap = GateFacts {
            opened_in_day: 24,
            ..facts()
        };
        let pause = open_allowance(&at_cap, &bounds()).unwrap_err();
        assert_eq!(
            pause,
            OpenPause::DailyCap {
                opened: 24,
                max: 24
            }
        );
        assert!(pause
            .describe()
            .contains("24 rounds opened in the last 24 h"));
        let one_left = GateFacts {
            opened_in_day: 23,
            ..facts()
        };
        assert_eq!(open_allowance(&one_left, &bounds()).unwrap().opens, 1);
    }

    #[test]
    fn the_floor_bites_when_an_open_would_cross_it() {
        let short = GateFacts {
            payer_lamports: SOL / 4 + 29_999_999,
            ..facts()
        };
        let pause = open_allowance(&short, &bounds()).unwrap_err();
        assert_eq!(pause.kind(), "balance_floor");
        assert_eq!(pause.measured()["floor_lamports"], SOL / 4);
        let two = GateFacts {
            payer_lamports: SOL / 4 + 60_000_000,
            ..facts()
        };
        assert_eq!(open_allowance(&two, &bounds()).unwrap().opens, 2);
    }

    #[test]
    fn pauses_describe_their_numbers() {
        let pause = OpenPause::Demand(DemandVerdict::HttpStatus(503));
        assert_eq!(pause.measured()["http_status"], 503);
        assert!(pause
            .describe()
            .starts_with("not opening: demand URL answered HTTP 503"));
    }
}
