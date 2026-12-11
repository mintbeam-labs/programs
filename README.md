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

## What a feed read promises

Know these limits before a program or a client relies on a feed. The numbers behind the
first one are in [DEX spot feeds](docs/dex-feeds.md#manipulation-what-a-dex-price-is-worth).

1. **A DEX feed price can be moved inside one transaction.** It is the pool's spot price at
   the instant of the read. Swapping in, reading and swapping back costs only the pool fees,
   and the capital can be flash-borrowed: on a real Raydium pool with 18,570 WSOL, a local
   test doubled the price for 28.39 SOL. The liquidity floor does not stop an upward move,
   and `conf` covers only the Pyth leg. Never move value on a DEX feed price.
2. **A feed is its address, not its symbol.** Anyone can register `SOL/USD` under their own
   key, with any Pyth feed id and the loosest limits the program allows (3,600 s, 100 %
   confidence).
3. **A Pyth read is not the latest price.** `read_price` accepts any fully verified update
   for the feed that is no older than the feed's `max_price_age_secs` (60 s for Mintbeam's
   feeds), and the caller chooses which one to pass.
4. **The program can change.** One key can upgrade it, with no timelock and no pause.

A program that moves value on a feed price should:

- pin the feed's address (`#[account(address = ...)]`), or at least check `feed.authority`;
- require `feed.source.kind == PriceSourceKind::PythPull`;
- check `publish_time` against its own bound when it needs a recent price.

