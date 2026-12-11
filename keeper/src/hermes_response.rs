//! Hermes `/v2/updates/price/<T>` response: the signed payload plus Hermes's own
//! unsigned parse of it. Only the signed payload is trusted; the parse is used to
//! cross-check and for logs.

use serde::Deserialize;

use crate::feed_id::FeedId;

/// One update for one feed, as Hermes returned it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HermesUpdate {
    /// The signed accumulator update (`PNAU…`) to post on-chain.
    pub payload: Vec<u8>,
    /// Hermes's unsigned parse of that payload.
    pub parsed: ParsedPrice,
}

/// Hermes's parse of the price inside the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedPrice {
    pub feed_id: FeedId,
    pub price: i64,
    pub conf: u64,
    pub expo: i32,
    pub publish_time: i64,
    pub prev_publish_time: i64,
    pub slot: u64,
}

#[derive(Deserialize)]
struct RawResponse {
    binary: RawBinary,
    parsed: Vec<RawParsed>,
}

#[derive(Deserialize)]
struct RawBinary {
    encoding: String,
    data: Vec<String>,
}

#[derive(Deserialize)]
struct RawParsed {
    id: String,
    price: RawPrice,
    metadata: RawMetadata,
}

#[derive(Deserialize)]
struct RawPrice {
    price: String,
    conf: String,
    expo: i32,
    publish_time: i64,
}

#[derive(Deserialize)]
struct RawMetadata {
    prev_publish_time: i64,
    slot: u64,
}

/// Signed payloads and Hermes's parse of each feed, from one `latest` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HermesBatch {
    /// One accumulator update (`PNAU…`) per slot; usually a single one for every feed.
    pub payloads: Vec<Vec<u8>>,
    pub parsed: Vec<ParsedPrice>,
}

/// Parse a response requested with `encoding=hex&parsed=true` for any number of feeds.
///
/// Example: `let batch = parse_hermes_batch(&client.latest_updates(&feeds)?)?;`
pub fn parse_hermes_batch(body: &str) -> Result<HermesBatch, String> {
    let raw: RawResponse = serde_json::from_str(body).map_err(|e| format!("response JSON: {e}"))?;
    let payloads = hex_blobs(&raw.binary)?;
    let parsed = raw
        .parsed
        .iter()
        .map(parsed_price)
        .collect::<Result<_, _>>()?;
    Ok(HermesBatch { payloads, parsed })
}

/// Parse a response requested with `encoding=hex&parsed=true` for exactly one feed.
///
/// Example: `let update = parse_hermes_response(&body)?; post(update.payload);`
pub fn parse_hermes_response(body: &str) -> Result<HermesUpdate, String> {
    let raw: RawResponse = serde_json::from_str(body).map_err(|e| format!("response JSON: {e}"))?;
    let payload = single_hex_blob(&raw.binary)?;
    let [entry] = raw.parsed.as_slice() else {
        return Err(format!(
            "parsed has {} entries, expected 1",
            raw.parsed.len()
        ));
    };
    Ok(HermesUpdate {
        payload,
        parsed: parsed_price(entry)?,
    })
}

fn single_hex_blob(binary: &RawBinary) -> Result<Vec<u8>, String> {
    let blobs = hex_blobs(binary)?;
    let [blob] = blobs.as_slice() else {
        return Err(format!("binary has {} blobs, expected 1", blobs.len()));
    };
    Ok(blob.clone())
}

/// Every hex blob of `binary`, at least one.
fn hex_blobs(binary: &RawBinary) -> Result<Vec<Vec<u8>>, String> {
    if binary.encoding != "hex" {
        return Err(format!(
            "binary encoding {:?}, expected \"hex\"",
            binary.encoding
        ));
    }
    if binary.data.is_empty() {
        return Err("binary has 0 blobs, expected at least 1".to_string());
    }
    binary
        .data
        .iter()
        .map(|blob| hex::decode(blob).map_err(|e| format!("binary data is not hex: {e}")))
        .collect()
}

fn parsed_price(entry: &RawParsed) -> Result<ParsedPrice, String> {
    Ok(ParsedPrice {
        feed_id: FeedId::from_hex(&entry.id)?,
        price: number(&entry.price.price, "price")?,
        conf: number(&entry.price.conf, "conf")?,
        expo: entry.price.expo,
        publish_time: entry.price.publish_time,
        prev_publish_time: entry.metadata.prev_publish_time,
        slot: entry.metadata.slot,
    })
}

/// Hermes writes 64-bit integers as JSON strings.
fn number<T: std::str::FromStr>(text: &str, field: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{field}={text:?}, expected an integer string"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"binary":{"encoding":"hex","data":["504e4155"]},
        "parsed":[{"id":"e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43",
        "price":{"price":"4656824955344","conf":"2255044656","expo":-8,"publish_time":1796591400},
        "ema_price":{"price":"1","conf":"1","expo":-8,"publish_time":1796591400},
        "metadata":{"prev_publish_time":1796591399,"proof_available_time":1796591400,"slot":7}}]}"#;

    #[test]
    fn a_single_feed_response_is_parsed() {
        let update = parse_hermes_response(BODY).unwrap();
        assert_eq!(update.payload, b"PNAU");
        assert_eq!(update.parsed.price, 4_656_824_955_344);
        assert_eq!(update.parsed.prev_publish_time, 1_796_591_399);
        assert_eq!(update.parsed.slot, 7);
    }

    #[test]
    fn base64_encoding_is_refused() {
        let body = BODY.replace("\"hex\"", "\"base64\"");
        assert!(parse_hermes_response(&body)
            .unwrap_err()
            .contains("expected \"hex\""));
    }

    #[test]
    fn a_non_numeric_price_names_the_field() {
        let body = BODY.replace("\"4656824955344\"", "\"4.6\"");
        assert!(parse_hermes_response(&body)
            .unwrap_err()
            .contains("price=\"4.6\""));
    }

    #[test]
    fn a_batch_keeps_every_blob_and_every_feed() {
        let start = BODY.find("{\"id\"").unwrap();
        let entry = &BODY[start..BODY.rfind(']').unwrap()];
        let body = BODY
            .replacen(entry, &format!("{entry},{entry}"), 1)
            .replace("[\"504e4155\"]", "[\"504e4155\",\"0102\"]");
        let batch = parse_hermes_batch(&body).unwrap();
        assert_eq!(batch.payloads, vec![b"PNAU".to_vec(), vec![1, 2]]);
        assert_eq!(batch.parsed.len(), 2);
        let empty = BODY.replace("[\"504e4155\"]", "[]");
        assert!(parse_hermes_batch(&empty).unwrap_err().contains("0 blobs"));
    }

    #[test]
    fn several_feeds_in_one_response_are_refused() {
        let start = BODY.find("{\"id\"").unwrap();
        let entry = &BODY[start..BODY.rfind(']').unwrap()];
        let body = BODY.replacen(entry, &format!("{entry},{entry}"), 1);
        assert!(parse_hermes_response(&body)
            .unwrap_err()
            .contains("2 entries"));
    }
}
