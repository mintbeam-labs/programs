//! Accounts dumped read-only from mainnet-beta with
//! `solana -C tests/fixtures/solana-cli.yml account -u m <address> --output json`.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use base64::Engine;
use serde::Deserialize;
use solana_account::Account;

#[derive(Deserialize)]
struct DumpFile {
    pubkey: String,
    account: DumpedAccount,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DumpedAccount {
    lamports: u64,
    /// `[base64 data, "base64"]`, as the CLI writes it.
    data: (String, String),
    owner: String,
    executable: bool,
    rent_epoch: u64,
}

/// `tests/fixtures/pyth/accounts/<address>.json`.
///
/// Example: `pyth_account_dump_path(&GUARDIAN_SET_1)`.
pub fn pyth_account_dump_path(address: &Pubkey) -> PathBuf {
    crate::fixtures::workspace_root()
        .join("tests/fixtures/pyth/accounts")
        .join(format!("{address}.json"))
}

/// Read one dump; panics with the path and the expected shape on bad input.
///
/// Example: `let (address, account) = load_account_dump(&pyth_account_dump_path(&config));`
pub fn load_account_dump(path: &Path) -> (Pubkey, Account) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let dump: DumpFile = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; expected `solana account --output json`",
            path.display()
        )
    });
    (pubkey(&dump.pubkey, path), account_of(&dump.account, path))
}

fn account_of(dumped: &DumpedAccount, path: &Path) -> Account {
    let (encoded, encoding) = &dumped.data;
    assert_eq!(
        encoding,
        "base64",
        "{}: data encoding {encoding:?}, expected base64",
        path.display()
    );
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap_or_else(|e| panic!("{}: data is not base64: {e}", path.display()));
    Account {
        lamports: dumped.lamports,
        data,
        owner: pubkey(&dumped.owner, path),
        executable: dumped.executable,
        rent_epoch: dumped.rent_epoch,
    }
}

fn pubkey(text: &str, path: &Path) -> Pubkey {
    Pubkey::from_str(text)
        .unwrap_or_else(|e| panic!("{}: {text:?} is not a pubkey: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyth_receiver::GUARDIAN_SET_1;

    #[test]
    fn the_guardian_set_dump_decodes_with_its_owner_and_size() {
        let (address, account) = load_account_dump(&pyth_account_dump_path(&GUARDIAN_SET_1));
        assert_eq!(address, GUARDIAN_SET_1);
        assert_eq!(account.data.len(), 124);
        assert_eq!(account.owner, crate::pyth_receiver::WORMHOLE_RECEIVER_ID);
    }
}
