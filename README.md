# Mintbeam on-chain programs

Solana programs for Mintbeam's 5-minute Up/Down rounds:

- `mintbeam_feeds` registers price feeds, reads validated prices and records one observation
  per round boundary;
  it also reads authenticated pump.fun, PumpSwap and Raydium CPMM spot prices
  composed with SOL/USD or USDC/USD (DEX round observations remain disabled);
- `mintbeam_predict` opens rounds and creates, then resolves, their prediction markets on the
  **PREDICT pm-AMM** by CPI. After a retention period it closes finished rounds and their
  observations, returning the rent to whoever paid it, and its admin withdraws the market
  creator's fee share to a destination fixed on the series;
- `tests/mock_oracle` is a test double that stands in for an oracle, kept out of `programs/`
  and out of `Anchor.toml` so it is never deployed. `mintbeam_feeds` can read it only when
  built with the test-only `mock-oracle` feature, which is off by default;
- `keeper/` (`mintbeam_keeper`) runs the rounds: it fetches the signed Pyth update for each
  boundary from Hermes, pre-checks it with the program's own boundary rule, then opens,
  observes, resolves and closes rounds, opening new ones only on demand and within spending
  bounds. It also finds pools and registers and reads DEX feeds.

The pm-AMM (`GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y`) is third-party software. It does
the trading, liquidity and redemption. Mintbeam integrates with it; Mintbeam did not build it.

## Run every test (one command)

```sh
./scripts/test.sh
```

It first makes the test-only binaries in `target/test-sbf/` with `cargo build-sbf` (the
`tests/mock_oracle` test double, and `mintbeam_feeds` with the `mock-oracle` feature). Then it
makes the release builds of the two programs with `anchor build --arch v3` in
`target/deploy/`, the only binaries a deploy ships. Last, it runs `cargo test --workspace` and
the feeds unit tests once more without the feature:

- unit tests of the pure logic: boundary rule, confidence, staleness, price comparison,
  window timing, outcome and side mapping, retention and close rules, decoders, and the
  release-only mock refusal;
- keeper tests using named fake HTTP, RPC and clock implementations;
- integration tests in an in-process Solana runtime (LiteSVM). They load our programs and
  the deployed pm-AMM, Metaplex, Pyth receiver and Wormhole receiver binaries. They run the
  whole round on mock prices and on REAL signed Pyth prices, the negative cases, the Pyth
  verification and tampering cases, the release build, closing rounds and observations, and
  creator-fee withdrawal;
- harness, release-artifact, project-toolchain and container checks.

No test calls the network: real Pyth data comes from files in `tests/fixtures/pyth/`.

Add `-- --nocapture` to also print the compute units, rent and CPI traces as JSON lines.

## Pinned toolchain

`scripts/toolchain.sh` is the source of the Solana, builder, platform-tools, Anchor and SBPF
pins. `rust-toolchain.toml` selects host Rust; `Cargo.toml` pins the matching Anchor crates.
The scripts check those pins, prepend the project launcher and pinned Solana release to
`PATH`, and call the versioned Anchor executable. Missing tools fail with their expected
path, version and installation source. Python 3 runs the script checks.

| Tool | Version |
|---|---|
| Solana CLI (Agave) | 4.5.0-rc.1 |
| cargo-build-sbf | 4.6.0 |
| platform-tools | v1.58 (SBF Rust 1.95.0) |
| Anchor CLI / crates | 1.2.2 |
| Host Rust | 1.100.1 |
| LiteSVM / litesvm-token | 0.18.3 |
| Program architecture | SBPF v3 |

