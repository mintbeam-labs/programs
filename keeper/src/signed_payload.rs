//! The signed part of a Hermes update: a Wormhole VAA (signed Merkle root) plus,
//! per feed, a price message and its Merkle proof. Thin wrapper over `pythnet-sdk`.

use byteorder::BE;
use pythnet_sdk::messages::{Message, PriceFeedMessage};
use pythnet_sdk::wire::from_slice;
use pythnet_sdk::wire::v1::{AccumulatorUpdateData, MerklePriceUpdate, Proof};

/// The pieces the on-chain receiver needs, in posting order.
#[derive(Clone, Debug)]
pub struct SignedPayload {
    /// Wormhole VAA: guardian signatures over the Merkle root.
    pub vaa: Vec<u8>,
    /// One Merkle-proven message per feed in the update.
    pub updates: Vec<MerklePriceUpdate>,
}

impl SignedPayload {
    /// The update whose signed message is for `feed_id`, with that message decoded.
    ///
    /// Example: `let (update, message) = payload.update_for(&btc.0).ok_or("no BTC")?;`
    pub fn update_for(&self, feed_id: &[u8; 32]) -> Option<(&MerklePriceUpdate, PriceFeedMessage)> {
        self.updates.iter().find_map(|update| {
            let message = price_message(update).ok()?;
            (message.feed_id == *feed_id).then_some((update, message))
        })
    }
}

/// Split an accumulator update (`PNAU…`) into its VAA and Merkle updates.
///
/// Example: `let signed = split_signed_payload(&hermes_update.payload)?;`
pub fn split_signed_payload(payload: &[u8]) -> Result<SignedPayload, String> {
    let data = AccumulatorUpdateData::try_from_slice(payload).map_err(|e| {
        format!(
            "accumulator update of {} bytes: {e:?}, expected PNAU v1",
            payload.len()
        )
    })?;
    match data.proof {
        Proof::WormholeMerkle { vaa, updates } => Ok(SignedPayload {
            vaa: vaa.into(),
            updates,
        }),
    }
}

/// Decode the signed price message carried by one Merkle update.
///
/// Example: `let message = price_message(&signed.updates[0])?; message.publish_time`.
pub fn price_message(update: &MerklePriceUpdate) -> Result<PriceFeedMessage, String> {
    let bytes: &Vec<u8> = update.message.as_ref();
    match from_slice::<BE, Message>(bytes) {
        Ok(Message::PriceFeedMessage(message)) => Ok(message),
        Ok(other) => Err(format!(
            "message kind {other:?}, expected a price feed message"
        )),
        Err(e) => Err(format!("message of {} bytes: {e:?}", bytes.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_non_accumulator_payload_is_refused_with_its_length() {
        let error = split_signed_payload(b"not a payload").unwrap_err();
        assert!(error.contains("13 bytes"), "{error}");
    }

    #[test]
    fn an_empty_message_is_refused() {
        let update = MerklePriceUpdate {
            message: Vec::new().into(),
            proof: Default::default(),
        };
        assert!(price_message(&update).is_err());
    }
}
