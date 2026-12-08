//! [`SolanaRpc`] over HTTP JSON-RPC, with the blocking `ureq` client the keeper already
//! uses for Hermes. Every call names the commitment: `finalized` (see `chain`).
//! Errors name the endpoint by scheme and host only: a provider URL may carry an API
//! key in its path or query.

use std::str::FromStr;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{json, Value};
use solana_hash::Hash;
use solana_transaction::Transaction;

use super::simulation::{simulation_of, simulation_options};
use super::{
    ChainAccount, RecentBlockhash, RpcError, SignatureState, Simulation, SolanaRpc, TransactionMeta,
};

/// `getMultipleAccounts` accepts at most 100 addresses per call.
const MAX_ACCOUNTS_PER_CALL: usize = 100;
const COMMITMENT: &str = "finalized";

/// A JSON-RPC endpoint such as `https://api.devnet.solana.com` or a local fork.
pub struct HttpSolanaRpc {
    url: String,
    agent: ureq::Agent,
}

impl HttpSolanaRpc {
    /// Example: `let rpc = HttpSolanaRpc::new("https://api.devnet.solana.com");`
    pub fn new(url: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        HttpSolanaRpc {
            url: url.to_string(),
            agent,
        }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut reply = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| rpc_error(method, describe_http_error(&self.url, &e)))?;
        let text = reply
            .body_mut()
            .read_to_string()
            .map_err(|e| rpc_error(method, format!("unreadable reply: {e}")))?;
        result_of(method, &text)
    }

    fn accounts_chunk(&self, chunk: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError> {
        let keys: Vec<String> = chunk.iter().map(ToString::to_string).collect();
        let params = json!([keys, {"encoding": "base64", "commitment": COMMITMENT}]);
        let result = self.call("getMultipleAccounts", params)?;
        let values = result["value"].as_array().cloned().unwrap_or_default();
        if values.len() != chunk.len() {
            let detail = format!("{} values for {} addresses", values.len(), chunk.len());
            return Err(rpc_error("getMultipleAccounts", detail));
        }
        values.iter().map(parse_account).collect()
    }
}

impl SolanaRpc for HttpSolanaRpc {
    fn program_accounts(
        &self,
        program: &Pubkey,
        offset: usize,
        mint: &Pubkey,
    ) -> Result<Vec<Pubkey>, RpcError> {
        let options = json!({"encoding":"base64","commitment":COMMITMENT,"dataSlice":{"offset":0,"length":0},
            "filters":[{"memcmp":{"offset":offset,"bytes":mint.to_string()}}]});
        let result = self.call("getProgramAccounts", json!([program.to_string(), options]))?;
        program_keys(&result)
    }
    fn genesis_hash(&self) -> Result<String, RpcError> {
        let result = self.call("getGenesisHash", json!([]))?;
        text_of("getGenesisHash", &result)
    }

