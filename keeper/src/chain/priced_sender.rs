//! Sending with a priority fee, for the mainnet commands. Each transaction is first
//! simulated with the largest compute budget, then sent with its unit limit set to what it
//! used plus a margin and its unit price set from the command line. The priority fee is
//! `limit × price / 10^6` lamports, so a measured limit keeps it to what the work needs.

use anchor_lang::prelude::Pubkey;
use solana_compute_budget_interface::ComputeBudgetInstruction;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_transaction::Transaction;

use super::sender::{SendError, SentTransaction, TransactionSender};
use super::SolanaRpc;
use crate::dex_price_read::telling_logs;

/// Why a priced transaction did not land as asked, and what it was charged all the same:
/// one that landed and failed paid its fee, which a spending ceiling must count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedFailure {
    pub detail: String,
    pub charged: Option<PricedTransaction>,
}

impl From<String> for PricedFailure {
    fn from(detail: String) -> Self {
        PricedFailure {
            detail,
            charged: None,
        }
    }
}

impl std::fmt::Display for PricedFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

/// The most compute units one transaction may request.
pub const MAX_COMPUTE_UNITS: u32 = 1_400_000;
/// Units added to the simulated use: the landing state may differ a little (a newer price).
pub const COMPUTE_MARGIN_PERCENT: u64 = 10;
const COMPUTE_MARGIN_UNITS: u64 = 1_000;
const MICRO_LAMPORTS_PER_LAMPORT: u128 = 1_000_000;

/// A sent transaction and what its compute budget asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedTransaction {
    pub sent: SentTransaction,
    pub compute_unit_limit: u32,
    pub micro_lamports_per_unit: u64,
}

impl PricedTransaction {
    /// Example: `priced.priority_lamports() <= priced.sent.fee`.
    pub fn priority_lamports(&self) -> u64 {
        priority_lamports(self.compute_unit_limit, self.micro_lamports_per_unit)
    }
}

/// `limit × price` in lamports, rounded up as the runtime charges it.
///
/// Example: `priority_lamports(200_000, 1_000) == 200`.
pub fn priority_lamports(limit: u32, micro_lamports_per_unit: u64) -> u64 {
    let micro = u128::from(limit) * u128::from(micro_lamports_per_unit);
    u64::try_from(micro.div_ceil(MICRO_LAMPORTS_PER_LAMPORT)).unwrap_or(u64::MAX)
}

/// The two compute budget instructions every priced transaction starts with.
///
/// Example: `budget_instructions(MAX_COMPUTE_UNITS, u64::MAX)` reserves their size.
pub fn budget_instructions(limit: u32, micro_lamports_per_unit: u64) -> Vec<Instruction> {
    vec![
        ComputeBudgetInstruction::set_compute_unit_limit(limit),
        ComputeBudgetInstruction::set_compute_unit_price(micro_lamports_per_unit),
    ]
}

/// The limit for a transaction that simulated at `units`.
///
/// Example: `unit_limit_for(100_000) == 111_000`.
pub fn unit_limit_for(units: u64) -> u32 {
    let limit = units + units * COMPUTE_MARGIN_PERCENT / 100 + COMPUTE_MARGIN_UNITS;
    u32::try_from(limit)
        .unwrap_or(MAX_COMPUTE_UNITS)
        .min(MAX_COMPUTE_UNITS)
}

/// Simulate, then send `instructions` with a measured limit at `micro_lamports_per_unit`.
/// A transaction that lands and fails is an error carrying what it was charged.
///
/// Example: `send_priced(&sender, &rpc, &[ix], &[&encoded], &[payer], 1_000)?.sent.fee`.
pub fn send_priced(
    sender: &TransactionSender,
    rpc: &dyn SolanaRpc,
    instructions: &[Instruction],
    extra_signers: &[&Keypair],
    watched: &[Pubkey],
    micro_lamports_per_unit: u64,
) -> Result<PricedTransaction, PricedFailure> {
    let probe = with_budget(MAX_COMPUTE_UNITS, micro_lamports_per_unit, instructions);
    let units = simulated_units(rpc, &probe, &sender.payer())?;
    let compute_unit_limit = unit_limit_for(units);
    let budgeted = with_budget(compute_unit_limit, micro_lamports_per_unit, instructions);
    let priced = |sent| PricedTransaction {
        sent,
        compute_unit_limit,
        micro_lamports_per_unit,
    };
    let sent = sender.send(&budgeted, extra_signers, watched);
    sent.map(priced).map_err(|error| failure_of(error, priced))
}

/// A send error as the priced sender reports it, with what a landed failure was charged.
fn failure_of(
    error: SendError,
    priced: impl Fn(SentTransaction) -> PricedTransaction,
) -> PricedFailure {
    let detail = error.to_string();
    let charged = error.charged().map(priced);
    PricedFailure { detail, charged }
}

