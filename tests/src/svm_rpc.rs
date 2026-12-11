//! The keeper's `SolanaRpc` answered by a LiteSVM chain, so the keeper's own code (its
//! sender, its reads, `publish_groups`) runs against the real deployed binaries. A send
//! that would fail is refused with its error and logs, as a cluster's preflight refuses it,
//! and costs nothing; one that lands is finalized at once, and its meta carries the fee
//! and the balances of its accounts before and after, as `getTransaction` reports them.

use std::cell::{RefCell, RefMut};
use std::collections::HashMap;

use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::chain::{
    ChainAccount, RecentBlockhash, RpcError, SignatureState, Simulation, SolanaRpc, TransactionMeta,
};
use solana_transaction::Transaction;

use crate::env::TestEnv;

/// A LiteSVM chain behind the keeper's RPC interface.
pub struct SvmRpc {
    env: RefCell<TestEnv>,
    landed: RefCell<HashMap<String, TransactionMeta>>,
}

impl SvmRpc {
    /// Takes over `env`. Signatures are not verified, because the keeper simulates unsigned
    /// transactions as the RPC's `simulateTransaction` allows and LiteSVM sets this for the
    /// whole chain; every transaction the keeper sends is still signed by its sender.
    ///
    /// Example: `let rpc = SvmRpc::new(oracle_env()); rpc.env().fund(&address, 890_880);`
    pub fn new(mut env: TestEnv) -> Self {
        env.svm = std::mem::take(&mut env.svm).with_sigverify(false);
        SvmRpc {
            env: RefCell::new(env),
            landed: RefCell::new(HashMap::new()),
        }
    }

    /// The chain, to set it up or read it between keeper calls.
    ///
    /// Example: `rpc.env().set_time(REAL_CLOSE + 2);`
    pub fn env(&self) -> RefMut<'_, TestEnv> {
        self.env.borrow_mut()
    }

    fn balances(&self, keys: &[Pubkey]) -> Vec<u64> {
        let env = self.env.borrow();
        keys.iter().map(|key| env.lamports(key)).collect()
    }

    /// What `getTransaction` would report of a landed transaction.
    fn record_of(
        &self,
        meta: litesvm::types::TransactionMetadata,
        account_keys: Vec<Pubkey>,
        pre_balances: Vec<u64>,
    ) -> TransactionMeta {
        TransactionMeta {
            fee: meta.fee,
            compute_units: meta.compute_units_consumed,
            post_balances: self.balances(&account_keys),
            account_keys,
            pre_balances,
            return_data: Some(meta.return_data.data),
        }
    }

    fn refusal(detail: String) -> RpcError {
        let method = "sendTransaction".to_string();
        RpcError { method, detail }
    }
}

fn unserved(method: &str) -> RpcError {
    RpcError {
        method: method.to_string(),
        detail: "not served by the LiteSVM fake, expected no call".to_string(),
    }
}

impl SolanaRpc for SvmRpc {
    fn program_accounts(&self, _: &Pubkey, _: usize, _: &Pubkey) -> Result<Vec<Pubkey>, RpcError> {
        Err(unserved("getProgramAccounts"))
    }

    fn genesis_hash(&self) -> Result<String, RpcError> {
        Err(unserved("getGenesisHash"))
    }

    fn accounts(&self, addresses: &[Pubkey]) -> Result<Vec<Option<ChainAccount>>, RpcError> {
        let env = self.env.borrow();
        let read = |address: &Pubkey| env.svm.get_account(address).filter(|a| a.lamports > 0);
        let chain = |account: solana_account::Account| ChainAccount {
            lamports: account.lamports,
            owner: account.owner,
            data: account.data,
        };
        Ok(addresses.iter().map(|a| read(a).map(chain)).collect())
    }

    fn rent_minimum(&self, data_len: usize) -> Result<u64, RpcError> {
        Ok(self
            .env
            .borrow()
            .svm
            .minimum_balance_for_rent_exemption(data_len))
    }

    fn latest_blockhash(&self) -> Result<RecentBlockhash, RpcError> {
        let hash = self.env.borrow().svm.latest_blockhash();
        let last_valid_block_height = u64::MAX;
        Ok(RecentBlockhash {
            hash,
            last_valid_block_height,
        })
    }

    fn block_height(&self) -> Result<u64, RpcError> {
        Ok(0)
    }

    fn send_transaction(&self, transaction: &Transaction) -> Result<String, RpcError> {
        let keys = transaction.message.account_keys.clone();
        let pre_balances = self.balances(&keys);
        let sent = self
            .env
            .borrow_mut()
            .svm
            .send_transaction(transaction.clone());
        // A fresh blockhash keeps the next transaction from repeating this one's signature.
        self.env.borrow_mut().svm.expire_blockhash();
        let meta = sent
            .map_err(|failed| Self::refusal(format!("{:?} {:?}", failed.err, failed.meta.logs)))?;
        let signature = meta.signature.to_string();
        let record = self.record_of(meta, keys, pre_balances);
        self.landed.borrow_mut().insert(signature.clone(), record);
        Ok(signature)
    }

    fn signature_state(&self, signature: &str) -> Result<SignatureState, RpcError> {
        match self.landed.borrow().contains_key(signature) {
            true => Ok(SignatureState::Finalized),
            false => Ok(SignatureState::Pending),
        }
    }

    fn transaction_meta(&self, signature: &str) -> Result<Option<TransactionMeta>, RpcError> {
        Ok(self.landed.borrow().get(signature).cloned())
    }

    fn simulate_transaction(&self, transaction: &Transaction) -> Result<Simulation, RpcError> {
        let env = self.env.borrow();
        let mut fresh = transaction.clone();
        fresh.message.recent_blockhash = env.svm.latest_blockhash();
        let simulated = env.svm.simulate_transaction(fresh);
        let (meta, error) = match simulated {
            Ok(info) => (info.meta, None),
            Err(failed) => (failed.meta, Some(format!("{:?}", failed.err))),
        };
        let units = meta.compute_units_consumed;
        Ok(Simulation {
            error,
            compute_units: units,
            logs: meta.logs,
            ..Default::default()
        })
    }
}