    fn accounts(&self, addresses: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError> {
        let mut accounts = Vec::with_capacity(addresses.len());
        for chunk in addresses.chunks(MAX_ACCOUNTS_PER_CALL) {
            accounts.extend(self.accounts_chunk(chunk)?);
        }
        Ok(accounts)
    }

    fn rent_minimum(&self, data_len: usize) -> Result<u64, RpcError> {
        let method = "getMinimumBalanceForRentExemption";
        let result = self.call(method, json!([data_len]))?;
        result
            .as_u64()
            .ok_or_else(|| rpc_error(method, format!("{result}, expected lamports")))
    }

    fn latest_blockhash(&self) -> Result<RecentBlockhash, RpcError> {
        let method = "getLatestBlockhash";
        let result = self.call(method, json!([{"commitment": COMMITMENT}]))?;
        recent_blockhash_of(&result)
    }

    fn block_height(&self) -> Result<u64, RpcError> {
        let method = "getBlockHeight";
        let result = self.call(method, json!([{"commitment": COMMITMENT}]))?;
        result
            .as_u64()
            .ok_or_else(|| rpc_error(method, format!("{result}, expected a block height")))
    }

    fn send_transaction(&self, transaction: &Transaction) -> Result<String, RpcError> {
        let method = "sendTransaction";
        let wire = wire_base64(method, transaction)?;
        let options =
            json!({"encoding": "base64", "preflightCommitment": COMMITMENT, "maxRetries": 5});
        let result = self.call(method, json!([wire, options]))?;
        text_of(method, &result)
    }

    fn simulate_transaction(&self, transaction: &Transaction) -> Result<Simulation, RpcError> {
        let method = "simulateTransaction";
        let wire = wire_base64(method, transaction)?;
        let result = self.call(method, json!([wire, simulation_options(COMMITMENT)]))?;
        simulation_of(&result)
    }

    fn signature_state(&self, signature: &str) -> Result<SignatureState, RpcError> {
        let params = json!([[signature], {"searchTransactionHistory": false}]);
        let result = self.call("getSignatureStatuses", params)?;
        Ok(signature_state_of(&result["value"][0]))
    }

    fn transaction_meta(&self, signature: &str) -> Result<Option<TransactionMeta>, RpcError> {
        let options = json!({"encoding": "json", "commitment": COMMITMENT, "maxSupportedTransactionVersion": 0});
        let result = self.call("getTransaction", json!([signature, options]))?;
        if result.is_null() {
            return Ok(None);
        }
        meta_of(&result).map(Some)
    }
}

/// `scheme://host[:port]` of an endpoint, dropping any path, query or credentials.
///
/// Example: `endpoint_label("https://rpc.example/v1?api-key=x") == "https://rpc.example"`.
pub fn endpoint_label(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    match scheme.is_empty() {
        true => host.to_string(),
        false => format!("{scheme}://{host}"),
    }
}

fn program_keys(result: &Value) -> Result<Vec<Pubkey>, RpcError> {
    let entries = result
        .as_array()
        .ok_or_else(|| rpc_error("getProgramAccounts", format!("{result}, expected array")))?;
    entries
        .iter()
        .map(|entry| {
            let key = text_of("getProgramAccounts", &entry["pubkey"])?;
            Pubkey::from_str(&key).map_err(|e| {
                rpc_error(
                    "getProgramAccounts",
                    format!("key={key}: {e}, expected pubkey"),
                )
            })
        })
        .collect()
}

/// An HTTP failure without ureq's own text, which repeats the full URL.
///
/// Example: `describe_http_error(url, &ureq::Error::StatusCode(429))` names only the host.
pub fn describe_http_error(url: &str, error: &ureq::Error) -> String {
    let endpoint = endpoint_label(url);
    match error {
        ureq::Error::StatusCode(code) => format!("{endpoint} answered HTTP {code}, expected 2xx"),
        ureq::Error::Io(error) => format!("{endpoint} I/O {:?}, expected a response", error.kind()),
        ureq::Error::Timeout(timeout) => {
            format!("{endpoint} timeout {timeout:?}, expected a response")
        }
        _ => format!("{endpoint} transport failure, expected a valid HTTP response"),
    }
}

/// Blockhash and last valid block height of a `getLatestBlockhash` result.
///
/// Example: `recent_blockhash_of(&result)?.last_valid_block_height`.
pub fn recent_blockhash_of(result: &Value) -> Result<RecentBlockhash, RpcError> {
    let method = "getLatestBlockhash";
    let text = text_of(method, &result["value"]["blockhash"])?;
    let hash = Hash::from_str(&text).map_err(|e| rpc_error(method, format!("{text}: {e}")))?;
    let height = &result["value"]["lastValidBlockHeight"];
    let last_valid_block_height = height.as_u64().ok_or_else(|| {
        rpc_error(
            method,
            format!("lastValidBlockHeight {height}, expected a number"),
        )
    })?;
    Ok(RecentBlockhash {
        hash,
        last_valid_block_height,
    })
}

/// A transaction in the base64 wire format `sendTransaction` and `simulateTransaction` take.
fn wire_base64(method: &str, transaction: &Transaction) -> Result<String, RpcError> {
    let wire = bincode::serialize(transaction)
        .map_err(|e| rpc_error(method, format!("serializing: {e}")))?;
    Ok(BASE64.encode(wire))
}

fn rpc_error(method: &str, detail: String) -> RpcError {
    RpcError {
        method: method.to_string(),
        detail,
    }
}

/// The `result` of a JSON-RPC reply, or its `error` with the simulation's error logs.
///
/// Example: `result_of("getGenesisHash", r#"{"result":"Et…"}"#)`.
pub fn result_of(method: &str, text: &str) -> Result<Value, RpcError> {
    let reply: Value = serde_json::from_str(text)
        .map_err(|e| rpc_error(method, format!("reply is not JSON ({e}): {text:.200}")))?;
    if let Some(error) = reply.get("error") {
        return Err(rpc_error(method, describe_node_error(error)));
    }
    Ok(reply.get("result").cloned().unwrap_or(Value::Null))
}

/// The node's message plus the program log lines that explain a refused transaction.
fn describe_node_error(error: &Value) -> String {
    let message = error["message"]
        .as_str()
        .unwrap_or("unknown error")
        .to_string();
    let logs = error["data"]["logs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let telling: Vec<String> = logs
        .iter()
        .filter_map(Value::as_str)
        .filter(|line| {
            line.contains("Error") || line.contains("failed") || line.contains("expected")
        })
        .map(str::to_string)
        .collect();
    match telling.is_empty() {
        true => message,
        false => format!("{message} | {}", telling.join(" | ")),
    }
}

fn text_of(method: &str, value: &Value) -> Result<String, RpcError> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| rpc_error(method, format!("{value}, expected a string")))
}