Mintbeam's own feeds are listed in the deployment files (`deployments/devnet.json`,
`deployments/mainnet.json`). There, `address` is what to pin, the limits are each entry's own,
and every entry of `dex_feeds` is a DEX feed under limit 1. On mainnet, `price_account` is the
Pyth account a major is read through and `price_refresh` says who keeps it fresh
([below](#publish-the-majors-prices-on-mainnet)).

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
| `keeper/` | The keeper: `HermesClient` and `DemandClient` interfaces and their HTTP implementations, payload splitting, boundary pre-check, the round planner and its opening gate (demand, daily cap, balance floor); the mainnet commands `register-mainnet-majors` and `publish-mainnet-prices`. `examples/fetch_boundary.rs` is a manual live check (needs `PYTH_API_KEY`; never run by the tests). |
| `tests/` | Integration test crate: `src/` holds the harness and instruction builders (our programs, the AMM, the Pyth receiver and Wormhole), `tests/` the scenarios. |
| `tests/mock_oracle` | Test double only: price accounts shaped like an oracle's, for the mock-price tests. Not in `Anchor.toml`, so `anchor build` and `anchor deploy` never touch it. |
| `tests/fixtures/` | Throwaway key, local CLI config, dumped third-party binaries, and real Pyth updates and mainnet accounts in `pyth/` (see the READMEs). |
| `scripts/` | `test.sh` (every test); `deploy-devnet.sh` and `deploy-mainnet.sh` (below) on the checks they share in `deploy_lib.sh`, with `solana-devnet.yml` and `solana-mainnet.yml` (the project-local CLI configs they pass with `-C`); `program_ids.py` (the id each cluster gets, checked inside a binary); `rehearse-mainnet.sh` and `fork_rehearsal.py` (the mainnet rehearsal on a local fork), with `fake_hermes.py` (a named fake of Hermes serving the saved signed updates). |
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

## Deploy Feeds to mainnet

Only `mintbeam_feeds` goes to mainnet, with Mintbeam's own BTC/USD, ETH/USD and SOL/USD feeds;
`mintbeam_predict` stays on devnet. Two commands, each with a dry run that sends nothing:

```sh
export SOLANA_RPC_URL=<mainnet rpc>   # or --url; only its scheme and host are ever printed
scripts/deploy-mainnet.sh --dry-run --max-spend-lamports 850000000
scripts/deploy-mainnet.sh --max-spend-lamports 850000000
cargo build -p mintbeam_keeper --release --features mainnet
target/release/mintbeam-keeper register-mainnet-majors --keypair .keys/mainnet-payer.json \
  --max-spend-lamports 10000000 --dry-run
target/release/mintbeam-keeper register-mainnet-majors --keypair .keys/mainnet-payer.json \
  --max-spend-lamports 10000000
```

The ceilings above fit the current binary at mainnet's rent of 2,575 lamports per byte (feature
SIMD-0437-3, active since epoch 1110; read 2026-12-10): the dry run estimated 797,469,975
lamports for the deploy and 2,857,800 for the three feeds. Rent follows feature gates (a cut
to 1,322 and a return to 6,960 are both pending), so set each ceiling from its dry run.

`deploy-mainnet.sh` builds the mainnet binary (`target/mainnet/`) and, before sending, checks
and prints: mainnet's genesis hash; the three key files against their addresses (below); that
the mainnet `declare_id!` is `MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE` and the program
keypair holds it; a clean checkout of the program's sources (it prints the commit); that the
binary is SBPF v3 and carries the mainnet id, and neither devnet's nor the test-only mock
oracle's (so it was built without `mock-oracle`); that the Pyth receiver is
deployed; that the id is free or already ours; the cost (rent from the cluster, every
transaction with its priority fee, `--priority-fee`, default 20,000 micro-lamports per compute
unit); that it fits under `--max-spend-lamports` and the payer's balance. While uploading it
stops if the payer has spent more than the ceiling. Afterwards it compares the on-chain binary
with the local build and prints the upgrade authority. Run again, it upgrades.
`--close-buffers` gives back the rent of a buffer an interrupted upload left behind.

`register-mainnet-majors` runs only from the keeper's `mainnet` build. It checks mainnet's
genesis, that the key is the publisher and that Feeds is deployed under the owner's upgrade
authority; reports each major's Pyth account (shard 0) against the feed limits (60 s age,
50 bps confidence) by the cluster's clock, which does not stop registration; plans only the
feeds that are missing (an existing one must match exactly); refuses an estimate (rent, 5,000
lamports and the priority fee at the largest compute budget, per feed) above the ceiling or
the balance; sends each feed with a compute limit measured by simulation and
`--priority-fee-micro-lamports` (default 1,000), both printed with its cost; registers; simulates `read_price`
of each major against the deployed program; and writes `deployments/mainnet.json` (program,
publisher, upgrade authority, feeds and the Pyth accounts they read). A second run sends
nothing. Pyth updates the shard-0 accounts of some feeds far less often than others: a feed
whose account is older than 60 s refuses reads until someone posts a fresh update, and the
command prints that refusal instead of a price. Announce the program only once its output
shows a simulated read (`reads[].price`) equal to the Pyth account's price.

To rehearse the whole path on a local surfpool fork with throwaway keys and a stand-in id,
reading mainnet accounts once and sending nothing to any public cluster:
`scripts/rehearse-mainnet.sh --scratch <folder outside the repository> [--port <port>]`.
Its reads pass when each price equals the account it was read through, or when a refusal is
`StalePrice` from an account already past the feed's limit at the fork's clock: the public
accounts are copied from mainnet and some are minutes old there. It then rehearses
`publish-mainnet-prices` from a throwaway hot key: its refusals, a ceiling below one
publication, and three publications of the saved signed updates of `tests/fixtures/pyth`
served by `scripts/fake_hermes.py` (the fork's BTC/USD and ETH/USD accounts are aged to before
them first; each account must then hold exactly the posted message). Before the third, an
unprivileged visitor sends 0.001 SOL to each of the hot key's encoded VAA addresses; that
publication must still land and return both transfers to the hot key. With `PYTH_API_KEY` in
the environment it also publishes from Pyth's Hermes and reads the majors back; without it,
it says that step was skipped.

### Program id per cluster

