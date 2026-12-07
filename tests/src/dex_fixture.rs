//! Real pool snapshots from one finalized mainnet slot; see fixtures/dex/README.md.
use crate::{
    account_dumps::load_account_dump, assertions::expect_ok, env::TestEnv, fixtures::workspace_root,
};
use anchor_lang::prelude::*;
use mintbeam_feeds::{
    asset_binding::*, instructions::DexRegistration, pool_source::PoolLayout, ObservedPrice,
    PriceSource, PriceSourceKind,
};
use mintbeam_keeper::{
    config::FEED_LIMITS,
    instructions::{dex_feeds::*, feeds::*},
};
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;

pub const CURVE: Pubkey = pubkey!("7LYsx9MobffdYMpL4gviezXeAhxHJ49S6Fjn7qtq9NWs");
pub const CURVE_MINT: Pubkey = pubkey!("2GqU5XmeXxkkAUWNFYGJSsj9vWup3bybVmRCNz13pump");
pub const SWAP: Pubkey = pubkey!("9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV");
pub const SWAP_MINT: Pubkey = pubkey!("J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump");
pub const VAULT_BASE: Pubkey = pubkey!("84GpEb8t9SCJ1Huz7JME1aRmErpb3e8mDtunbakCiQkU");
pub const VAULT_QUOTE: Pubkey = pubkey!("C7xUCTtV3M2Ycq8ihh6vxE3LpdsytR8MbRg9qFCopnvS");
pub const CPMM_POOL: Pubkey = pubkey!("Q2sPHPdUWFMg7M7wwrQKLrn619cAucfRsmhVJffodSp");
pub const CPMM_MINT: Pubkey = pubkey!("Dz9mQ9NzkBcCsuGPFJ3r1bS4wgqKMHBPiVuniW8Mbonk");
pub const CPMM_VAULT_0: Pubkey = pubkey!("HgNPDD8bpbSrGyHegiCT5xrYxHTfwLfZydwGkjNCJRKA");
pub const CPMM_VAULT_1: Pubkey = pubkey!("9xsCiNwYQXM3ZeHFSVj9JQdP1vREJREpN23f6wvxA1ty");
pub const PUSH_SOL: Pubkey = pubkey!("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE");
pub const DEX_ACCOUNTS: [Pubkey; 12] = [
    CURVE,
    CURVE_MINT,
    SWAP,
    SWAP_MINT,
    WRAPPED_SOL,
    VAULT_BASE,
    VAULT_QUOTE,
    CPMM_POOL,
    CPMM_MINT,
    CPMM_VAULT_0,
    CPMM_VAULT_1,
    PUSH_SOL,
];

pub struct DexFixture {
    pub env: TestEnv,
    pub major: Pubkey,
    pub update: Pubkey,
}

impl DexFixture {
    /// Fresh runtime and a fully verified REAL signed SOL/USD update.
    /// Example: `let fixture = DexFixture::new();`.
    pub fn new() -> Self {
        let mut env: TestEnv = TestEnv::new();
        install_dex_accounts(&mut env);
        crate::pyth_receiver::install_pyth_receiver(&mut env);
        env.set_time(crate::signed_updates::REAL_OPEN);
        let update: Keypair = Keypair::new();
        let signed =
            crate::signed_updates::saved_update(crate::fixtures::SOL_USD_FEED_ID, env.now());
        crate::pyth_posting::post_signed_update(&mut env, &signed, &update).unwrap();
        let major: Pubkey = register_sol_major(&mut env);
        Self {
            env,
            major,
            update: update.pubkey(),
        }
    }

    /// References for one real pool. Example: `fixture.accounts(PoolLayout::PumpCurve)`.
    pub fn accounts(&self, layout: PoolLayout) -> DexAccounts {
        let (pool, token, vaults) = match layout {
            PoolLayout::PumpCurve => (CURVE, CURVE_MINT, vec![]),
            PoolLayout::PumpSwap => (SWAP, SWAP_MINT, vec![VAULT_BASE, VAULT_QUOTE]),
            PoolLayout::RaydiumCpmm => (CPMM_POOL, CPMM_MINT, vec![CPMM_VAULT_0, CPMM_VAULT_1]),
        };
        DexAccounts {
            pool,
            token,
            paired: WRAPPED_SOL,
            major: self.major,
            vaults,
        }
    }

