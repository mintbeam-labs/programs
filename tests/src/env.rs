//! In-process Solana runtime (LiteSVM) with Mintbeam's programs and the deployed
//! third-party binaries loaded. No validator process, no network, no real keys.

use anchor_lang::prelude::Pubkey;
use anchor_lang::AccountDeserialize;
use litesvm::LiteSVM;
use solana_clock::Clock;
use solana_compute_budget_interface::ComputeBudgetInstruction;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_message::{Message, VersionedMessage};
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;

use std::path::PathBuf;

use crate::fixtures::{
    deployed_program_path, fixture_program_path, test_build_program_path, METAPLEX_ID,
};

/// The simulated chain starts here: 2026-12-06 10:10 UTC, 100 s before a 5-minute boundary.
pub const GENESIS_UNIX_TIME: i64 = 1_796_567_000;
/// Every transaction may use up to this many compute units; real usage is reported.
pub const TX_COMPUTE_LIMIT: u32 = 1_400_000;
/// Largest transaction the network accepts (IPv6 MTU minus headers).
pub const PACKET_DATA_SIZE: usize = 1_232;

/// What a successful transaction cost and returned.
#[derive(Debug, Clone)]
pub struct TxReport {
    pub compute_units: u64,
    /// Serialized transaction size; the network limit is [`PACKET_DATA_SIZE`] bytes.
    pub wire_bytes: usize,
    pub logs: Vec<String>,
    pub return_data: Vec<u8>,
}

/// Why a transaction failed, with its logs for diagnosis.
#[derive(Debug, Clone)]
pub struct TxFailure {
    pub error: solana_transaction::TransactionError,
    pub logs: Vec<String>,
}

/// A fresh chain per test (tests stay independent).
pub struct TestEnv {
    pub svm: LiteSVM,
    pub payer: Keypair,
}

impl TestEnv {
    /// Chain with feeds, predict, mock oracle, pm-AMM and Metaplex loaded.
    ///
    /// Example: `let mut env = TestEnv::new();`
    pub fn new() -> Self {
        let mut svm = LiteSVM::new();
        for (program_id, path) in program_binaries() {
            load_program(&mut svm, program_id, path);
        }
        let payer = Keypair::new();
        svm.airdrop(&payer.pubkey(), 100_000_000_000)
            .expect("airdrop to the local payer");
        let mut env = TestEnv { svm, payer };
        env.set_time(GENESIS_UNIX_TIME);
        env
    }

    /// Move the chain clock (and slot) to `unix_timestamp`.
    pub fn set_time(&mut self, unix_timestamp: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = unix_timestamp;
        clock.slot += 1;
        self.svm.set_sysvar(&clock);
    }

    /// Current chain time.
    pub fn now(&self) -> i64 {
        self.svm.get_sysvar::<Clock>().unix_timestamp
    }

    /// Send `instructions` paid by `self.payer`; `signers` are the extra signers.
    ///
    /// Example: `env.send(&[ix], &[&keeper])?.compute_units`.
    pub fn send(
        &mut self,
        instructions: &[Instruction],
        signers: &[&Keypair],
    ) -> Result<TxReport, TxFailure> {
        // A fresh blockhash keeps two identical transactions from colliding.
        self.svm.expire_blockhash();
        let tx = self.signed_transaction(instructions, signers);
        let wire_bytes = bincode::serialized_size(&tx).expect("transaction size") as usize;
        self.svm
            .send_transaction(tx)
            .map(|meta| report_of(meta, wire_bytes))
            .map_err(failure_of)
    }

    fn signed_transaction(
        &self,
        instructions: &[Instruction],
        signers: &[&Keypair],
    ) -> VersionedTransaction {
        let mut all = vec![ComputeBudgetInstruction::set_compute_unit_limit(
            TX_COMPUTE_LIMIT,
        )];
        all.extend_from_slice(instructions);
        let blockhash = self.svm.latest_blockhash();
        let message = Message::new_with_blockhash(&all, Some(&self.payer.pubkey()), &blockhash);
        let mut keys: Vec<&Keypair> = vec![&self.payer];
        keys.extend_from_slice(signers);
        VersionedTransaction::try_new(VersionedMessage::Legacy(message), &keys)
            .expect("sign transaction")
    }

    /// Give `address` lamports with a plain system transfer from nowhere (test only).
    pub fn fund(&mut self, address: &Pubkey, lamports: u64) {
        self.svm
            .airdrop(address, lamports)
            .expect("airdrop to a test account");
    }

    /// A new keypair holding 10 SOL.
    pub fn funded_keypair(&mut self) -> Keypair {
        let keypair = Keypair::new();
        self.fund(&keypair.pubkey(), 10_000_000_000);
        keypair
    }

    /// Lamports of `address` (0 when the account does not exist).
    pub fn lamports(&self, address: &Pubkey) -> u64 {
        self.svm
            .get_account(address)
            .map(|account| account.lamports)
            .unwrap_or(0)
    }

