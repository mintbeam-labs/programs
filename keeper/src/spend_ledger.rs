//! Lamports `publish-mainnet-prices` spent in the last 24 hours, for its daily cap. Each
//! publication appends one JSON line (`{"unix_ms": …, "lamports": …}`) to a ledger file,
//! and the file is read back at start-up, so a restart, a crash loop included, does not
//! reset the cap. Lines older than a day are ignored, never rewritten.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::open_ledger::DAY_SECS;

const DAY_MS: i64 = DAY_SECS * 1_000;

/// Where the ledger's lines live. [`FileLedgerStore`] in production, [`MemoryLedgerStore`]
/// in tests and in a rehearsal run without a file.
pub trait LedgerStore {
    /// Every line written so far; empty when nothing was.
    ///
    /// Example: `store.read_lines()?.lines().count()`.
    fn read_lines(&self) -> Result<String, String>;
    /// Append one line (without its newline).
    ///
    /// Example: `store.append(r#"{"unix_ms":1,"lamports":5000}"#)?;`
    fn append(&self, line: &str) -> Result<(), String>;
    /// Fails unless lines can be appended. Checked at load, before anything is spent: a
    /// publication whose fees cannot be recorded would escape the daily cap, and under a
    /// restart policy each restart would publish once more, unrecorded.
    ///
    /// Example: `store.check_appendable()?;`
    fn check_appendable(&self) -> Result<(), String>;
}

/// A ledger file; a missing file is an empty ledger.
pub struct FileLedgerStore {
    path: PathBuf,
}

impl FileLedgerStore {
    /// Example: `FileLedgerStore::new(PathBuf::from("/state/spend.jsonl"))`.
    pub fn new(path: PathBuf) -> Self {
        FileLedgerStore { path }
    }

    fn open_to_append(&self) -> Result<std::fs::File, String> {
        let path = self.path.display();
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("opening {path} to append: {e}; expected a file in a folder the publisher's user can write"))
    }
}

impl LedgerStore for FileLedgerStore {
    fn read_lines(&self) -> Result<String, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("reading {}: {e}", self.path.display())),
        }
    }

    fn append(&self, line: &str) -> Result<(), String> {
        let mut file = self.open_to_append()?;
        writeln!(file, "{line}").map_err(|e| format!("writing {}: {e}", self.path.display()))
    }

    fn check_appendable(&self) -> Result<(), String> {
        self.open_to_append().map(|_| ())
    }
}

/// Lines kept in memory: a named fake, and the store of a rehearsal without a file.
#[derive(Default)]
pub struct MemoryLedgerStore {
    lines: RefCell<String>,
}

impl LedgerStore for MemoryLedgerStore {
    fn read_lines(&self) -> Result<String, String> {
        Ok(self.lines.borrow().clone())
    }

    fn append(&self, line: &str) -> Result<(), String> {
        self.lines.borrow_mut().push_str(&format!("{line}\n"));
        Ok(())
    }

    fn check_appendable(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Spending entries of the last day, backed by a store.
pub struct SpendLedger<'a> {
    store: &'a dyn LedgerStore,
    entries: RefCell<Vec<(i64, u64)>>,
}

impl<'a> SpendLedger<'a> {
    /// The ledger as `store` holds it; a malformed line is an error naming it.
    ///
    /// Example: `let ledger = SpendLedger::load(&FileLedgerStore::new(path))?;`
    pub fn load(store: &'a dyn LedgerStore) -> Result<Self, String> {
        store.check_appendable()?;
        let text = store.read_lines()?;
        let entries = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(entry_of)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SpendLedger {
            store,
            entries: RefCell::new(entries),
        })
    }

    /// Lamports recorded in the 24 hours before `now_ms`.
    ///
    /// Example: `ledger.spent_in_day(clock.unix_ms()) + estimate <= cap`.
    pub fn spent_in_day(&self, now_ms: i64) -> u64 {
        let entries = self.entries.borrow();
        let recent = entries.iter().filter(|(at, _)| *at > now_ms - DAY_MS);
        recent.map(|(_, lamports)| *lamports).sum()
    }

    /// Record `lamports` spent at `now_ms`, in the store first.
    ///
    /// Example: `ledger.record(clock.unix_ms(), publication.lamports)?;`
    pub fn record(&self, now_ms: i64, lamports: u64) -> Result<(), String> {
        let line = json!({"unix_ms": now_ms, "lamports": lamports}).to_string();
        self.store.append(&line)?;
        self.entries.borrow_mut().push((now_ms, lamports));
        Ok(())
    }
}

fn entry_of(line: &str) -> Result<(i64, u64), String> {
    let shape = r#"{"unix_ms": <ms>, "lamports": <n>}"#;
    let value: Value = serde_json::from_str(line)
        .map_err(|e| format!("ledger line '{line:.80}' is not JSON ({e}), expected {shape}"))?;
    match (value["unix_ms"].as_i64(), value["lamports"].as_u64()) {
        (Some(at), Some(lamports)) => Ok((at, lamports)),
        _ => Err(format!("ledger line '{line:.80}', expected {shape}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_940_000_000;

    #[test]
    fn only_the_last_day_counts() {
        let store = MemoryLedgerStore::default();
        let ledger = SpendLedger::load(&store).unwrap();
        ledger.record(NOW - DAY_MS, 7_000).unwrap();
        ledger.record(NOW - 1, 20_000).unwrap();
        ledger.record(NOW, 5_000).unwrap();
        assert_eq!(ledger.spent_in_day(NOW), 25_000);
        assert_eq!(ledger.spent_in_day(NOW + DAY_MS), 0);
    }

    #[test]
    fn a_reloaded_ledger_keeps_what_was_spent() {
        let store = MemoryLedgerStore::default();
        SpendLedger::load(&store)
            .unwrap()
            .record(NOW, 30_000)
            .unwrap();
        let reloaded = SpendLedger::load(&store).unwrap();
        assert_eq!(reloaded.spent_in_day(NOW + 1), 30_000);
    }

    #[test]
    fn a_malformed_line_is_refused_with_the_line() {
        let store = MemoryLedgerStore::default();
        store.append(r#"{"unix_ms": "x", "lamports": 1}"#).unwrap();
        let error = SpendLedger::load(&store).err().unwrap();
        assert!(
            error.contains(r#""x""#) && error.contains("expected"),
            "{error}"
        );
    }

    #[test]
    fn a_file_store_appends_and_a_missing_file_is_empty() {
        let folder = std::env::temp_dir().join(format!("spend-ledger-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let store = FileLedgerStore::new(folder.join("spend.jsonl"));
        assert_eq!(store.read_lines().unwrap(), "");
        store.append("one").unwrap();
        store.append("two").unwrap();
        assert_eq!(store.read_lines().unwrap(), "one\ntwo\n");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_ledger_that_cannot_be_written_refuses_to_load() {
        let missing =
            std::env::temp_dir().join(format!("spend-ledger-absent-{}", std::process::id()));
        let store = FileLedgerStore::new(missing.join("spend.jsonl"));
        let error = SpendLedger::load(&store).err().unwrap();
        assert!(
            error.contains("spend.jsonl") && error.contains("expected a file in a folder"),
            "{error}"
        );
        assert!(
            !missing.exists(),
            "nothing is created outside the given folder"
        );
    }
}
