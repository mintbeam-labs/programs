//! Fetch the signed update for one boundary and refuse it early if the program
//! would refuse it. The rule is `mintbeam_feeds::quote_rules::validate_for_boundary`
//! itself, applied to the SIGNED price message, not to Hermes's unsigned parse.

use mintbeam_feeds::errors::FeedsError;
use mintbeam_feeds::quote_rules::validate_for_boundary;
use mintbeam_feeds::{FeedLimits, ObservedPrice};
use pythnet_sdk::messages::PriceFeedMessage;
use pythnet_sdk::wire::v1::MerklePriceUpdate;

use crate::feed_id::FeedId;
use crate::hermes_client::{FetchError, HermesClient};
use crate::hermes_response::{parse_hermes_response, HermesUpdate, ParsedPrice};
use crate::signed_payload::{split_signed_payload, SignedPayload};

/// A boundary update ready to post: the full payload, its pieces and its price.
#[derive(Clone, Debug)]
pub struct BoundaryUpdate {
    pub boundary: i64,
    pub payload: Vec<u8>,
    pub signed: SignedPayload,
    /// The Merkle update for the requested feed (what `post_update` takes).
    pub merkle_update: MerklePriceUpdate,
    /// The price as signed; this is what the program will store.
    pub observed: ObservedPrice,
    pub slot: u64,
}

/// Why the keeper will not post an update for this boundary.
#[derive(Clone, Debug)]
pub enum Refusal {
    Fetch(FetchError),
    MalformedResponse(String),
    MalformedPayload(String),
    /// The signed payload holds no message for the requested feed.
    FeedMissing {
        requested: FeedId,
    },
    /// Hermes's parse and the signed message disagree on a field.
    ParseDisagreesWithSignature {
        field: &'static str,
        parsed: i128,
        signed: i128,
    },
    /// The program's boundary rule refuses this update (offending values attached).
    BoundaryRule {
        error: FeedsError,
        boundary: i64,
        observed: ObservedPrice,
    },
}

/// Boundary-rule errors `validate_for_boundary` can return.
const BOUNDARY_RULE_ERRORS: [FeedsError; 6] = [
    FeedsError::NonPositivePrice,
    FeedsError::PublishTimeInFuture,
    FeedsError::BoundaryOutsideUpdateInterval,
    FeedsError::BoundaryLagTooLarge,
    FeedsError::ConfidenceTooWide,
    FeedsError::ArithmeticOverflow,
];

/// Fetch the update at `boundary` for `feed` and pre-check it as the program would.
///
/// Example: `let update = fetch_boundary_update(&client, &btc, round.end_ts, &limits, now)?;`
pub fn fetch_boundary_update(
    client: &dyn HermesClient,
    feed: &FeedId,
    boundary: i64,
    limits: &FeedLimits,
    now: i64,
) -> Result<BoundaryUpdate, Refusal> {
    let body = client.update_at(feed, boundary).map_err(Refusal::Fetch)?;
    let update = parse_hermes_response(&body).map_err(Refusal::MalformedResponse)?;
    let parsed = update.parsed;
    let candidate = signed_candidate(update, feed, boundary)?;
    check_parse_agrees(&parsed, &candidate.observed)?;
    check_boundary_rule(&candidate.observed, limits, boundary, now)?;
    Ok(candidate)
}

/// Split the payload and pick the requested feed's signed message and proof.
fn signed_candidate(
    update: HermesUpdate,
    feed: &FeedId,
    boundary: i64,
) -> Result<BoundaryUpdate, Refusal> {
    let signed = split_signed_payload(&update.payload).map_err(Refusal::MalformedPayload)?;
    let (merkle_update, message) = signed
        .update_for(&feed.0)
        .ok_or(Refusal::FeedMissing { requested: *feed })?;
    let (merkle_update, observed) = (merkle_update.clone(), observed_of(&message));
    let slot = update.parsed.slot;
    Ok(BoundaryUpdate {
        boundary,
        payload: update.payload,
        signed,
        merkle_update,
        observed,
        slot,
    })
}

/// The program's view of a signed price message.
fn observed_of(message: &PriceFeedMessage) -> ObservedPrice {
    ObservedPrice {
        price: message.price,
        conf: message.conf,
        expo: message.exponent,
        publish_time: message.publish_time,
        prev_publish_time: message.prev_publish_time,
    }
}

