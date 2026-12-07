//! The keeper's named fake cluster loaded with the real mainnet DEX snapshots, and
//! copies of LiteSVM accounts, so keeper commands see the same state the programs do.
use crate::{dex_fixture::*, env::TestEnv};
use anchor_lang::prelude::Pubkey;
use mintbeam_keeper::chain::{fakes::FakeSolanaRpc, ChainAccount};

/// A fake cluster holding every real pool, mint, vault and Pyth snapshot.
/// Example: `find_pools(&fake_pool_rpc(), &SWAP_MINT, &WRAPPED_SOL, &[])?`.
pub fn fake_pool_rpc() -> FakeSolanaRpc {
    let rpc = FakeSolanaRpc::default();
    for key in DEX_ACCOUNTS {
        put_fake_account(&rpc, key, dex_account(key));
    }
    rpc
}

/// Store a runtime account in the fake. Example: `put_fake_account(&rpc, SWAP, dex_account(SWAP))`.
pub fn put_fake_account(rpc: &FakeSolanaRpc, key: Pubkey, account: solana_account::Account) {
    rpc.put(key, chain_account(account));
}

/// The fake's shape of a runtime account. Example: `rpc.create_on_send(feed, chain_account(account))`.
pub fn chain_account(account: solana_account::Account) -> ChainAccount {
    ChainAccount {
        lamports: account.lamports,
        owner: account.owner,
        data: account.data,
    }
}

/// Copy one LiteSVM account into the fake. Example: `mirror_account(&fixture.env, &rpc, fixture.major)`.
pub fn mirror_account(env: &TestEnv, rpc: &FakeSolanaRpc, key: Pubkey) {
    let account = env
        .svm
        .get_account(&key)
        .unwrap_or_else(|| panic!("account {key} absent in LiteSVM, expected it created"));
    put_fake_account(rpc, key, account);
}
