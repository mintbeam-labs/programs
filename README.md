# Mintbeam on-chain programs

Solana programs for Mintbeam's 5-minute Up/Down rounds:

- `mintbeam_feeds` registers price feeds, reads validated prices and records one observation
  per round boundary;
- `mintbeam_predict` opens rounds and creates, then resolves, their prediction markets on the
  **PREDICT pm-AMM** by CPI. After a retention period it closes finished rounds and their
  observations, returning the rent to whoever paid it, and its admin withdraws the market
  creator's fee share to a destination fixed on the series;
- `tests/mock_oracle` is a test double that stands in for an oracle, kept out of `programs/`
  and out of `Anchor.toml` so it is never deployed. `mintbeam_feeds` can read it only when
  built with the test-only `mock-oracle` feature, which is off by default;
- `keeper/` (`mintbeam_keeper`) is the keeper's read side: it fetches the signed Pyth update for
  a boundary from Hermes and pre-checks it with the program's own boundary rule. It sends no
  transactions.

The pm-AMM (`GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y`) is third-party software. It does
the trading, liquidity and redemption. Mintbeam integrates with it; Mintbeam did not build it.

## Run every test (one command)

```sh
./scripts/test.sh
```

It first makes the test-only binaries in `target/test-sbf/` with `cargo build-sbf` (the
`tests/mock_oracle` test double, and `mintbeam_feeds` with the `mock-oracle` feature). Then it
makes the release builds of the two programs with `anchor build --arch v1` in
`target/deploy/`, the only binaries a deploy ships. Last, it runs `cargo test --workspace` and
the feeds unit tests once more without the feature:

- 88 unit tests of the pure logic: boundary rule, confidence, staleness, price comparison,
  window timing, outcome and side mapping, retention and close rules, decoders, and the
  release-only mock refusal;
- 23 keeper tests, 6 of them on real Hermes responses served by a named fake client;
- 67 integration tests in an in-process Solana runtime (LiteSVM). They load our programs and
  the deployed pm-AMM, Metaplex, Pyth receiver and Wormhole receiver binaries. They run the
  whole round on mock prices and on REAL signed Pyth prices, the negative cases, the Pyth
  verification and tampering cases, the release build, closing rounds and observations, and
  creator-fee withdrawal;
- 9 self-tests of the test harness.

No test calls the network: real Pyth data comes from files in `tests/fixtures/pyth/`.

Add `-- --nocapture` to also print the compute units, rent and CPI traces as JSON lines.

Requirements: Rust 1.98.0 (`rust-toolchain.toml`), Solana CLI 3.1.x (platform tools v1.52 or
later) and Anchor CLI 1.2.1. No validator process, network or wallet is needed.

**Why not `anchor test`.** Anchor 1.2.1 builds for SBPF v3 by default. SBPF v3 is not active
on devnet or mainnet, and LiteSVM refuses to load it. `anchor test` has no `--arch` option, so
the script builds with `--arch v1` itself.

## Layout

| Path | Contents |
|---|---|
| `programs/mintbeam_feeds` | Feed registry, `QuoteDecoder` trait, Pyth pull decoder (and the mock decoder behind `mock-oracle`), boundary rule. |
| `programs/mintbeam_predict` | Series, rounds, AMM adapter (`amm_adapter.rs`), outcome rules, `close_round`, `withdraw_creator_fees`, events (`events.rs`). |
| `keeper/` | Keeper read side: `HermesClient` interface and its HTTP implementation, payload splitting, boundary pre-check. `examples/fetch_boundary.rs` is a manual live check (needs `PYTH_API_KEY`; never run by the tests). |
| `tests/` | Integration test crate: `src/` holds the harness and instruction builders (our programs, the AMM, the Pyth receiver and Wormhole), `tests/` the scenarios. |
| `tests/mock_oracle` | Test double only: price accounts shaped like an oracle's, for the mock-price tests. Not in `Anchor.toml`, so `anchor build` and `anchor deploy` never touch it. |
| `tests/fixtures/` | Throwaway key, local CLI config, dumped third-party binaries, and real Pyth updates and mainnet accounts in `pyth/` (see the READMEs). |
| `scripts/` | `test.sh` (every test), `deploy-devnet.sh` (devnet deploy, below) and `solana-devnet.yml` (the project-local CLI config it passes with `-C`). |
| `idls/pm_amm.json` | The pm-AMM's published IDL, used by `declare_program!`. |
| `vendor/pm-amm`, `vendor/pyth-crosschain` | Third-party source at the commits read (see `vendor/README.md`). |

## Deploy to devnet

```sh
scripts/deploy-devnet.sh --dry-run   # build, check everything, print the plan, send nothing
scripts/deploy-devnet.sh             # deploy both programs, then check them on-chain
```

It deploys exactly `mintbeam_feeds` and `mintbeam_predict`, paid by
`.keys/devnet-deployer.json`, which is also their upgrade authority. The program ids come from
`.keys/mintbeam_feeds-keypair.json` and `.keys/mintbeam_predict-keypair.json`, copies of the
keypairs in `target/deploy/`, so a clean build cannot lose them. `.keys/` is git-ignored.

Before sending anything, the script checks and prints:
- the RPC's genesis hash, which must be devnet's;
- each program keypair against the `declare_id!` in the code;
- that both release binaries are SBPF v1;
- that the programs the code calls are deployed (pm-AMM, Metaplex, Pyth receiver, Wormhole);
- that no program id belongs to another upgrade authority;
- that the payer holds at least the estimate, taken from the cluster's own rent.

After each deploy it compares the on-chain binary's hash with the local build. To rehearse on a
local fork (surfpool) with a throwaway key, run
`scripts/deploy-devnet.sh --rehearsal --url http://127.0.0.1:<port> --payer <key>`.

## Safety

The tests run locally, and nothing reads `~/.config/solana`. Only `scripts/deploy-devnet.sh`
writes to a public cluster, and only to devnet, when it is run without `--dry-run`. The Hermes
API key lives only in `.env.pyth` (git-ignored, mode 600); no file in the repository
contains it.
