//! Error-code assertions and compute-unit reporting.

use anchor_lang::error::ERROR_CODE_OFFSET;
use anchor_lang::prelude::Pubkey;
use anchor_lang::{AnchorDeserialize, Event};
use base64::Engine;
use solana_instruction::error::InstructionError;
use solana_transaction::TransactionError;

use mintbeam_feeds::errors::FeedsError;
use mintbeam_predict::errors::PredictError;

use crate::env::{TxFailure, TxReport};

/// pm-AMM `Unauthorized` error code, from its IDL (`idls/pm_amm.json`).
pub const AMM_UNAUTHORIZED: u32 = 6008;

pub fn feeds_code(error: FeedsError) -> u32 {
    ERROR_CODE_OFFSET + error as u32
}

pub fn predict_code(error: PredictError) -> u32 {
    ERROR_CODE_OFFSET + error as u32
}

pub fn anchor_code(error: anchor_lang::error::ErrorCode) -> u32 {
    error as u32
}

/// Custom program error code of a failed transaction, if it has one.
pub fn custom_code(failure: &TxFailure) -> Option<u32> {
    match failure.error {
        TransactionError::InstructionError(_, InstructionError::Custom(code)) => Some(code),
        _ => None,
    }
}

/// Panic unless `result` failed with custom code `expected`; returns the failure.
///
/// Example: `expect_code(env.send(&[ix], &[]), predict_code(PredictError::RoundNotEnded));`
pub fn expect_code(result: Result<TxReport, TxFailure>, expected: u32) -> TxFailure {
    let failure = match result {
        Ok(report) => panic!(
            "expected error {expected}, transaction succeeded: {:?}",
            report.logs
        ),
        Err(failure) => failure,
    };
    assert_eq!(
        custom_code(&failure),
        Some(expected),
        "unexpected failure {:?}\nlogs: {:#?}",
        failure.error,
        failure.logs
    );
    failure
}

/// Unwrap a successful transaction, printing its logs if it failed.
pub fn expect_ok(result: Result<TxReport, TxFailure>, label: &str) -> TxReport {
    result.unwrap_or_else(|failure| {
        panic!(
            "{label} failed: {:?}\nlogs: {:#?}",
            failure.error, failure.logs
        )
    })
}

/// True when some log line contains `fragment` (for messages with offending values).
pub fn logs_contain(failure: &TxFailure, fragment: &str) -> bool {
    failure.logs.iter().any(|line| line.contains(fragment))
}

/// Program-invocation log lines of a transaction, e.g. `Program GV1F… invoke [2]`.
pub fn invoke_trace(report: &TxReport) -> Vec<&str> {
    report
        .logs
        .iter()
        .map(String::as_str)
        .filter(|line| line.contains(" invoke ["))
        .collect()
}

/// True when `program` ran as a CPI (stack depth 2 or more) inside the transaction.
///
/// Example: `assert!(invoked_by_cpi(&report, &pm_amm::ID));`
pub fn invoked_by_cpi(report: &TxReport, program: &Pubkey) -> bool {
    let prefix = format!("Program {program} invoke [");
    invoke_trace(report)
        .iter()
        .any(|line| line.starts_with(&prefix) && !line.ends_with("[1]"))
}

/// The invocation trace as one structured JSON line.
pub fn log_cpi_trace(instruction: &str, report: &TxReport) {
    let trace = invoke_trace(report);
    println!(
        "{{\"metric\":\"cpi_trace\",\"instruction\":\"{instruction}\",\"invocations\":{trace:?}}}"
    );
}

/// One structured JSON line per measured instruction.
pub fn log_compute(instruction: &str, report: &TxReport) {
    println!(
        "{{\"metric\":\"compute_units\",\"instruction\":\"{instruction}\",\"value\":{}}}",
        report.compute_units
    );
}

/// One JSON line with the compute units and serialized size of a transaction.
///
/// Example: `log_transaction("reclaim_rent", &report);`
pub fn log_transaction(label: &str, report: &TxReport) {
    println!(
        "{{\"metric\":\"transaction\",\"label\":\"{label}\",\"compute_units\":{},\"wire_bytes\":{}}}",
        report.compute_units, report.wire_bytes
    );
}

/// Prefix of the log line that `emit!` writes (base64 of discriminator + Borsh data).
const EVENT_LOG_PREFIX: &str = "Program data: ";

/// Every `T` event a transaction emitted, in log order, with its log line index.
///
/// Example: `let [(line, closed)] = emitted::<RoundClosed>(&report)[..] else { panic!() };`
pub fn emitted<T: Event + AnchorDeserialize>(report: &TxReport) -> Vec<(usize, T)> {
    report
        .logs
        .iter()
        .enumerate()
        .filter_map(|(line, text)| Some((line, event_bytes(text)?)))
        .filter(|(_, bytes)| bytes.starts_with(T::DISCRIMINATOR))
        .map(|(line, bytes)| (line, decode_event::<T>(&bytes)))
        .collect()
}

fn event_bytes(log_line: &str) -> Option<Vec<u8>> {
    let encoded = log_line.strip_prefix(EVENT_LOG_PREFIX)?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
}

fn decode_event<T: Event + AnchorDeserialize>(bytes: &[u8]) -> T {
    let body = &bytes[T::DISCRIMINATOR.len()..];
    T::try_from_slice(body)
        .unwrap_or_else(|e| panic!("event body of {} bytes does not decode: {e}", body.len()))
}

/// Index of the first log line where `program` is invoked, if it ever is.
///
/// Example: `first_invoke_line(&report, &mintbeam_feeds::ID)`.
pub fn first_invoke_line(report: &TxReport, program: &Pubkey) -> Option<usize> {
    let prefix = format!("Program {program} invoke [");
    report
        .logs
        .iter()
        .position(|line| line.starts_with(&prefix))
}
