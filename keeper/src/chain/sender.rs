//! Sign, send, confirm and measure one transaction.

use std::fmt;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

use super::{RecentBlockhash, RpcError, SignatureState, SolanaRpc, TransactionMeta, Waiter};

/// Safety cap on status polls (about 2 minutes); expiry normally ends the wait first.
const MAX_STATUS_POLLS: u32 = 240;
/// Polls for the finalized transaction's meta (some nodes serve it a little later).
const META_POLLS: u32 = 20;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// What one finalized transaction did, measured from the cluster's own record.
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
    /// Landed and failed: the cluster charged its fee all the same. `charged` is its record
    /// (fee, units, watched balances), `None` when the meta could not be read.
    Failed {
        signature: String,
        detail: String,
        charged: Option<SentTransaction>,
    },
    /// Its blockhash expired before it landed: it never will, so a retry is safe.
    Expired { signature: String },
    /// Still pending when the polling cap ran out; it may still land.
    Unconfirmed { signature: String },
}

impl fmt::Display for SendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::Refused(error) => write!(formatter, "refused: {error}"),
            SendError::Failed {
                signature,
                detail,
                charged,
            } => {
                write!(formatter, "failed {signature}: {detail}")?;
                match charged {
                    Some(sent) => write!(formatter, " ({} lamports charged)", sent.fee),
                    None => write!(formatter, " (its fee could not be read)"),
                }
            }
            SendError::Expired { signature } => {
                write!(formatter, "expired before landing {signature}")
            }
            SendError::Unconfirmed { signature } => write!(formatter, "unconfirmed {signature}"),
        }
    }
}

impl SendError {
    /// What a transaction that landed and failed was charged; `None` for every other error,
    /// where nothing landed or nothing is known to have landed.
    ///
    /// Example: `error.charged().map_or(0, |sent| sent.fee)`.
    pub fn charged(self) -> Option<SentTransaction> {
        match self {
            SendError::Failed { charged, .. } => charged,
            _ => None,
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
        let blockhash = self.rpc.latest_blockhash().map_err(SendError::Refused)?;
        let transaction = self.sign(instructions, extra_signers, &blockhash);
        let signature = self
            .rpc
            .send_transaction(&transaction)
            .map_err(SendError::Refused)?;
        let landing = self.await_finalized(&signature, blockhash.last_valid_block_height);
        self.measured_landing(landing, &signature, watched)
    }

    /// The record of a finalized transaction, or the failure of one that landed and failed
    /// with the record of what it was charged.
    fn measured_landing(
        &self,
        landing: Result<(), SendError>,
        signature: &str,
        watched: &[Pubkey],
    ) -> Result<SentTransaction, SendError> {
        match landing {
            Err(SendError::Failed {
                signature, detail, ..
            }) => Err(SendError::Failed {
                charged: self.measured(&signature, watched).ok(),
                signature,
                detail,
            }),
            landing => landing.and_then(|()| self.measured(signature, watched)),
        }
    }

    /// The cluster's record of a landed transaction, succeeded or failed: its fee, units
    /// and the balance change of each watched account.
    fn measured(&self, signature: &str, watched: &[Pubkey]) -> Result<SentTransaction, SendError> {
        let meta = self.meta(signature)?;
        Ok(SentTransaction {
            compute_units: meta.compute_units,
            fee: meta.fee,
            balance_deltas: balance_deltas(&meta, watched),
            signature: signature.to_string(),
        })
    }

    fn sign(
        &self,
        instructions: &[Instruction],
        extra: &[&Keypair],
        blockhash: &RecentBlockhash,
    ) -> Transaction {
        let mut signers: Vec<&Keypair> = vec![self.payer];
        signers.extend_from_slice(extra);
        let payer = self.payer.pubkey();
        Transaction::new_signed_with_payer(instructions, Some(&payer), &signers, blockhash.hash)
    }

    /// Wait until the transaction is finalized, fails, or can no longer land.
    fn await_finalized(
        &self,
        signature: &str,
        last_valid_block_height: u64,
    ) -> Result<(), SendError> {
        for _ in 0..MAX_STATUS_POLLS {
            if let Some(outcome) = self.landed(signature) {
                return outcome;
            }
            if self.expired(last_valid_block_height) {
                // The status read above may predate a landing in the last valid block.
                let expired = Err(SendError::Expired {
                    signature: signature.to_string(),
                });
                return self.landed(signature).unwrap_or(expired);
            }
            self.waiter.wait(POLL_INTERVAL);
        }
        Err(SendError::Unconfirmed {
            signature: signature.to_string(),
        })
    }

    /// `Some` once the cluster has finalized the transaction or recorded its failure.
    fn landed(&self, signature: &str) -> Option<Result<(), SendError>> {
        match self.rpc.signature_state(signature) {
            Ok(SignatureState::Finalized) => Some(Ok(())),
            Ok(SignatureState::Failed(detail)) => {
                let signature = signature.to_string();
                let charged = None;
                Some(Err(SendError::Failed {
                    signature,
                    detail,
                    charged,
                }))
            }
            _ => None,
        }
    }

    fn expired(&self, last_valid_block_height: u64) -> bool {
        let height = self.rpc.block_height();
        height.is_ok_and(|height| height > last_valid_block_height)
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
    fn a_transaction_that_landed_and_failed_reports_what_it_was_charged() {
        let (rpc, payer) = (FakeSolanaRpc::default(), Keypair::new());
        rpc.set_fee_payer_cost(5_100);
        rpc.fail_next_landing("custom program error: 0x1772");
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let error = sender
            .send(&[memo_like(&payer.pubkey())], &[], &[payer.pubkey()])
            .unwrap_err();
        assert!(error.to_string().contains("0x1772"), "{error}");
        assert!(
            error.to_string().contains("5100 lamports charged"),
            "{error}"
        );
        let charged = error.charged().expect("a landed failure was charged");
        assert_eq!((charged.fee, charged.balance_deltas), (5_100, vec![-5_100]));
    }

    #[test]
    fn a_transaction_whose_blockhash_expired_is_reported_as_safe_to_retry() {
        let (rpc, payer) = (FakeSolanaRpc::default(), Keypair::new());
        rpc.drop_sends_at_height(crate::chain::fakes::FAKE_LAST_VALID_BLOCK_HEIGHT + 1);
        let sender = TransactionSender::new(&rpc, &NoWait, &payer);
        let error = sender
            .send(&[memo_like(&payer.pubkey())], &[], &[])
            .unwrap_err();
        assert!(matches!(error, SendError::Expired { .. }), "{error}");
        assert_eq!(error.charged(), None, "it never landed");
    }

    #[test]
    fn untouched_watched_accounts_change_by_zero() {
        let meta = TransactionMeta {
            return_data: None,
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