/// One `getMultipleAccounts` entry: `null`, or base64 data with lamports and owner.
///
/// Example: `parse_account(&json!(null)) == Ok(None)`.
pub fn parse_account(value: &Value) -> Result<Option<ChainAccount>, RpcError> {
    if value.is_null() {
        return Ok(None);
    }
    let method = "getMultipleAccounts";
    let owner_text = text_of(method, &value["owner"])?;
    let owner = Pubkey::from_str(&owner_text)
        .map_err(|e| rpc_error(method, format!("owner {owner_text}: {e}")))?;
    let encoded = text_of(method, &value["data"][0])?;
    let data = BASE64
        .decode(encoded.as_bytes())
        .map_err(|e| rpc_error(method, format!("account data: {e}")))?;
    let lamports = value["lamports"].as_u64().unwrap_or(0);
    Ok(Some(ChainAccount {
        lamports,
        owner,
        data,
    }))
}

/// Example: `signature_state_of(&json!({"confirmationStatus": "confirmed", "err": null}))`.
pub fn signature_state_of(status: &Value) -> SignatureState {
    if status.is_null() {
        return SignatureState::Pending;
    }
    if !status["err"].is_null() {
        return SignatureState::Failed(status["err"].to_string());
    }
    match status["confirmationStatus"].as_str() {
        Some("finalized") => SignatureState::Finalized,
        _ => SignatureState::Pending,
    }
}

/// Fee, compute units, keys and balances of a `getTransaction` (json encoding) result.
///
/// Example: `meta_of(&get_transaction_result)?.compute_units`.
pub fn meta_of(result: &Value) -> Result<TransactionMeta, RpcError> {
    let meta = &result["meta"];
    let account_keys = transaction_keys(result)?;
    Ok(TransactionMeta {
        fee: meta["fee"].as_u64().unwrap_or(0),
        compute_units: meta["computeUnitsConsumed"].as_u64().unwrap_or(0),
        account_keys,
        pre_balances: u64_list(&meta["preBalances"]),
        post_balances: u64_list(&meta["postBalances"]),
        return_data: decode_return_data(&meta["returnData"])?,
    })
}