Checked on 2026-12-07: [Anza publishes 4.5.0-rc.1 as a normal release](https://github.com/anza-xyz/agave/releases/tag/v4.5.0-rc.1),
recommended for devnet/testnet and mainnet adoption, and both public RPCs report it.
That meets the release policy despite the tag suffix; 4.4.2 is the fallback only if that
release is marked prerelease. The tools were already installed alongside the active tools.

The launcher uses the cached platform compiler directly with `--no-rustup-override` and
`--skip-tools-install`. This avoids cargo-build-sbf unlinking another worktree's SBF rustup
alias. It never switches the active Solana release, Anchor version or global Rust default.
Anchor also gets `--tools-version` explicitly: its default differs from the builder's.
Install missing releases in the paths printed by the guard; do not use `agave-install init`
or `avm use` to run this project. A fresh platform cache must be populated from the official
[Anza platform-tools assets](https://github.com/anza-xyz/platform-tools/releases/tag/v1.58).

**Why SBPF v3.** The current v3 feature `5cC3foj77CWun58pC51ebHFUWavHWKarWyR5UUik7dnC`
is active on devnet since epoch 1069 and mainnet since epoch 993. Devnet also activated
`B8JJXCy5amZyWG9r7EnUYLwzXSXTxG7GZ1qZ1qggo83g` (SIMD-0500) at epoch 1224: it refuses
new v0-v2 deployments. The new builder defaults to v3 and offers v4, but neither cluster
has a v4 gate. Old CLI versions knew a superseded v3 gate and misreported support.
The suite loads v3 in LiteSVM and asserts ELF flags of 3 on both release programs;
existing third-party v0 binaries remain executable. `anchor test` cannot express this
project's separate mock/release build and isolation checks; use `./scripts/test.sh`.

### Dependency compatibility

The workspace uses current stable releases where they fit Anchor 1 and LiteSVM. The
following newer packages are deliberately excluded from the upgrade:

- Anchor 2.0.0-rc.4 is a prerelease. Its migration changes account types (`BorshAccount`
  versus zero-copy `Account`), `Pubkey` to `Address`, handler contexts to mutable references,
  and account/CPI borrow and serialization behavior. Recheck the Pyth integration, generated
  pm-AMM bindings, stored account bytes and client IDLs before a separate migration.
  See the [upstream migration notes](https://docs.rs/crate/anchor-lang/2.0.0-rc.4).
- LiteSVM 0.18.3 uses Agave 4.3.2 crates and bounds SDK types: account 4.7, clock 3.2,
  instruction 3.5, keypair 3.1, signer 3.0, message 4.6, transaction 4.3, hash 4.6 and
  signature 3.5.2. Their newer major/minor lines cannot share its transaction and sysvar
  types; the hash/signature bounds also force compatible transitive versions. Pyth's
  broad Solana dependency resolves to solana-program 5.0 rather than 6.0 for that reason.
- Bincode stays 1.3.3 for the Solana serde wire format. Version 3.0.0 is a placeholder
  whose library deliberately fails compilation; a separate serialization migration to
  version 2 or Wincode offers no benefit to this toolchain update.
- Pyth receiver 2.0.0, pythnet-sdk 3.0.0 and associated-token-account-interface 2.0.0
  are already current stable releases. Anchor's default `solana-v3` feature remains:
  Pyth enables that default, so adding the mutually exclusive `solana-v4` feature is invalid.

`cargo outdated --workspace --root-deps-only` was checked against crates.io; its unrestricted
latest resolution hits the LiteSVM hash bound. With the listed SDK and bincode exclusions,
it reports no remaining updates. `Cargo.lock` records the complete resolved set.

### Runtime rent

LiteSVM's bundled mainnet feature snapshot uses 5,080 lamports per byte including the
128-byte overhead, replacing the old 6,960 rate. Read-only RPC on 2026-12-07 returned
650,240 lamports for an empty mainnet account and 329,600 on devnet (2,575 per byte).
Lifecycle and refund assertions read runtime balances/minimums; the snapshot test retains
exact mainnet figures because checking the feature-dependent rate is its purpose.
LiteSVM's mainnet snapshot is not a full devnet runtime replica.

## Layout

See [DEX spot feeds](docs/dex-feeds.md) for registration/read accounts, client
layout changes, `find-pool`, unsigned registration transactions and the local fork example.

| Path | Contents |
|---|---|
| `programs/mintbeam_feeds` | Feed registry, `QuoteDecoder` trait, Pyth pull decoder (and the mock decoder behind `mock-oracle`), boundary rule. |
| `programs/mintbeam_predict` | Series, rounds, AMM adapter (`amm_adapter.rs`), outcome rules, `close_round`, `withdraw_creator_fees`, events (`events.rs`). |
| `keeper/` | The keeper: `HermesClient` and `DemandClient` interfaces and their HTTP implementations, payload splitting, boundary pre-check, the round planner and its opening gate (demand, daily cap, balance floor). `examples/fetch_boundary.rs` is a manual live check (needs `PYTH_API_KEY`; never run by the tests). |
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
`.keys/devnet-deployer.json`. Their upgrade authority is `.keys/devnet-upgrade-authority.json`
when that file exists, else the deployer key: the deployer key also runs the keeper, so the
authority is kept apart from it and off any server. The program ids come from
`.keys/mintbeam_feeds-keypair.json` and `.keys/mintbeam_predict-keypair.json`, copies of the
keypairs in `target/deploy/`, so a clean build cannot lose them. `.keys/` is git-ignored.

Before sending anything, the script checks and prints:
- the RPC's genesis hash, which must be devnet's;
- each program keypair against the `declare_id!` in the code;
- that both release binaries are SBPF v3;
- that the programs the code calls are deployed (pm-AMM, Metaplex, Pyth receiver, Wormhole);
- that no program id belongs to another upgrade authority;
- that the payer holds at least the estimate, taken from the cluster's own rent.

After each deploy it compares the on-chain binary's hash with the local build. To rehearse on a
local fork (surfpool) with a throwaway key, run
`scripts/deploy-devnet.sh --rehearsal --url http://127.0.0.1:<port> --payer <key>`.

## Run the keeper

```sh
PYTH_API_KEY=<hermes key> target/release/mintbeam-keeper run --url <rpc> --keypair <file> \
  --deployments deployments/devnet.json [--demand-url <url>] [--windows-ahead N] \
  [--max-opens-per-day N] [--balance-floor-lamports N] [--run-secs N]
```

`SOLANA_RPC_URL` in the environment stands in for a missing `--url`, so a keyed RPC URL can
stay out of the arguments.

`run` always finishes what exists: it posts each boundary's price, captures, resolves, closes
and reclaims. Only opening (and seeding) new rounds is limited, and each pause or resume is
one `open_gate` JSON line on stdout:

- `--demand-url <url>`: open only while that URL says the series is wanted. The keeper GETs
  it every 15 s and reads `{"serverMs": <ms>, "series": {"BTC/USD:300": {"wantedUntilMs": <ms>}}}`:
  the series is wanted while the keeper's clock is before `wantedUntilMs`. A missing series,
  a malformed body, a non-2xx answer, an unreachable URL or a `serverMs` more than 30 s from
  the keeper's clock all mean not wanted. `MINTBEAM_DEMAND_TOKEN`, when set, is sent as
  `Authorization: Bearer <token>`. With a demand URL, `--windows-ahead` defaults to 1, not 2:
  a round opens only before its start, so demand inside a window opens the next one.
- `--max-opens-per-day` (default 24): the most rounds opened in any rolling 24 hours. At
  start-up the count is read from the chain, so a restart does not reset it.
- `--balance-floor-lamports` (default 250000000, 0.25 SOL): open only while the payer keeps at
  least this much after the open.
- `--deployments <file>`: read the series address from the file (its genesis must match the
  RPC's) instead of deriving it from the keypair.

The container builds the release keeper for linux/amd64 and runs it as the non-root user
65532. It holds no secret: mount the keypair (readable by uid 65532) and pass the keys and
the RPC URL in the environment:

```sh
docker build -t mintbeam-keeper .
docker run -d --restart unless-stopped -e SOLANA_RPC_URL -e PYTH_API_KEY \
  -e MINTBEAM_DEMAND_TOKEN \
  -v /srv/keeper/keeper.json:/run/keeper/keeper.json:ro mintbeam-keeper \
  run --keypair /run/keeper/keeper.json \
  --deployments /opt/mintbeam/deployments/devnet.json --demand-url <url>
```

## Safety

The tests run locally, and nothing reads `~/.config/solana`. Only `scripts/deploy-devnet.sh`
writes to a public cluster, and only to devnet, when it is run without `--dry-run`. The Hermes
API key lives only in `.env.pyth` (git-ignored, mode 600); no file in the repository
contains it.
