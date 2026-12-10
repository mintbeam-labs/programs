//! What each major's Pyth push account (shard 0) holds on the target cluster, judged by
//! the same rule `read_price` applies (`quote_rules::validate_for_read`) at the cluster's
//! own clock: age against 60 s, confidence against 50 bps. Shown in the plan, so a stale
//! account is known before anything is sent instead of discovered as a failed read.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::price_source::{quote_from_parts, PythPullDecoder};
use mintbeam_feeds::quote_rules::validate_for_read;
use mintbeam_feeds::{ObservedPrice, PriceSource, PriceSourceKind};
use serde_json::{json, Value};

use crate::chain::SolanaRpc;
use crate::config::{Asset, FEED_LIMITS};
use crate::feed_id::FeedId;
use crate::pool_addresses::push_price_address_of;
use crate::pool_output::price_json;

/// One major's Pyth account and its decoded price, or why it could not be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MajorPriceState {
    pub symbol: &'static str,
    pub account: Pubkey,
    pub observed: Result<ObservedPrice, String>,
}

/// The shard-zero push account of `asset` and what it holds now.
///
/// Example: `major_price_state(&rpc, &ASSETS[0])?.observed?.price`.
pub fn major_price_state(rpc: &dyn SolanaRpc, asset: &Asset) -> Result<MajorPriceState, String> {
    let feed_id = FeedId::from_hex(asset.pyth_feed_id)?.0;
    let account = push_price_address_of(&feed_id);
    Ok(MajorPriceState {
        symbol: asset.symbol,
        account,
        observed: decode_major(rpc, &account, feed_id)?,
    })
}

/// `Err` from the RPC aborts; a missing or undecodable account is part of the state.
fn decode_major(
    rpc: &dyn SolanaRpc,
    account: &Pubkey,
    feed_id: [u8; 32],
) -> Result<Result<ObservedPrice, String>, String> {
    let found = rpc.accounts(&[*account]).map_err(|e| e.to_string())?;
    let Some(Some(found)) = found.into_iter().next() else {
        return Ok(Err(format!(
            "{account} absent, expected a Pyth PriceUpdateV2 account"
        )));
    };
    let source = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id,
    };
    Ok(
        quote_from_parts(&PythPullDecoder, &source, &found.owner, &found.data)
            .map(|quote| quote.observed)
            .map_err(|e| format!("{account}: {e}")),
    )
}

/// `conf / price` in basis points, rounded up; `None` for a price that is not positive.
///
/// Example: `confidence_bps(&observed) <= Some(50)`.
pub fn confidence_bps(observed: &ObservedPrice) -> Option<u64> {
    let price = u64::try_from(observed.price)
        .ok()
        .filter(|price| *price > 0)?;
    let scaled = u128::from(observed.conf) * 10_000;
    Some(scaled.div_ceil(u128::from(price)) as u64)
}

/// The state at cluster time `now`: price, age, confidence and what `read_price` would say.
///
/// Example: `price_state_json(&state, clock.unix_now()?)["readable"]`.
pub fn price_state_json(state: &MajorPriceState, now: i64) -> Value {
    let base = json!({"symbol": state.symbol, "price_account": state.account.to_string()});
    let observed = match &state.observed {
        Ok(observed) => observed,
        Err(error) => return merged(base, json!({"readable": false, "refusal": error})),
    };
    let verdict = validate_for_read(observed, &FEED_LIMITS, now).err();
    merged(
        base,
        json!({"price": price_json(*observed), "age_secs": now - observed.publish_time,
            "confidence_bps": confidence_bps(observed), "readable": verdict.is_none(),
            "refusal": verdict.map(|error| error.to_string())}),
    )
}

fn merged(mut base: Value, extra: Value) -> Value {
    if let (Some(target), Value::Object(fields)) = (base.as_object_mut(), extra) {
        target.extend(fields);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::FakeSolanaRpc;
    use crate::chain::ChainAccount;
    use crate::config::ASSETS;

    fn observed(price: i64, conf: u64, publish_time: i64) -> ObservedPrice {
        ObservedPrice {
            price,
            conf,
            expo: -8,
            publish_time,
            prev_publish_time: publish_time - 1,
        }
    }

    fn state(observed: Result<ObservedPrice, String>) -> MajorPriceState {
        MajorPriceState {
            symbol: "SOL/USD",
            account: Pubkey::new_unique(),
            observed,
        }
    }

    #[test]
    fn confidence_is_rounded_up_in_basis_points() {
        assert_eq!(confidence_bps(&observed(10_000, 50, 0)), Some(50));
        assert_eq!(confidence_bps(&observed(10_000, 51, 0)), Some(51));
        assert_eq!(confidence_bps(&observed(30_000, 1, 0)), Some(1));
        assert_eq!(confidence_bps(&observed(0, 1, 0)), None);
    }

    #[test]
    fn a_fresh_narrow_price_is_readable_and_a_stale_one_says_why() {
        let fresh = price_state_json(
            &state(Ok(observed(13_000_000_000, 6_500_000, 1_000))),
            1_030,
        );
        assert_eq!(fresh["readable"], true, "{fresh}");
        assert_eq!(fresh["age_secs"], 30);
        assert_eq!(fresh["confidence_bps"], 5);
        let stale = price_state_json(
            &state(Ok(observed(13_000_000_000, 6_500_000, 1_000))),
            1_061,
        );
        assert_eq!(stale["readable"], false);
        assert!(
            stale["refusal"].as_str().unwrap().contains("Stale"),
            "{stale}"
        );
        let wide = price_state_json(&state(Ok(observed(10_000, 51, 1_000))), 1_000);
        assert!(
            wide["refusal"].as_str().unwrap().contains("Confidence"),
            "{wide}"
        );
    }

    #[test]
    fn a_missing_or_foreign_account_is_part_of_the_state() {
        let rpc = FakeSolanaRpc::default();
        let missing = major_price_state(&rpc, &ASSETS[0]).unwrap();
        assert!(missing.observed.unwrap_err().contains("absent"));
        let account = missing.account;
        let foreign = ChainAccount {
            lamports: 1,
            owner: Pubkey::new_unique(),
            data: vec![0; 134],
        };
        rpc.put(account, foreign);
        let refused = major_price_state(&rpc, &ASSETS[0]).unwrap();
        assert!(refused.observed.is_err());
        let shown = price_state_json(&refused, 0);
        assert_eq!(shown["readable"], false);
        assert_eq!(shown["price_account"], account.to_string());
    }
}