fn transaction_keys(result: &Value) -> Result<Vec<Pubkey>, RpcError> {
    let keys = result["transaction"]["message"]["accountKeys"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    keys.iter()
        .map(|key| Pubkey::from_str(key.as_str().unwrap_or_default()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| {
            rpc_error(
                "getTransaction",
                format!("account key: {e}, expected public key"),
            )
        })
}

/// Decode CPI return bytes from RPC metadata. Example: `decode_return_data(&meta["returnData"])?`.
pub fn decode_return_data(value: &Value) -> Result<Option<Vec<u8>>, RpcError> {
    if value.is_null() {
        return Ok(None);
    }
    let encoded = text_of("getTransaction(returnData)", &value["data"][0])?;
    if value["data"][1] != "base64" {
        return Err(rpc_error(
            "getTransaction(returnData)",
            format!("encoding={}, expected base64", value["data"][1]),
        ));
    }
    BASE64.decode(encoded.as_bytes()).map(Some).map_err(|e| {
        rpc_error(
            "getTransaction(returnData)",
            format!("invalid base64 {encoded}: {e}"),
        )
    })
}

fn u64_list(value: &Value) -> Vec<u64> {
    let items = value.as_array().cloned().unwrap_or_default();
    items.iter().filter_map(Value::as_u64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_keys_and_return_data_require_rpc_shapes() {
        let key = Pubkey::new_unique();
        assert_eq!(
            program_keys(&json!([{"pubkey":key.to_string()}])).unwrap(),
            vec![key]
        );
        assert!(program_keys(&json!({"pubkey":"wrong"})).is_err());
        assert!(program_keys(&json!([{"pubkey":"wrong"}])).is_err());
        assert_eq!(
            decode_return_data(&json!({"data":["AQI=","base64"]})).unwrap(),
            Some(vec![1, 2])
        );
        assert_eq!(decode_return_data(&Value::Null).unwrap(), None);
        assert!(decode_return_data(&json!({"data":["AQI=","hex"]})).is_err());
        assert!(decode_return_data(&json!({"data":["%%%","base64"]})).is_err());
    }

    #[test]
    fn http_errors_redact_ureq_payloads_and_keep_status_codes() {
        let url: &str = "https://rpc.example/SECRET?api-key=SECRET";
        let bad_uri: ureq::Error = ureq::Error::BadUri(url.to_string());
        let message: String = describe_http_error(url, &bad_uri);
        assert!(message.starts_with("https://rpc.example transport failure"));
        assert!(!message.contains("SECRET"));
        let status: String = describe_http_error(url, &ureq::Error::StatusCode(429));
        assert_eq!(
            status,
            "https://rpc.example answered HTTP 429, expected 2xx"
        );
    }

    #[test]
    fn node_errors_carry_the_telling_log_lines() {
        let text = r#"{"error":{"message":"simulation failed","data":{"logs":["Program x invoke [1]","Program log: now=5 deadline=4, expected now <= deadline","Program x failed: custom program error: 0x1772"]}}}"#;
        let error = result_of("sendTransaction", text).unwrap_err();
        assert!(error
            .detail
            .starts_with("simulation failed | Program log: now=5"));
        assert!(error.detail.contains("0x1772"));
    }

    #[test]
    fn accounts_parse_from_base64_or_null() {
        let owner = Pubkey::new_unique();
        let value = json!({"lamports": 5, "owner": owner.to_string(), "data": ["AQI=", "base64"]});
        let account = parse_account(&value).unwrap().unwrap();
        assert_eq!(
            (account.lamports, account.owner, account.data),
            (5, owner, vec![1, 2])
        );
        assert_eq!(parse_account(&Value::Null), Ok(None));
    }

    #[test]
    fn signature_states_follow_status_and_error() {
        assert_eq!(signature_state_of(&Value::Null), SignatureState::Pending);
        let processed = json!({"confirmationStatus": "processed", "err": null});
        assert_eq!(signature_state_of(&processed), SignatureState::Pending);
        let confirmed = json!({"confirmationStatus": "confirmed", "err": null});
        assert_eq!(signature_state_of(&confirmed), SignatureState::Pending);
        let finalized = json!({"confirmationStatus": "finalized", "err": null});
        assert_eq!(signature_state_of(&finalized), SignatureState::Finalized);
        let failed =
            json!({"confirmationStatus": "confirmed", "err": {"InstructionError": [0, "x"]}});
        assert!(matches!(
            signature_state_of(&failed),
            SignatureState::Failed(_)
        ));
    }

    #[test]
    fn endpoint_labels_drop_paths_queries_and_credentials() {
        assert_eq!(
            endpoint_label("https://rpc.example/v1/KEY?api-key=SECRET"),
            "https://rpc.example"
        );
        assert_eq!(
            endpoint_label("https://user:pw@rpc.example:8899/x"),
            "https://rpc.example:8899"
        );
        assert_eq!(
            endpoint_label("http://127.0.0.1:18899"),
            "http://127.0.0.1:18899"
        );
    }

    #[test]
    fn a_blockhash_comes_with_its_last_valid_height() {
        let hash = Hash::new_from_array([3; 32]);
        let result = json!({"value": {"blockhash": hash.to_string(), "lastValidBlockHeight": 812}});
        let recent = recent_blockhash_of(&result).unwrap();
        assert_eq!((recent.hash, recent.last_valid_block_height), (hash, 812));
        let missing = json!({"value": {"blockhash": hash.to_string()}});
        assert!(recent_blockhash_of(&missing)
            .unwrap_err()
            .detail
            .contains("lastValidBlockHeight"));
    }

    #[test]
    fn transaction_meta_reads_fee_units_and_balances() {
        let key = Pubkey::new_unique();
        let result = json!({"meta": {"fee": 5000, "computeUnitsConsumed": 150, "preBalances": [10, 1], "postBalances": [5, 1]},
            "transaction": {"message": {"accountKeys": [key.to_string(), key.to_string()]}}});
        let meta = meta_of(&result).unwrap();
        assert_eq!((meta.fee, meta.compute_units), (5000, 150));
        assert_eq!(
            (meta.pre_balances, meta.post_balances),
            (vec![10, 1], vec![5, 1])
        );
    }
}