/// Hermes's unsigned parse must match the signed bytes it claims to describe.
fn check_parse_agrees(parsed: &ParsedPrice, signed: &ObservedPrice) -> Result<(), Refusal> {
    let mismatch = field_pairs(parsed, signed)
        .into_iter()
        .find(|(_, left, right)| left != right);
    match mismatch {
        Some((field, parsed, signed)) => Err(Refusal::ParseDisagreesWithSignature {
            field,
            parsed,
            signed,
        }),
        None => Ok(()),
    }
}

/// (field, parsed value, signed value) for every field the program stores.
fn field_pairs(parsed: &ParsedPrice, signed: &ObservedPrice) -> [(&'static str, i128, i128); 5] {
    [
        ("price", parsed.price.into(), signed.price.into()),
        ("conf", parsed.conf.into(), signed.conf.into()),
        ("expo", parsed.expo.into(), signed.expo.into()),
        (
            "publish_time",
            parsed.publish_time.into(),
            signed.publish_time.into(),
        ),
        (
            "prev_publish_time",
            parsed.prev_publish_time.into(),
            signed.prev_publish_time.into(),
        ),
    ]
}

fn check_boundary_rule(
    observed: &ObservedPrice,
    limits: &FeedLimits,
    boundary: i64,
    now: i64,
) -> Result<(), Refusal> {
    validate_for_boundary(observed, limits, boundary, now).map_err(|error| Refusal::BoundaryRule {
        error: rule_error_of(&error),
        boundary,
        observed: *observed,
    })
}

/// Map the program's error back to its typed variant.
fn rule_error_of(error: &anchor_lang::error::Error) -> FeedsError {
    BOUNDARY_RULE_ERRORS
        .into_iter()
        .find(|candidate| *error == anchor_lang::error::Error::from(*candidate))
        .unwrap_or(FeedsError::UndecodableSource)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: FeedLimits = FeedLimits {
        max_price_age_secs: 60,
        max_boundary_lag_secs: 5,
        max_confidence_bps: 50,
    };
    const T: i64 = 1_796_591_400;

    fn observed(publish_time: i64, prev_publish_time: i64, conf: u64) -> ObservedPrice {
        ObservedPrice {
            price: 4_656_824_955_344,
            conf,
            expo: -8,
            publish_time,
            prev_publish_time,
        }
    }

    fn parsed_of(observed: &ObservedPrice) -> ParsedPrice {
        ParsedPrice {
            feed_id: FeedId([1; 32]),
            price: observed.price,
            conf: observed.conf,
            expo: observed.expo,
            publish_time: observed.publish_time,
            prev_publish_time: observed.prev_publish_time,
            slot: 0,
        }
    }

    #[test]
    fn an_update_straddling_the_boundary_passes() {
        assert!(check_boundary_rule(&observed(T, T - 1, 2_255_044_656), &LIMITS, T, T + 2).is_ok());
    }

    #[test]
    fn the_wrong_boundary_is_refused_with_its_values() {
        let price = observed(T + 300, T + 299, 1);
        let refusal = check_boundary_rule(&price, &LIMITS, T, T + 302).unwrap_err();
        let Refusal::BoundaryRule {
            error,
            boundary,
            observed,
        } = refusal
        else {
            panic!("{refusal:?}")
        };
        assert_eq!(
            error as u32,
            FeedsError::BoundaryOutsideUpdateInterval as u32
        );
        assert_eq!((boundary, observed.publish_time), (T, T + 300));
    }

    #[test]
    fn a_wide_confidence_is_refused() {
        let wide = 4_656_824_955_344 / 1_000 * 6;
        let refusal =
            check_boundary_rule(&observed(T, T - 1, wide), &LIMITS, T, T + 2).unwrap_err();
        assert!(matches!(
            refusal,
            Refusal::BoundaryRule {
                error: FeedsError::ConfidenceTooWide,
                ..
            }
        ));
    }

    #[test]
    fn a_parse_that_disagrees_with_the_signed_message_names_the_field() {
        let signed = observed(T, T - 1, 1);
        let mut parsed = parsed_of(&signed);
        parsed.prev_publish_time = T - 2;
        let refusal = check_parse_agrees(&parsed, &signed).unwrap_err();
        assert!(matches!(
            refusal,
            Refusal::ParseDisagreesWithSignature {
                field: "prev_publish_time",
                ..
            }
        ));
    }

    #[test]
    fn every_rule_error_maps_back_to_itself() {
        for candidate in BOUNDARY_RULE_ERRORS {
            let mapped = rule_error_of(&anchor_lang::error::Error::from(candidate));
            assert_eq!(mapped as u32, candidate as u32);
        }
    }
}
