//! Sign, send, confirm and measure one transaction.

use std::fmt;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

use super::{RpcError, SignatureState, SolanaRpc, TransactionMeta, Waiter};

/// Status polls before a sent transaction counts as unconfirmed (about 45 s).
const CONFIRMATION_POLLS: u32 = 90;
/// Polls for the confirmed transaction's meta (some nodes serve it a little later).
const META_POLLS: u32 = 20;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// What one confirmed transaction did, measured from the cluster's own record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentTransaction {
    pub signature: String,
    pub compute_units: u64,
    pub fee: u64,
    /// Balance change of each watched account, in the order given (0 if absent).
    pub balance_deltas: Vec<i128>,
}

/// Why a transaction did not land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Refused before landing (preflight simulation, or the RPC call failed).
    Refused(RpcError),
    /// Landed and failed.
    Failed { signature: String, detail: String },
    /// Sent but not confirmed within the polling window; it may still land.
    Unconfirmed { signature: String },
}

impl fmt::Display for SendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::Refused(error) => write!(formatter, "refused: {error}"),
            SendError::Failed { signature, detail } => {
                write!(formatter, "failed {signature}: {detail}")
            }
            SendError::Unconfirmed { signature } => write!(formatter, "unconfirmed {signature}"),
        }
    }
}

/// Sends transactions paid by one keypair.
pub struct TransactionSender<'a> {
    rpc: &'a dyn SolanaRpc,
    waiter: &'a dyn Waiter,
    payer: &'a Keypair,
}

impl<'a> TransactionSender<'a> {
    /// Example: `let sender = TransactionSender::new(&rpc, &ThreadWaiter, &keeper);`
    pub fn new(rpc: &'a dyn SolanaRpc, waiter: &'a dyn Waiter, payer: &'a Keypair) -> Self {
        TransactionSender { rpc, waiter, payer }
    }

    /// The payer's address.
    pub fn payer(&self) -> Pubkey {
        self.payer.pubkey()
    }

    /// Send `instructions`, signed by the payer and `extra_signers`; measure `watched`.
    ///
    /// Example: `sender.send(&[capture], &[], &[keeper, market_authority])?`.
    pub fn send(
        &self,
        instructions: &[Instruction],
        extra_signers: &[&Keypair],
        watched: &[Pubkey],
    ) -> Result<SentTransaction, SendError> {
        let transaction = self.sign(instructions, extra_signers)?;
        let signature = self
            .rpc
            .send_transaction(&transaction)
            .map_err(SendError::Refused)?;
        self.confirm(&signature)?;
        let meta = self.meta(&signature)?;
        Ok(SentTransaction {
            compute_units: meta.compute_units,
            fee: meta.fee,
            balance_deltas: balance_deltas(&meta, watched),
            signature,
        })
    }

    fn sign(
        &self,
        instructions: &[Instruction],
        extra: &[&Keypair],
    ) -> Result<Transaction, SendError> {
        let blockhash = self.rpc.latest_blockhash().map_err(SendError::Refused)?;
        let mut signers: Vec<&Keypair> = vec![self.payer];
        signers.extend_from_slice(extra);
        let payer = self.payer.pubkey();
        Ok(Transaction::new_signed_with_payer(
            instructions,
            Some(&payer),
            &signers,
            blockhash,
        ))
    }

    fn confirm(&self, signature: &str) -> Result<(), SendError> {
        for _ in 0..CONFIRMATION_POLLS {
            match self.rpc.signature_state(signature) {
                Ok(SignatureState::Confirmed) => return Ok(()),
                Ok(SignatureState::Failed(detail)) => {
                    let signature = signature.to_string();
                    return Err(SendError::Failed { signature, detail });
                }
                _ => self.waiter.wait(POLL_INTERVAL),
            }
        }
        let signature = signature.to_string();
        Err(SendError::Unconfirmed { signature })
    }

    fn meta(&self, signature: &str) -> Result<TransactionMeta, SendError> {
        for _ in 0..META_POLLS {
            if let Ok(Some(meta)) = self.rpc.transaction_meta(signature) {
                return Ok(meta);
            }
            self.waiter.wait(POLL_INTERVAL);
        }
        let signature = signature.to_string();
        Err(SendError::Unconfirmed { signature })
    }
}

/// Post minus pre balance of each watched account (0 when the transaction did not touch it).
///
/// Example: `balance_deltas(&meta, &[keeper])[0] == -5_000` for a plain fee.
pub fn balance_deltas(meta: &TransactionMeta, watched: &[Pubkey]) -> Vec<i128> {
    watched
        .iter()
        .map(|address| {
            let index = meta.account_keys.iter().position(|key| key == address);
            let delta = |i: usize| -> Option<i128> {
                Some(
                    i128::from(*meta.post_balances.get(i)?)
                        - i128::from(*meta.pre_balances.get(i)?),
                )
            };
            index.and_then(delta).unwrap_or(0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::fakes::{FakeSolanaRpc, NoWait};

    fn memo_like(payer: &Pubkey) -> Instruction {
        solana_system_interface::instruction::transfer(payer, &Pubkey::new_unique(), 1)
    }

    #[test]
    fn a_confirmed_transaction_reports_fee_units_and_payer_delta() {
        let (rpc, payer) = (FakeSolanaRpc::default(), Keypair::new());
        rpc.set_fee_payer_cost(5_000);
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let sent = sender
            .send(&[memo_like(&payer.pubkey())], &[], &[payer.pubkey()])
            .unwrap();
        assert_eq!(
            (sent.fee, sent.compute_units, sent.balance_deltas),
            (5_000, 1_000, vec![-5_000])
        );
        assert_eq!(rpc.sent().len(), 1);
    }

    #[test]
    fn a_refused_transaction_names_the_reason_and_sends_nothing() {
        let (rpc, payer) = (FakeSolanaRpc::default(), Keypair::new());
        rpc.refuse_next_send("custom program error: 0x1772");
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let error = sender
            .send(&[memo_like(&payer.pubkey())], &[], &[])
            .unwrap_err();
        assert!(error.to_string().contains("0x1772"));
        assert!(rpc.sent().is_empty());
    }

    #[test]
    fn untouched_watched_accounts_change_by_zero() {
        let meta = TransactionMeta {
            fee: 0,
            compute_units: 0,
            account_keys: vec![Pubkey::new_unique()],
            pre_balances: vec![10],
            post_balances: vec![4],
        };
        let deltas = balance_deltas(&meta, &[meta.account_keys[0], Pubkey::new_unique()]);
        assert_eq!(deltas, vec![-6, 0]);
    }
}