`programs/mintbeam_feeds/src/lib.rs` declares the devnet id for every build (tests, devnet,
`mintbeam_predict`'s CPI) and the mainnet id only under the `mainnet` feature, which only
`build_mainnet_feeds` (scripts/toolchain.sh) and the keeper's `mainnet` feature turn on. The
default builds are byte-identical to the builds before the feature existed. `scripts/test.sh`
reads the ids back from all three release binaries (`scripts/program_ids.py`): Feeds devnet,
Feeds mainnet, and Predict, which must carry Feeds' devnet id and not the mainnet one. None
may carry the mock oracle's id.

The IDL `anchor build` writes (`target/idl/mintbeam_feeds.json`) names the devnet address. A
mainnet client takes the address from `deployments/mainnet.json` (`programs.mintbeam_feeds`),
not from the IDL; a Rust client that imports `mintbeam_feeds::ID` gets devnet's unless it
enables the crate's `mainnet` feature. No IDL is published on chain.

### Keys

All in `.keys/` (git-ignored, mode 600), read by path and never printed:

| File | Address | Role |
|---|---|---|
| `mainnet-payer.json` | `3JUPTgTadJ7E16gDF6c1VuSNCyqwAjKAFzThVp7tL8q9` | Pays the deploy and the feeds. As publisher it is the three feeds' authority and part of their addresses. |
| `mainnet-upgrade-authority.json` | `CJ841sEqsA3rKPauVL7YPJpnSpjaG2xfwsqBWkZKqEwz` | Signs the deploy and every upgrade; owns the upload buffer. Needs no SOL (the payer pays) and nothing else: keep it offline. |
| `mintbeam_feeds-mainnet-keypair.json` | `MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE` | The program id. Signs the first deploy only. |
| `mintbeam_feeds-mainnet-buffer.json` | (new each upload) | The upload buffer, kept until its deploy succeeds so a rerun resumes it. |

### What the upgrade authority can do

It can replace the program's code at any time, which changes how every feed on it reads
prices: anyone who holds it controls what every client of Feeds receives. It can also hand
its role to another key, make the program immutable (`solana program set-upgrade-authority
--final`), or close the program and take its rent (`solana program close`), which removes it.
Short of replacing the code, it cannot sign as the publisher, change a registered feed's
settings or move anyone's funds: the current code asks for the feed authority's signature.

### Verify the binary

Rebuild at the commit `deploy-mainnet.sh` printed and compare with what mainnet holds:

```sh
git checkout <commit>
bash -c '. scripts/toolchain.sh && use_pinned_toolchain && build_mainnet_feeds'
python3 scripts/program_ids.py check-elf target/mainnet/mintbeam_feeds.so mintbeam_feeds mainnet
solana program dump MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE /tmp/mainnet-feeds.so --url <rpc>
head -c "$(wc -c < target/mainnet/mintbeam_feeds.so)" /tmp/mainnet-feeds.so | shasum -a 256
shasum -a 256 target/mainnet/mintbeam_feeds.so      # the two hashes must match
solana program show MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE --url <rpc>   # the authority
```

The on-chain account is padded with zeros past the binary, hence `head -c`.

## Publish the majors' prices on mainnet

**For readers.** Each major in `deployments/mainnet.json` names its `price_account`: Pyth's
push oracle account (shard 0) that Mintbeam's feed reads, and the one to pass to `read_price`.
Its `price_refresh` says who rewrites it:

- **BTC/USD and ETH/USD**: Mintbeam refreshes these two public price accounts about every
  15 s, and a program that needs fresher passes its own verified update in the same
  transaction. Each refresh is a fully verified update from Pyth's Hermes, posted while
  `publish-mainnet-prices` runs.
- **SOL/USD**: Pyth's sponsor rewrites it, about every 55 s (51 to 56 s in 16 mainnet samples
  on 2026-12-10); Mintbeam posts it only once it is older than the feeds' 60 s limit.

A program passes its own update either way: the push oracle's `update_price_feed` is
permissionless (it writes only an update newer than the stored one), or the program posts
with the receiver into its own account and passes that account to `read_price`. Nothing
more is promised: if the publisher stops (its balance floor, its daily ceiling, its
server), the accounts age, and past 60 s `read_price` refuses them as `StalePrice`.