    /// Load a program binary at `program_id`, replacing any program already there.
    ///
    /// Example: `env.add_program_file(mintbeam_feeds::ID, deployed_program_path("mintbeam_feeds"));`
    pub fn add_program_file(&mut self, program_id: Pubkey, path: PathBuf) {
        load_program(&mut self.svm, program_id, path);
    }

    /// Deserialize an Anchor account; panics with the address if it is missing.
    pub fn read<T: AccountDeserialize>(&self, address: &Pubkey) -> T {
        let account = self
            .svm
            .get_account(address)
            .unwrap_or_else(|| panic!("account {address} not found"));
        T::try_deserialize(&mut account.data.as_slice())
            .unwrap_or_else(|e| panic!("account {address}: {e}"))
    }
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

/// Our two programs, the test double and the two deployed third-party binaries dumped
/// read-only from public clusters. `mintbeam_predict` is the release build
/// (`anchor build --arch v3`, `target/deploy`). The feeds program is the TEST build
/// with the `mock-oracle` feature and the mock oracle is a test-only build, both in
/// `target/test-sbf`; the release feeds build refuses mock sources (see
/// `tests/release_build.rs`).
fn program_binaries() -> [(Pubkey, PathBuf); 5] {
    [
        (
            mintbeam_feeds::ID,
            test_build_program_path("mintbeam_feeds"),
        ),
        (
            mintbeam_predict::ID,
            deployed_program_path("mintbeam_predict"),
        ),
        (mock_oracle::ID, test_build_program_path("mock_oracle")),
        (mintbeam_predict::pm_amm::ID, fixture_program_path("pm_amm")),
        (METAPLEX_ID, fixture_program_path("mpl_token_metadata")),
    ]
}

fn load_program(svm: &mut LiteSVM, program_id: Pubkey, path: PathBuf) {
    let bytes = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run `./scripts/test.sh` (it builds the release and test binaries)",
            path.display()
        )
    });
    check_sbpf_version(&path, &bytes);
    svm.add_program(program_id, &bytes)
        .unwrap_or_else(|e| panic!("load {}: {e:?}", path.display()));
}

/// The current v3 gate (5cC3foj77…) is active on both clusters, checked with Agave
/// 4.5 on 2026-12-07. Older CLIs knew a superseded gate and misreported support.
/// Existing v0 fixtures remain executable; only new deployments require v3.
fn check_sbpf_version(path: &std::path::Path, elf: &[u8]) {
    let flags = elf
        .get(ELF64_FLAGS_OFFSET..ELF64_FLAGS_OFFSET + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if !flags.is_some_and(|version| version <= MAX_DEPLOYABLE_SBPF) {
        panic!(
            "{}: SBPF version {:?}, expected <= v{MAX_DEPLOYABLE_SBPF}; rebuild with `./scripts/test.sh`",
            path.display(),
            flags
        );
    }
}

/// `e_flags` of an ELF64 header, where SBF records its SBPF version.
const ELF64_FLAGS_OFFSET: usize = 0x30;
/// Highest SBPF version active on devnet and mainnet (v3, feature 5cC3foj77…).
const MAX_DEPLOYABLE_SBPF: u32 = 3;

fn report_of(meta: litesvm::types::TransactionMetadata, wire_bytes: usize) -> TxReport {
    TxReport {
        compute_units: meta.compute_units_consumed,
        wire_bytes,
        logs: meta.logs,
        return_data: meta.return_data.data,
    }
}

fn failure_of(failed: litesvm::types::FailedTransactionMetadata) -> TxFailure {
    TxFailure {
        error: failed.err,
        logs: failed.meta.logs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ELF64 header stub whose `e_flags` carries `version`.
    fn elf_with_sbpf(version: u32) -> Vec<u8> {
        let mut header = vec![0u8; 64];
        header[ELF64_FLAGS_OFFSET..ELF64_FLAGS_OFFSET + 4].copy_from_slice(&version.to_le_bytes());
        header
    }

    #[test]
    fn sbpf_v1_binaries_are_accepted() {
        check_sbpf_version(std::path::Path::new("v1.so"), &elf_with_sbpf(1));
    }

    #[test]
    fn sbpf_v3_binaries_are_accepted() {
        let path: &std::path::Path = std::path::Path::new("v3.so");
        check_sbpf_version(path, &elf_with_sbpf(3));
    }

    #[test]
    #[should_panic(expected = "rebuild with `./scripts/test.sh`")]
    fn sbpf_v4_binaries_are_refused_with_the_fix() {
        let path: &std::path::Path = std::path::Path::new("v4.so");
        check_sbpf_version(path, &elf_with_sbpf(4));
    }

    #[test]
    #[should_panic(expected = "SBPF version None, expected <= v3")]
    fn truncated_headers_are_refused() {
        let path: &std::path::Path = std::path::Path::new("truncated.so");
        check_sbpf_version(path, &[0; 12]);
    }

    #[test]
    fn the_real_deployed_amm_is_sbpf_v0() {
        let elf = std::fs::read(fixture_program_path("pm_amm")).expect("AMM fixture");
        let flags = &elf[ELF64_FLAGS_OFFSET..ELF64_FLAGS_OFFSET + 4];
        assert_eq!(flags, &[0, 0, 0, 0]);
    }
}