/// `instructions` behind the two compute budget instructions.
fn with_budget(
    limit: u32,
    micro_lamports_per_unit: u64,
    instructions: &[Instruction],
) -> Vec<Instruction> {
    let mut budgeted = budget_instructions(limit, micro_lamports_per_unit);
    budgeted.extend_from_slice(instructions);
    budgeted
}

/// Units the transaction uses on the cluster's state now; a failing simulation is an error
/// that names the program's own explanation, and nothing is sent.
fn simulated_units(
    rpc: &dyn SolanaRpc,
    instructions: &[Instruction],
    payer: &Pubkey,
) -> Result<u64, String> {
    let transaction = Transaction::new_unsigned(Message::new(instructions, Some(payer)));
    let simulation = rpc
        .simulate_transaction(&transaction)
        .map_err(|e| e.to_string())?;
    match simulation.error {
        None => Ok(simulation.compute_units),
        Some(error) => Err(format!(
            "simulation failed: {error} {:?}, expected success before sending",
            telling_logs(&simulation.logs)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::{FakeSolanaRpc, NoWait};
    use crate::chain::Simulation;
    use solana_signer::Signer;

    fn transfer(payer: &Pubkey) -> Instruction {
        solana_system_interface::instruction::transfer(payer, &Pubkey::new_unique(), 1)
    }

    #[test]
    fn the_limit_is_the_simulated_use_plus_a_margin_and_never_above_the_maximum() {
        assert_eq!(unit_limit_for(100_000), 111_000);
        assert_eq!(unit_limit_for(0), 1_000);
        assert_eq!(unit_limit_for(1_399_000), MAX_COMPUTE_UNITS);
    }

    #[test]
    fn the_priority_fee_rounds_up_to_whole_lamports() {
        assert_eq!(priority_lamports(200_000, 1_000), 200);
        assert_eq!(priority_lamports(1, 1), 1);
        assert_eq!(priority_lamports(MAX_COMPUTE_UNITS, 0), 0);
    }

    #[test]
    fn a_priced_send_simulates_then_sends_with_the_measured_budget() {
        let rpc = FakeSolanaRpc::default();
        rpc.set_simulation(Simulation {
            compute_units: 50_000,
            ..Default::default()
        });
        let payer = Keypair::new();
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let priced =
            send_priced(&sender, &rpc, &[transfer(&payer.pubkey())], &[], &[], 2_000).unwrap();
        assert_eq!(
            (priced.compute_unit_limit, priced.priority_lamports()),
            (56_000, 112)
        );
        let probe = &rpc.simulated()[0].message.instructions[0].data;
        assert_eq!(
            probe,
            &budget_instructions(MAX_COMPUTE_UNITS, 2_000)[0].data
        );
        let sent = &rpc.sent()[0].message.instructions;
        assert_eq!(sent[0].data, budget_instructions(56_000, 2_000)[0].data);
        assert_eq!(sent[1].data, budget_instructions(56_000, 2_000)[1].data);
    }

    #[test]
    fn a_failing_simulation_sends_nothing_and_names_the_logs() {
        let rpc = FakeSolanaRpc::default();
        let logs = vec!["Program log: age=99s, expected <= 60s".to_string()];
        rpc.set_simulation(Simulation {
            error: Some("Custom(1)".into()),
            logs,
            ..Default::default()
        });
        let payer = Keypair::new();
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let error =
            send_priced(&sender, &rpc, &[transfer(&payer.pubkey())], &[], &[], 0).unwrap_err();
        assert!(
            error.detail.contains("Custom(1)") && error.detail.contains("age=99s"),
            "{error}"
        );
        assert_eq!(error.charged, None);
        assert!(rpc.sent().is_empty());
    }

    #[test]
    fn a_transaction_that_landed_and_failed_carries_its_charge_and_budget() {
        let rpc = FakeSolanaRpc::default();
        rpc.set_simulation(Simulation {
            compute_units: 40_000,
            ..Default::default()
        });
        rpc.set_fee_payer_cost(5_045);
        rpc.fail_next_landing("custom program error: 0x1772");
        let payer = Keypair::new();
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let watched = [payer.pubkey()];
        let ix = transfer(&payer.pubkey());
        let error = send_priced(&sender, &rpc, &[ix], &[], &watched, 1_000).unwrap_err();
        assert!(error.detail.contains("0x1772"), "{error}");
        let charged = error.charged.expect("charged");
        let measured = (
            charged.sent.fee,
            charged.compute_unit_limit,
            charged.sent.balance_deltas,
        );
        assert_eq!(measured, (5_045, 45_000, vec![-5_045]));
    }
}
