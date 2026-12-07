//! `simulateTransaction` replies as a [`Simulation`]: what a read such as `read_price`
//! returns and costs, with nothing signed and nothing sent.

use serde_json::Value;

use super::http_rpc::decode_return_data;
use super::{RpcError, Simulation};

const METHOD: &str = "simulateTransaction";

/// Options of a signature-free simulation on the latest blockhash at `commitment`.
///
/// Example: `json!([wire_base64, simulation_options("finalized")])`.
pub fn simulation_options(commitment: &str) -> Value {
    serde_json::json!({"encoding": "base64", "sigVerify": false,
        "replaceRecentBlockhash": true, "commitment": commitment})
}

/// Slot, error, compute units, return data and logs of a `simulateTransaction` result.
///
/// Example: `simulation_of(&result)?.compute_units`.
pub fn simulation_of(result: &Value) -> Result<Simulation, RpcError> {
    let value = &result["value"];
    if value.is_null() {
        return Err(RpcError {
            method: METHOD.to_string(),
            detail: format!("{result:.200}, expected a result with a value"),
        });
    }
    Ok(Simulation {
        slot: result["context"]["slot"].as_u64().unwrap_or(0),
        error: (!value["err"].is_null()).then(|| value["err"].to_string()),
        compute_units: value["unitsConsumed"].as_u64().unwrap_or(0),
        return_data: decode_return_data(&value["returnData"])?,
        logs: log_lines(&value["logs"]),
    })
}

fn log_lines(value: &Value) -> Vec<String> {
    let lines = value.as_array().cloned().unwrap_or_default();
    lines
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_successful_simulation_carries_units_return_data_and_logs() {
        let result = json!({"context": {"slot": 9}, "value": {"err": null, "unitsConsumed": 41_000,
            "returnData": {"programId": "x", "data": ["AQI=", "base64"]}, "logs": ["Program log: ok"]}});
        let simulation = simulation_of(&result).unwrap();
        assert_eq!((simulation.slot, simulation.compute_units), (9, 41_000));
        assert_eq!(simulation.return_data, Some(vec![1, 2]));
        assert_eq!((simulation.error, simulation.logs.len()), (None, 1));
    }

    #[test]
    fn a_failed_simulation_keeps_the_node_error() {
        let result = json!({"context": {"slot": 3}, "value": {"err": {"InstructionError": [0, {"Custom": 6020}]},
            "unitsConsumed": 900, "returnData": null, "logs": []}});
        let simulation = simulation_of(&result).unwrap();
        assert!(simulation.error.unwrap().contains("6020"));
        assert_eq!(simulation.return_data, None);
    }

    #[test]
    fn a_reply_without_a_value_names_its_shape() {
        let error = simulation_of(&json!({"context": {"slot": 3}})).unwrap_err();
        assert!(error.detail.contains("expected a result with a value"));
    }

    #[test]
    fn options_skip_signatures_and_take_a_fresh_blockhash() {
        let options = simulation_options("finalized");
        assert_eq!(
            (
                options["sigVerify"].clone(),
                options["replaceRecentBlockhash"].clone()
            ),
            (json!(false), json!(true))
        );
    }
}
