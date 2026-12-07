//! REAL signed Pyth updates: Hermes responses saved in `tests/fixtures/pyth`
//! (fetched 2026-12-06, see the README there). Signed payloads are public data.
//! Parsing goes through the keeper's read side, so tests post what the keeper would.

use mintbeam_feeds::ObservedPrice;
use mintbeam_keeper::{
    parse_hermes_response, split_signed_payload, MerklePriceUpdate, ParsedPrice,
};
use pyth_solana_receiver_sdk::price_update::PriceFeedMessage;

use crate::fixtures::{workspace_root, BTC_USD_FEED_ID, ETH_USD_FEED_ID, SOL_USD_FEED_ID};

/// Open of the real window used in the tests: 2026-12-06T21:10:00Z.
pub const REAL_OPEN: i64 = 1_796_591_400;
/// Close of that window, five minutes later.
pub const REAL_CLOSE: i64 = 1_796_591_700;

/// VAA v1 layout: version (1), guardian set index (4, BE), signature count (1),
/// then signatures of 66 bytes each (guardian index, r, s, recovery id), then the body.
pub const VAA_SIGNATURE_COUNT_OFFSET: usize = 5;
pub const VAA_SIGNATURES_OFFSET: usize = 6;
pub const VAA_SIGNATURE_LEN: usize = 66;

/// One feed's signed update, split into what the receiver instructions take.
#[derive(Clone, Debug)]
pub struct SignedUpdate {
    /// Wormhole VAA: guardian signatures over the Merkle root.
    pub vaa: Vec<u8>,
    /// The feed's price message with its Merkle proof against that root.
    pub merkle_update: MerklePriceUpdate,
    /// Hermes's unsigned parse, the expected values for assertions.
    pub parsed: ParsedPrice,
}

/// The saved update of `feed_hex` published at `publish_time`.
///
/// Example: `let open = saved_update(BTC_USD_FEED_ID, REAL_OPEN);`
pub fn saved_update(feed_hex: &str, publish_time: i64) -> SignedUpdate {
    let path = workspace_root().join(format!(
        "tests/fixtures/pyth/{}_{publish_time}.json",
        file_stem(feed_hex)
    ));
    let body = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let response =
        parse_hermes_response(&body).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let signed = split_signed_payload(&response.payload)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let (merkle_update, _) = signed
        .update_for(&response.parsed.feed_id.0)
        .unwrap_or_else(|| panic!("{}: no signed message for {feed_hex}", path.display()));
    SignedUpdate {
        vaa: signed.vaa.clone(),
        merkle_update: merkle_update.clone(),
        parsed: response.parsed,
    }
}

fn file_stem(feed_hex: &str) -> &'static str {
    match feed_hex {
        BTC_USD_FEED_ID => "btc_usd",
        SOL_USD_FEED_ID => "sol_usd",
        ETH_USD_FEED_ID => "eth_usd",
        other => panic!("no saved update for feed {other}; expected BTC, SOL or ETH/USD"),
    }
}

impl SignedUpdate {
    /// The price Hermes says this payload carries, in the shape the programs store.
    ///
    /// Example: `assert_eq!(round.open.unwrap().price, open.expected_price());`
    pub fn expected_price(&self) -> ObservedPrice {
        ObservedPrice {
            price: self.parsed.price,
            conf: self.parsed.conf,
            expo: self.parsed.expo,
            publish_time: self.parsed.publish_time,
            prev_publish_time: self.parsed.prev_publish_time,
        }
    }

    /// A copy whose VAA has byte `index` inverted (a forged or corrupted signature/body).
    ///
    /// Example: `open.with_flipped_vaa_byte(open.vaa.len() - 1)` changes the signed Merkle root.
    pub fn with_flipped_vaa_byte(&self, index: usize) -> SignedUpdate {
        let mut copy = self.clone();
        copy.vaa[index] ^= 0xff;
        copy
    }

    /// A copy whose VAA keeps only its first `count` guardian signatures. The kept
    /// signatures stay valid (they sign the body, which is unchanged).
    ///
    /// Example: `open.with_signatures_kept(2)` probes the Wormhole quorum.
    pub fn with_signatures_kept(&self, count: u8) -> SignedUpdate {
        let present = self.vaa[VAA_SIGNATURE_COUNT_OFFSET];
        assert!(
            count <= present,
            "keep {count} signatures, VAA has {present}"
        );
        let signatures_end = VAA_SIGNATURES_OFFSET + usize::from(present) * VAA_SIGNATURE_LEN;
        let kept_end = VAA_SIGNATURES_OFFSET + usize::from(count) * VAA_SIGNATURE_LEN;
        let mut vaa = self.vaa[..kept_end].to_vec();
        vaa[VAA_SIGNATURE_COUNT_OFFSET] = count;
        vaa.extend_from_slice(&self.vaa[signatures_end..]);
        SignedUpdate {
            vaa,
            ..self.clone()
        }
    }

    /// Number of guardian signatures in the VAA.
    ///
    /// Example: `assert_eq!(open.signature_count(), 3);`
    pub fn signature_count(&self) -> u8 {
        self.vaa[VAA_SIGNATURE_COUNT_OFFSET]
    }

    /// Guardian index of each signature (Hermes serves varying 3-of-5 subsets).
    ///
    /// Example: `assert_eq!(open.guardian_indexes(), vec![1, 2, 3]);`
    pub fn guardian_indexes(&self) -> Vec<u8> {
        let count = usize::from(self.signature_count());
        (0..count)
            .map(|i| self.vaa[VAA_SIGNATURES_OFFSET + i * VAA_SIGNATURE_LEN])
            .collect()
    }

    /// A copy whose price message has byte `index` inverted (a tampered price).
    ///
    /// Example: `open.with_flipped_message_byte(40)` fails the receiver's Merkle proof.
    pub fn with_flipped_message_byte(&self, index: usize) -> SignedUpdate {
        let mut message: Vec<u8> = self.merkle_update.message.clone().into();
        message[index] ^= 0xff;
        let mut copy = self.clone();
        copy.merkle_update.message = message.into();
        copy
    }
}

/// The spot fields of a stored `PriceUpdateV2` message, for comparison.
///
/// Example: `assert_eq!(observed_in(&stored.price_message), open.expected_price());`
pub fn observed_in(message: &PriceFeedMessage) -> ObservedPrice {
    ObservedPrice {
        price: message.price,
        conf: message.conf,
        expo: message.exponent,
        publish_time: message.publish_time,
        prev_publish_time: message.prev_publish_time,
    }
}