    /// Register the fixture pool. Example: `fixture.register(PoolLayout::PumpSwap)`.
    pub fn register(&mut self, layout: PoolLayout) -> (Pubkey, DexAccounts) {
        let accounts: DexAccounts = self.accounts(layout);
        let params: DexRegistration = params(layout);
        let payer: Pubkey = self.env.payer.pubkey();
        expect_ok(
            self.env
                .send(&[register_dex_ix(&payer, &accounts, params)], &[]),
            "DEX registration",
        );
        (feed_address(&payer, &params.symbol), accounts)
    }

    /// Read and deserialize CPI return bytes. Example: `fixture.read(&feed, &accounts).price`.
    pub fn read(&mut self, feed: &Pubkey, accounts: &DexAccounts) -> ObservedPrice {
        let instruction: Instruction = read_dex_ix(feed, accounts, &self.update);
        let report = expect_ok(self.env.send(&[instruction], &[]), "DEX read");
        ObservedPrice::try_from_slice(&report.return_data).unwrap()
    }
}

/// Default nonzero floor, in real lamports. Example: `params(PoolLayout::PumpCurve)`.
pub fn params(layout: PoolLayout) -> DexRegistration {
    DexRegistration {
        symbol: symbol_bytes("DEX/USD").unwrap(),
        layout,
        limits: FEED_LIMITS,
        min_paired_reserve: 1_000_000_000,
    }
}

/// Install immutable public snapshots. Example: `install_dex_accounts(&mut env)`.
pub fn install_dex_accounts(env: &mut TestEnv) {
    for address in DEX_ACCOUNTS {
        env.svm.set_account(address, dex_account(address)).unwrap();
    }
}

/// Load an immutable mainnet snapshot. Example: `dex_account(CURVE)`.
pub fn dex_account(address: Pubkey) -> solana_account::Account {
    let path = workspace_root()
        .join("tests/fixtures/dex")
        .join(format!("{address}.json"));
    let (key, account) = load_account_dump(&path);
    assert_eq!(key, address);
    account
}

/// Saved continuously updated Pyth account, without posting. Example: `public_push_update()`.
pub fn public_push_update() -> pyth_solana_receiver_sdk::price_update::PriceUpdateV2 {
    let account = dex_account(PUSH_SOL);
    pyth_solana_receiver_sdk::price_update::PriceUpdateV2::try_deserialize(
        &mut account.data.as_slice(),
    )
    .unwrap()
}

/// Mutation used only to test rejection of partial verification. Example: `make_partial(&mut fixture)`.
pub fn make_partial(fixture: &mut DexFixture) {
    use anchor_lang::AccountSerialize;
    use pyth_solana_receiver_sdk::price_update::{PriceUpdateV2, VerificationLevel};
    let mut account = fixture.env.svm.get_account(&fixture.update).unwrap();
    let mut update = PriceUpdateV2::try_deserialize(&mut account.data.as_slice()).unwrap();
    update.verification_level = VerificationLevel::Partial { num_signatures: 1 };
    account.data.clear();
    update.try_serialize(&mut account.data).unwrap();
    fixture
        .env
        .svm
        .set_account(fixture.update, account)
        .unwrap();
}

/// Register SOL without posting an update. Example: `register_sol_major(&mut env)`.
pub fn register_sol_major(env: &mut TestEnv) -> Pubkey {
    let payer: Pubkey = env.payer.pubkey();
    let symbol: [u8; 16] = symbol_bytes("SOL/USD").unwrap();
    let source: PriceSource = PriceSource {
        kind: PriceSourceKind::PythPull,
        feed_id: SOL_USD,
    };
    let ix: Instruction = register_feed_ix(&payer, symbol, source, FEED_LIMITS);
    expect_ok(env.send(&[ix], &[]), "major");
    feed_address(&payer, &symbol)
}