**The command**, from the keeper's `mainnet` build, with a separate hot key that holds little
SOL:

```sh
cargo build -p mintbeam_keeper --release --features mainnet
export SOLANA_RPC_URL=<mainnet rpc> PYTH_API_KEY=<hermes key>
target/release/mintbeam-keeper publish-mainnet-prices --keypair <hot key file> \
  --max-spend-lamports-per-day 100000000 --spend-ledger <file>
```

It checks mainnet's genesis (or a local fork with `--rehearsal`), the build, and the key: it
refuses the owner's publisher `3JUPTgTa…` (the deploy payer), the upgrade authority `CJ841sEq…`
and the publisher and upgrade authority `--deployments` names (default
`deployments/mainnet.json`), so neither ever sits on a server. It prints its settings on
stderr, with the hot key's two encoded VAA addresses (`vaas:`). Then one tick per slot of
`--every-secs` (default 15, at least 5), on a fixed grid. Each tick:

1. reads the three accounts at the cluster's clock: BTC/USD and ETH/USD are due every tick,
   SOL/USD only once older than 60 s;
2. stops the command if the hot key holds less than `--balance-floor-lamports` (default
   10,000,000);
3. skips the tick (`capped`) if the fees of the last 24 h plus the most this publication can
   cost would pass `--max-spend-lamports-per-day`; the fees are kept in `--spend-ledger` (one
   JSON line each), so a restart does not reset them, and a transaction that lands and fails
   counts too, since it was charged its fee;
4. asks Hermes for the latest signed updates of the due majors, and keeps those newer than
   their account;
5. sends two transactions, each signed by the hot key alone: the first closes the previous
   publication's encoded VAA, creates this one at an address derived from the hot key
   (`create_account_with_seed`, the two seeds alternate), writes it and verifies its
   guardian signatures with Wormhole. An address holds a VAA only when the Wormhole receiver
   owns it: anybody can send lamports to it, and where someone has, the hot key tops them up
   to the rent and takes the account over (`allocate_with_seed`), getting them back at the
   next close. An account of any other program there, which cannot exist without the hot
   key's signature, is left alone and named in the line, and the VAA goes to the other
   address. The second transaction posts each update through the push oracle
   (which has the receiver store it, fully verified). Each has a compute limit of its
   simulated units plus 10 % and 1,000, and `--priority-fee-micro-lamports` (default 1,000);
