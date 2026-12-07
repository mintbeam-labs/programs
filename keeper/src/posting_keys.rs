//! Keys the keeper derives from its own secret, so that every account it creates has an
//! address it can recompute after a crash: the test collateral mint, per (feed,
//! boundary) the encoded VAA and the price update of a Pyth posting, and per round the
//! AMM market id. Deciding "already posted?" then needs only chain state, never local
//! memory, and outsiders cannot compute the addresses ahead of time to squat them.

use anchor_lang::prelude::Pubkey;
use sha2::{Digest, Sha256};
use solana_keypair::Keypair;

/// Bumped if the derivation ever changes, so old and new addresses never collide.
const DOMAIN: &[u8] = b"mintbeam-keeper/v1";

/// The two accounts of one Pyth posting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostingRole {
    EncodedVaa,
    PriceUpdate,
}

impl PostingRole {
    fn label(self) -> &'static [u8] {
        match self {
            PostingRole::EncodedVaa => b"encoded-vaa",
            PostingRole::PriceUpdate => b"price-update",
        }
    }
}

/// The posting account of `role` for `feed` at `boundary_ts`, owned by this keeper.
///
/// Example: `posting_keypair(&keeper, PostingRole::PriceUpdate, &feed, round.end_ts).pubkey()`.
pub fn posting_keypair(
    keeper: &Keypair,
    role: PostingRole,
    feed: &Pubkey,
    boundary_ts: i64,
) -> Keypair {
    let mut extra = feed.to_bytes().to_vec();
    extra.extend_from_slice(&boundary_ts.to_le_bytes());
    derived_keypair(keeper, role.label(), &extra)
}

/// The test collateral mint that `setup` creates with this keeper as mint authority.
///
/// Example: `collateral_mint_keypair(&deployer).pubkey()`.
pub fn collateral_mint_keypair(keeper: &Keypair) -> Keypair {
    derived_keypair(keeper, b"collateral-mint", &[])
}

/// The AMM market id tried for the round at `start_ts`. pm-AMM ids are global, so a
/// public formula would let anyone take our next ids first; the keeper's secret in the
/// hash prevents that, and a restarted keeper still picks the same id.
///
/// Example: `market_id_candidate(&keeper, &series, 1_200, 0)`.
pub fn market_id_candidate(keeper: &Keypair, series: &Pubkey, start_ts: i64, attempt: u64) -> u64 {
    let mut extra = series.to_bytes().to_vec();
    extra.extend_from_slice(&start_ts.to_le_bytes());
    extra.extend_from_slice(&attempt.to_le_bytes());
    let digest = derived_secret(keeper, b"market-id", &extra);
    u64::from_le_bytes(digest[..8].try_into().expect("8 bytes"))
}

fn derived_keypair(keeper: &Keypair, label: &[u8], extra: &[u8]) -> Keypair {
    Keypair::new_from_array(derived_secret(keeper, label, extra))
}

fn derived_secret(keeper: &Keypair, label: &[u8], extra: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(label);
    hasher.update(keeper.secret_bytes());
    hasher.update(extra);
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_signer::Signer;

    #[test]
    fn the_same_keeper_derives_the_same_addresses_again() {
        let (keeper, feed) = (Keypair::new(), Pubkey::new_unique());
        let first = posting_keypair(&keeper, PostingRole::PriceUpdate, &feed, 300).pubkey();
        let again = posting_keypair(&keeper, PostingRole::PriceUpdate, &feed, 300).pubkey();
        assert_eq!(first, again);
        assert_eq!(
            collateral_mint_keypair(&keeper).pubkey(),
            collateral_mint_keypair(&keeper).pubkey()
        );
    }

    #[test]
    fn market_ids_are_stable_per_keeper_and_differ_by_attempt_start_and_keeper() {
        let (keeper, series) = (Keypair::new(), Pubkey::new_unique());
        let id = market_id_candidate(&keeper, &series, 1_200, 0);
        assert_eq!(id, market_id_candidate(&keeper, &series, 1_200, 0));
        assert_ne!(id, market_id_candidate(&keeper, &series, 1_200, 1));
        assert_ne!(id, market_id_candidate(&keeper, &series, 1_500, 0));
        assert_ne!(id, market_id_candidate(&Keypair::new(), &series, 1_200, 0));
    }

    #[test]
    fn role_boundary_feed_and_keeper_each_change_the_address() {
        let (keeper, feed) = (Keypair::new(), Pubkey::new_unique());
        let base = posting_keypair(&keeper, PostingRole::PriceUpdate, &feed, 300).pubkey();
        let others = [
            posting_keypair(&keeper, PostingRole::EncodedVaa, &feed, 300).pubkey(),
            posting_keypair(&keeper, PostingRole::PriceUpdate, &feed, 600).pubkey(),
            posting_keypair(
                &keeper,
                PostingRole::PriceUpdate,
                &Pubkey::new_unique(),
                300,
            )
            .pubkey(),
            posting_keypair(&Keypair::new(), PostingRole::PriceUpdate, &feed, 300).pubkey(),
        ];
        assert!(others.iter().all(|other| *other != base));
    }
}
