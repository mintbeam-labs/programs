//! What one tick of `publish-mainnet-prices` posts. BTC/USD and ETH/USD, which no sponsor
//! refreshes, are due at every tick, so their public accounts are rewritten about every
//! `--every-secs`. SOL/USD, which its Pyth sponsor keeps under the readers' limit, is paid
//! for only once that limit has passed, as a fallback when the sponsor lags.
//! Hermes's latest signed update of a due major is posted only if it is newer than the
//! stored one: the push oracle accepts an older one without writing, and the fee would buy
//! nothing. Updates whose VAAs sign the same body (the same Merkle root) share one
//! verification, so one VAA is verified per tick however many majors are due.

use anchor_lang::prelude::Pubkey;
use mintbeam_feeds::ObservedPrice;
use pythnet_sdk::messages::PriceFeedMessage;
use pythnet_sdk::wire::v1::MerklePriceUpdate;

use crate::chain::SolanaRpc;
use crate::config::{Asset, ASSETS, FEED_LIMITS};
use crate::feed_id::FeedId;
use crate::major_price_state::major_price_state;
use crate::signed_payload::SignedPayload;

/// Majors a Pyth sponsor already keeps fresh. SOL/USD's shard-0 account was rewritten every
/// 51 to 56 s in 16 mainnet samples on 2026-12-10, never past the 60 s readers' limit,
/// while BTC/USD and ETH/USD were 9 h and 20 h old.
pub const SPONSORED_MAJORS: [&str; 1] = ["SOL/USD"];
/// Bytes of one guardian signature in a VAA: guardian index, then r, s and v.
const VAA_SIGNATURE_LEN: usize = 66;
/// Version (1), guardian set index (4), signature count (1).
const VAA_HEADER_LEN: usize = 6;

/// A major whose account needs a newer update, and the publish time it holds now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DueMajor {
    pub asset: Asset,
    pub account: Pubkey,
    /// `None` when the account is absent or does not decode as a verified update.
    pub stored_publish_time: Option<i64>,
}

/// One major's signed update, ready to post.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedPost {
    pub symbol: &'static str,
    pub feed_id: [u8; 32],
    pub update: MerklePriceUpdate,
    pub publish_time: i64,
    pub price: i64,
    pub expo: i32,
}

/// Posts that one VAA verification covers.
#[derive(Clone, Debug, PartialEq)]
pub struct VaaGroup {
    pub vaa: Vec<u8>,
    pub posts: Vec<FeedPost>,
}

/// Whether `asset`'s account, holding `observed`, gets a newer update at cluster time `now`.
/// A sponsored major is due only when readers already refuse it (older than the feeds'
/// limit): its sponsor's cycle reaches 56 s, so any earlier threshold would pay for most
/// cycles; when the sponsor lags, the next tick restores it.
///
/// Example: `is_due(&ASSETS[0], &Ok(observed), now)` is true: BTC/USD has no sponsor.
pub fn is_due(asset: &Asset, observed: &Result<ObservedPrice, String>, now: i64) -> bool {
    let Ok(observed) = observed else {
        return true;
    };
    if !SPONSORED_MAJORS.contains(&asset.symbol) {
        return true;
    }
    now - observed.publish_time > i64::from(FEED_LIMITS.max_price_age_secs)
}

/// The majors due at cluster time `now`, read from their shard-0 accounts.
///
/// Example: `due_majors(&rpc, clock.unix_now()?)?.len() <= 3`.
pub fn due_majors(rpc: &dyn SolanaRpc, now: i64) -> Result<Vec<DueMajor>, String> {
    let mut due = Vec::new();
    for asset in ASSETS {
        let state = major_price_state(rpc, &asset)?;
        if is_due(&asset, &state.observed, now) {
            let stored_publish_time = state.observed.ok().map(|observed| observed.publish_time);
            due.push(DueMajor {
                asset,
                account: state.account,
                stored_publish_time,
            });
        }
    }
    Ok(due)
}

/// The groups to post for `due`; a major whose latest update is not newer is left out.
///
/// Example: `vaa_groups(&[split_signed_payload(&blob)?], &due)?[0].posts.len()`.
pub fn vaa_groups(payloads: &[SignedPayload], due: &[DueMajor]) -> Result<Vec<VaaGroup>, String> {
    let mut groups: Vec<VaaGroup> = Vec::new();
    for major in due {
        if let Some((vaa, post)) = newest_post(payloads, major)? {
            add_to_group(&mut groups, vaa, post)?;
        }
    }
    Ok(groups)
}

/// The newest update of `major` among the payloads, unless the account already holds it.
fn newest_post<'a>(
    payloads: &'a [SignedPayload],
    major: &DueMajor,
) -> Result<Option<(&'a [u8], FeedPost)>, String> {
    let feed_id = FeedId::from_hex(major.asset.pyth_feed_id)?.0;
    let (payload, update, message) = newest_update(payloads, &feed_id, major.asset.symbol)?;
    if major
        .stored_publish_time
        .is_some_and(|stored| message.publish_time <= stored)
    {
        return Ok(None);
    }
    let post = FeedPost {
        symbol: major.asset.symbol,
        feed_id,
        update: update.clone(),
        publish_time: message.publish_time,
        price: message.price,
        expo: message.exponent,
    };
    Ok(Some((&payload.vaa, post)))
}

/// The newest update of `feed_id` among the payloads, with the payload carrying it.
fn newest_update<'a>(
    payloads: &'a [SignedPayload],
    feed_id: &[u8; 32],
    symbol: &str,
) -> Result<(&'a SignedPayload, &'a MerklePriceUpdate, PriceFeedMessage), String> {
    let carried = |payload: &'a SignedPayload| {
        let (update, message) = payload.update_for(feed_id)?;
        Some((payload, update, message))
    };
    let found = payloads.iter().filter_map(carried);
    found
        .max_by_key(|(_, _, message)| message.publish_time)
        .ok_or_else(|| {
            format!("Hermes sent no update for {symbol}, expected one per requested feed")
        })
}

fn add_to_group(groups: &mut Vec<VaaGroup>, vaa: &[u8], post: FeedPost) -> Result<(), String> {
    let body = vaa_body(vaa)?;
    match groups
        .iter_mut()
        .find(|group| vaa_body(&group.vaa).ok() == Some(body))
    {
        Some(group) => group.posts.push(post),
        None => groups.push(VaaGroup {
            vaa: vaa.to_vec(),
            posts: vec![post],
        }),
    }
    Ok(())
}

/// The signed body of a VAA: what follows the version, the guardian set and the
/// signatures. Two VAAs with the same body sign the same Merkle root, so a proof against
/// one verifies against the other (Hermes picks a different 3-of-5 signer set per request).
///
/// Example: `vaa_body(&btc.vaa)? == vaa_body(&sol.vaa)?` for updates of one slot.
pub fn vaa_body(vaa: &[u8]) -> Result<&[u8], String> {
    let count = *vaa
        .get(VAA_HEADER_LEN - 1)
        .ok_or_else(|| format!("VAA of {} bytes, expected a 6-byte header", vaa.len()))?;
    let start = VAA_HEADER_LEN + VAA_SIGNATURE_LEN * usize::from(count);
    vaa.get(start..).ok_or_else(|| {
        format!(
            "VAA of {} bytes with {count} signatures, expected at least {start}",
            vaa.len()
        )
    })
}

#[cfg(test)]
#[path = "publish_plan_tests.rs"]
mod tests;