6. prints one JSON line: the posts, each transaction (signature, fee, units, limit,
   priority), `failed_transaction` (one that landed and failed, else null), `fee_lamports`,
   `rent_moved_lamports` (negative when a close returns a stranger's lamports too),
   `foreign_vaa_accounts` (address and owner), the fees of the last 24 h, the ceiling, and
   `tick_ms`, the tick's duration.

A publication still in flight when the next slot comes makes that slot pass unused (an
`overrun` line says how many): publications never overlap or queue up. `--once` runs one
tick. Other events print a line when they change: `idle`, `capped`, `nothing_newer`,
`skipped` (Hermes or the RPC failed; the next tick tries again).

**Cost**, measured with the real push oracle, receiver and Wormhole binaries
(`tests/tests/push_oracle_publication.rs`): refreshing BTC/USD and ETH/USD takes two
transactions of 85,789 and 93,399 compute units, 10,000 lamports in signatures and about 200
in priority at the default; at 15 s, 5,760 publications a day cost about 58,800,000 lamports
(0.059 SOL). A tick that also posts SOL/USD sends a third transaction, about 15,260 lamports
in all; were the sponsor to stop, that is 88,000,000 a day. The ceiling above covers that case
and the bound each tick reserves before it sends (57,600 lamports at most), so SOL/USD stays
fresh without the publisher pausing. The hot key also
keeps one encoded VAA's rent locked between publications, 1,199,950 lamports on mainnet,
which returns when that VAA is closed; the price accounts exist already and cost no rent.

**Demand** (optional): with `--demand-url`, it publishes only while the web app's demand
answer lists the label `feeds` with `wantedUntilMs` in the future (`MINTBEAM_DEMAND_TOKEN` is
sent as a bearer token). The app's endpoint lists only Play's series today
(`<SYMBOL>/USD:<secs>`); it must add `"feeds": {"wantedUntilMs": <ms>}` to `series` while
someone has Feeds open.

**Container.** The same image, built with the keeper's `mainnet` feature:

```sh
docker build --build-arg KEEPER_FEATURES=mainnet -t mintbeam-publisher .
docker run -d --restart on-failure -e SOLANA_RPC_URL -e PYTH_API_KEY \
  -v /srv/publisher/hot.json:/run/publisher/hot.json:ro \
  -v mintbeam-publisher-ledger:/home/nonroot mintbeam-publisher \
  publish-mainnet-prices --keypair /run/publisher/hot.json \
  --max-spend-lamports-per-day 100000000 --spend-ledger /home/nonroot/spend.jsonl \
  --deployments /opt/mintbeam/deployments/mainnet.json
```

On Dokploy, a second application from this repository: build type Dockerfile, build argument
`KEEPER_FEATURES=mainnet`; the command above after the image name as arguments; environment
`SOLANA_RPC_URL` and `PYTH_API_KEY` (and `MINTBEAM_DEMAND_TOKEN` only with `--demand-url`); a
file mount of the hot key at `/run/publisher/hot.json`, read-only, readable by uid 65532; and
a volume mount at `/home/nonroot`, for the ledger. A new volume takes that folder's owner in
the image, uid 65532, the user the image runs as; a bind mount must be a host folder that uid
65532 can write. The command refuses to start on a ledger it cannot append to, before it
sends anything. Without `KEEPER_FEATURES` the image is the devnet keeper's, built and run as
before.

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

The tests run locally, and nothing reads `~/.config/solana`. Four commands write to a public
cluster (the first three only when run without `--dry-run`):

- `scripts/deploy-devnet.sh`: both programs, to devnet only (it refuses any other genesis);
- `scripts/deploy-mainnet.sh`: `mintbeam_feeds` alone (its deploy, upgrades and the closing of
  its own upload buffer), to mainnet only, under a spending ceiling;
- `mintbeam-keeper register-mainnet-majors`, from the keeper's `mainnet` build only: the three
  majors' feed accounts under the publisher, to mainnet only, under a spending ceiling;
- `mintbeam-keeper publish-mainnet-prices`, from the keeper's `mainnet` build only, to mainnet
  only, signed by a hot key that may be neither the publisher nor the upgrade authority, under
  a daily ceiling and a balance floor. Before signing, it refuses any instruction outside four
  programs: System (`create_account_with_seed` of its own encoded VAA, or `transfer` and
  `allocate_with_seed` to take over its address from a stranger's lamports), the Wormhole receiver
  (`init`, `write`, `verify` and `close_encoded_vaa`), the Pyth push oracle
  (`update_price_feed`) and ComputeBudget. It changes no Mintbeam account: only the hot key's
  balance, its two encoded VAA addresses and the push oracle's shard-0 accounts of the majors,
  which anyone may update with a newer verified price.

Nothing else can write to mainnet: every other keeper command (`setup`, `run`, `register-dex`)
refuses mainnet's genesis hash in every build, the keeper's `mainnet` build also refuses devnet
outside `--rehearsal`, and `read-dex`, `find-pool` and `register-pool` only read, simulate or
print an unsigned transaction. The Hermes
API key lives only in `.env.pyth` (git-ignored, mode 600); no file in the repository
contains it.

Report a vulnerability as [SECURITY.md](SECURITY.md) describes. The feeds binary carries the
same contact in its `security.txt` (`programs/mintbeam_feeds/src/security_txt.rs`).
