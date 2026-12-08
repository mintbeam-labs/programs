//! One JSON line per keeper action: what it did, to which round, the transaction, its
//! compute units and the lamports it cost or gave back. No secrets ever reach a line.

use std::cell::RefCell;
use std::io::Write;

use serde::Serialize;
use serde_json::Value;

use crate::chain::sender::{SendError, SentTransaction};

/// One action, as logged.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ActionEntry {
    /// Chain clock when the action was planned.
    pub chain_time: i64,
    pub action: &'static str,
    /// `SYMBOL:WINDOW` of the series.
    pub series: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_start: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boundary_ts: Option<i64>,
    /// `ok`, `failed` or `skipped`; the opening gate logs `open` or `paused`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_units: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee: Option<u64>,
    /// Net lamports that left the keeper and its market authority (fees included).
    pub lamports_spent: u64,
    /// Net lamports that came back to them (rent of closed accounts).
    pub lamports_returned: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Extra measurements, such as the lamports held by the AMM accounts after an open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured: Option<Value>,
}

impl ActionEntry {
    /// Fill in a send's outcome; `watched` deltas are summed into spent or returned.
    ///
    /// Example: `entry.with_send(sender.send(&ixs, &[], &watched))`.
    pub fn with_send(mut self, outcome: &Result<SentTransaction, SendError>) -> Self {
        match outcome {
            Ok(sent) => {
                let net: i128 = sent.balance_deltas.iter().sum();
                self.status = "ok";
                self.signature = Some(sent.signature.clone());
                self.compute_units = Some(sent.compute_units);
                self.fee = Some(sent.fee);
                self.lamports_spent = u64::try_from(-net.min(0)).unwrap_or(u64::MAX);
                self.lamports_returned = u64::try_from(net.max(0)).unwrap_or(u64::MAX);
            }
            Err(error) => {
                self.status = "failed";
                self.detail = Some(error.to_string());
            }
        }
        self
    }
}

/// Where action lines go.
pub trait ActionLog {
    /// Example: `log.record(&entry);`
    fn record(&self, entry: &ActionEntry);
}

/// Writes each entry as one JSON line (stdout in the binary).
pub struct JsonLinesLog<W: Write> {
    out: RefCell<W>,
}

impl<W: Write> JsonLinesLog<W> {
    /// Example: `let log = JsonLinesLog::new(std::io::stdout());`
    pub fn new(out: W) -> Self {
        JsonLinesLog {
            out: RefCell::new(out),
        }
    }

    /// The writer back, for tests.
    pub fn into_inner(self) -> W {
        self.out.into_inner()
    }
}

impl<W: Write> ActionLog for JsonLinesLog<W> {
    fn record(&self, entry: &ActionEntry) {
        let line =
            serde_json::to_string(entry).unwrap_or_else(|e| format!("{{\"log_error\":\"{e}\"}}"));
        let mut out = self.out.borrow_mut();
        // A full disk must not stop the loop; the chain keeps the record anyway.
        let _ = writeln!(out, "{line}").and_then(|_| out.flush());
    }
}

/// Keeps entries in memory, for tests.
#[derive(Default)]
pub struct MemoryLog {
    pub entries: RefCell<Vec<ActionEntry>>,
}

impl ActionLog for MemoryLog {
    fn record(&self, entry: &ActionEntry) {
        self.entries.borrow_mut().push(entry.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::RpcError;

    fn sent(deltas: Vec<i128>) -> Result<SentTransaction, SendError> {
        Ok(SentTransaction {
            signature: "sig".into(),
            compute_units: 900,
            fee: 5_000,
            balance_deltas: deltas,
        })
    }

    #[test]
    fn spent_and_returned_are_the_net_of_the_watched_accounts() {
        let open = ActionEntry::default().with_send(&sent(vec![-3_000_000, -20_000_000]));
        assert_eq!(
            (open.lamports_spent, open.lamports_returned),
            (23_000_000, 0)
        );
        let funding = ActionEntry::default().with_send(&sent(vec![-30_005_000, 30_000_000]));
        assert_eq!(
            (funding.lamports_spent, funding.lamports_returned),
            (5_000, 0)
        );
        let close = ActionEntry::default().with_send(&sent(vec![2_000_000, 0]));
        assert_eq!(
            (close.lamports_spent, close.lamports_returned),
            (0, 2_000_000)
        );
    }

    #[test]
    fn a_failure_keeps_the_reason() {
        let error = SendError::Refused(RpcError {
            method: "sendTransaction".into(),
            detail: "0x1772".into(),
        });
        let entry = ActionEntry::default().with_send(&Err(error));
        assert_eq!(entry.status, "failed");
        assert!(entry.detail.unwrap().contains("0x1772"));
    }

    #[test]
    fn each_entry_is_one_json_line_without_empty_fields() {
        let log = JsonLinesLog::new(Vec::new());
        let entry = ActionEntry {
            action: "resolve",
            series: "BTC/USD:300".into(),
            status: "ok",
            ..Default::default()
        };
        log.record(&entry);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("\"action\":\"resolve\"") && !text.contains("signature"));
    }
}
