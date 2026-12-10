# DEX spot feeds

`mintbeam_feeds` prices a token from an authenticated pool and a Pyth-priced
paired asset, returning `ObservedPrice` through the existing `read_price`
instruction. Pool state and every dependency travel with the transaction;
the program performs no RPC requests.

## Manipulation: what a DEX price is worth

A DEX feed price is the pool's spot price at the instant of the read. Anyone
can swap into the pool, read and swap back in one transaction or one bundle.
The round trip costs the pool fees, and the capital can be flash-borrowed.

**Measured** in a local LiteSVM test (`tests/tests/audit_dex_manipulation.rs`)
with the release feeds binary, the deployed Raydium CPMM binary, the
USELESS/WSOL pool snapshot (`Q2sPHPdUWFMg7M7wwrQKLrn619cAucfRsmhVJffodSp`,
18,570 net WSOL), a 1,000 WSOL floor and a real signed SOL/USD update. One
transaction swapped 7,800 SOL in, read, swapped every token back and read again:

| Read | USD price |
|---|---|
| Before the transaction | 0.0796 |
| Inside it, after the swap in | 0.1603 (×2.01) |
| Inside it, after the swap back | 0.0797 |

The trader lost 28.39 SOL, 0.36 % of what it moved, all of it pool fees
(about $1,760 at the fixture's SOL price of $61.99).

**Modelled, not run:** the CPMM constant product on the same snapshot and fees
(0.25 % trade fee). The model reproduces the measured run to the lamport.

| Price move | SOL moved | Round-trip cost |
|---|---|---|
| +1 % | 92.9 | 0.46 SOL |
| +5 % | 459.7 | 2.25 SOL |
| +10 % | 908.6 | 4.34 SOL |
| +50 % | 4,183.9 | 17.37 SOL |
| ×2 | 7,711.2 | 28.15 SOL |
| ×5 | 23,011.1 | 56.54 SOL |

Smaller pools move for less. Neither PumpSwap pools nor pump.fun curves were
run, but they have similar fees and usually far smaller reserves. On a pool
where one party holds all the liquidity, that party sets the price.

What does not protect a reader:

* The liquidity floor. Buying the token raises the paired reserve, so an upward
  move never trips it. A downward move trips it only after the price has fallen
  by (paired reserve ÷ floor)², about 345× for the pool above.
* `conf`. It carries only the Pyth leg's uncertainty.
* `publish_time`. It is the Pyth leg's, so a DEX price looks as fresh as Pyth.

Never lend, liquidate, settle or value collateral on a DEX feed price. The
rules for every reader are in the README, under "What a feed read promises".

## Supported pools and quote assets

| Layout | Price reserves | Liquidity floor |
|---|---|---|
| `PumpCurve` | Virtual quote / virtual token | Real quote reserve |
| `PumpSwap` | (Quote vault + signed virtual quote adjustment) / base vault | Paired vault minus owed fees |
| `RaydiumCpmm` | Vaults minus protocol, fund and creator fees | Net paired vault |

Both orientations of a vault-based pool are supported. Pump curves prove the
token through their canonical mint-derived PDA. A completed curve returns
`PoolMigrated`; it cannot keep answering after graduation.

Major bindings are compiled into `asset_binding.rs`:

* Wrapped SOL → Pyth SOL/USD.
* Native mainnet USDC → Pyth USDC/USD (its observed USD price, **not** an assumed $1).

`register_feed` derives `asset_mint` from the source kind and Pyth feed id.
The display symbol cannot change this binding. Other Pyth feeds, including
BTC/USD and ETH/USD, still work as direct oracle feeds but are unbound for DEX
composition until their specific wrapped-token mints receive audited bindings.
DEX feeds cannot back other DEX feeds.

Mint decimals are read from initialized SPL Token or Token-2022 mint accounts,
bounded to 0–18. Prices describe raw token units normalized by mint decimals;
transfer fees, hooks, slippage and UI-scaled amounts do not turn the result into
an executable swap quote.

## Registration and reads

`register_dex_feed(DexRegistration)` takes:

* arguments: padded symbol, layout, existing feed limits, nonzero paired-liquidity floor;
* accounts: authority, payer, new feed PDA, pool, token mint, paired mint, major feed,
  system program;
* remaining accounts: no vaults for `PumpCurve`; the two vaults in the pool's
  native ordering for `PumpSwap` / `RaydiumCpmm`.

The program checks the compiled DEX owner, discriminator, pair, mint decimals,
vault references and token-account mints, major ownership/asset binding and
real paired liquidity. A positive synthetic reserve cannot satisfy the floor.

`read_price` retains its two declared accounts: feed and price source. For a
DEX feed the price source is its registered pool; append:

1. Registered major `FeedConfig`.
2. Pyth `PriceUpdateV2` for that major.
3. The layout's vaults in native pool order.

The major must pass full verification, feed-id matching, positive-price,
confidence and freshness checks. Both the major's limits and the DEX feed's
limits apply. Pool references and the liquidity floor are checked again on
every read.

Returned `publish_time` and `prev_publish_time` belong to the major leg. Pool
reserves are the current transaction's state; these timestamps do not claim
that the DEX price existed at a historical boundary.

The public SOL/USD shard-zero account
`7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE` was checked on mainnet:
receiver owner `rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ`,
`PriceUpdateV2`, `VerificationLevel::Full`. The same decoder accepts it.
When that public account is fresh, callers need no Mintbeam keeper posting.
Its continued freshness depends on its external publisher; stale data fails.

### Integer arithmetic

```text
USD = paired_reserve / token_reserve
      × 10^(token_decimals - paired_decimals)
      × major_price × 10^major_exponent
```

Output exponent is **−12**, price rounds down and propagated major confidence
rounds up. Long division uses u128 intermediates and avoids multiplying an
entire ratio by a huge decimal scale. Nonpositive rounded prices, overflow and
unsupported exponent shifts fail explicitly.

This retains 10,000 mantissa units at $0.00000001 and represents tens of
thousands of dollars precisely. The i64 ceiling at this exponent is roughly
$9.22 million. Confidence describes the major oracle only; it is not a bound
on pool manipulation, liquidity or execution.

## Graduation / re-pointing

`repoint_dex_feed(layout)` requires the existing feed authority's signature.
It preserves token, paired asset, major feed, limits, symbol and liquidity
floor, and applies the registration checks to the replacement pool and its
mint/vault accounts. The new pool need not be the canonical migration pool;
this is an explicit authority choice. Permissionless migration is not enabled.

`record_observation` rejects every DEX spot feed with `DexObservationDisabled`,
including calls through Predict. No DEX spot settlement mechanism is enabled.

## Keeper CLI

```sh
cargo run -p mintbeam_keeper --bin mintbeam-keeper -- \
  find-pool <MINT> --url https://api.mainnet-beta.solana.com
```

The command prints one JSON object; diagnostics go to stderr. It derives the
pump.fun curve, canonical PumpSwap pool, and Raydium CPMM pools for config
indexes 0–7 before using mint-filtered `getProgramAccounts` searches. Searches
also cover arbitrary-address CPMM and noncanonical PumpSwap pools.

Results are ranked by **real paired liquidity**, with other validated pools
listed as alternatives. Quote selection is explicit: default wrapped SOL,
or `--paired <MINT>` (for example USDC). Rankings do not compare raw SOL units
against raw USDC units. This is the deepest pool in the discovered candidate
set, not proof of a unique economic “root”.

Use `--pool raydium-cpmm:<ADDRESS>` (or `pump-curve`, `pump-swap`) to supply a
candidate when an RPC blocks searches. Every candidate is authenticated.
Blocked searches are reported as partial discovery. The program refetches
each pool and dependencies in one RPC batch before calculating reserves.

The default major price account is Pyth shard zero; override with
`--major-price <ACCOUNT>`. USD fields are null with an explanatory warning if
the major is missing, stale or invalid. Integer amounts are decimal strings,
with explicit exponents. `--major-feed <ADDRESS>` supplies the registered
major reference for clients building reads.

```sh
cargo run -p mintbeam_keeper --bin mintbeam-keeper -- \
  register-pool <MINT> --url http://127.0.0.1:19899 \
  --authority <PUBLIC_KEY> --major-feed <FEED_PDA> \
  --symbol TOKEN/USD --floor 1000000000
```

This validates discovery, major binding and floor, then returns an **unsigned
transaction** in base64 plus the new feed address. It sends nothing and reads
no keypair. The recent blockhash expires; sign promptly or rebuild.

### Registering and reading through the keeper

```sh
mintbeam-keeper register-dex <MINT> --url <RPC> --keypair <FILE> \
  --symbol LUCY/USD --floor 25000000000 \
  [--paired <MINT>] [--pool LAYOUT:ADDRESS] [--major-price <ACCOUNT>] \
  [--deployments <FILE>] [--rehearsal]
```

`register-dex` **sends**. It first runs the keeper's cluster guard (devnet by
genesis hash, or a loopback fork with `--rehearsal`; mainnet is always refused)
and requires the deployments file to record the same genesis hash. The major
feed is the file's registered Pyth feed bound to the paired mint (SOL/USD for
wrapped SOL). It selects the deepest validated pool, checks the floor and the
major, signs `register_dex_feed` with `--keypair` as authority and payer, and
waits for finalization. It then reads the feed back from the chain and writes
its entry into the file's `dex_feeds` list: `deployments/devnet.json` by
default, while a fork must name its own file with `--deployments`. A rerun for
an existing feed sends nothing and rewrites the same entry; a symbol that
already prices another token is refused. `setup` keeps `dex_feeds` when it
rewrites the file, and a file without the list reads as an empty one.

```sh
mintbeam-keeper read-dex LUCY/USD --url <RPC> [--deployments <FILE>]
```

`read-dex` signs and sends nothing. It simulates `read_price` with exactly the
entry's `read_accounts` (`sigVerify: false`, `replaceRecentBlockhash: true`,
fee payer the file's `keeper`, never charged) and prints one JSON object:
`symbol`, `feed`, `token_mint`, `pool`, `layout`, `reserves` (token, paired,
real paired liquidity, floor), `paired_price` (token price in the paired asset),
`major_usd` (the major's stored Pyth price), `usd_price` (the on-chain return
value as an exact decimal string), `onchain` (that return value as mantissa,
exponent, confidence and publish time), `compute_units` and `slot`. Reserves and
the major are read with the same decoders in a separate request, so their slot
can differ slightly from the simulation's. Every price object also carries an
exact `decimal` string.

A `dex_feeds` entry (fork example):

```json
{
  "symbol": "LUCY/USD",
  "address": "7qaqhUsAnmFU711r33WhibSSYgy6h8kuApBNfTLUXEEF",
  "token_mint": "J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump",
  "token_decimals": 6,
  "pool": "9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV",
  "layout": "pump-swap",
  "paired_mint": "So11111111111111111111111111111111111111112",
  "paired_decimals": 9,
  "major_feed": "AMzA3hevg8zahgpqU1CGSErD7QgGmpQzsckR4QscpEQk",
  "major_price_account": "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE",
  "vaults": ["84GpEb8t9SCJ1Huz7JME1aRmErpb3e8mDtunbakCiQkU",
             "C7xUCTtV3M2Ycq8ihh6vxE3LpdsytR8MbRg9qFCopnvS"],
  "min_paired_reserve": "25000000000",
  "max_price_age_secs": 60,
  "max_confidence_bps": 50,
  "read_accounts": ["7qaqhUsAnmFU711r33WhibSSYgy6h8kuApBNfTLUXEEF",
                    "9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV",
                    "AMzA3hevg8zahgpqU1CGSErD7QgGmpQzsckR4QscpEQk",
                    "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE",
                    "84GpEb8t9SCJ1Huz7JME1aRmErpb3e8mDtunbakCiQkU",
                    "C7xUCTtV3M2Ycq8ihh6vxE3LpdsytR8MbRg9qFCopnvS"]
}
```

A client reproduces the read without discovery: one instruction to
`mintbeam_feeds` with data `76793355df75d17c` (the Anchor `read_price`
discriminator) and `read_accounts` in order, all read-only and unsigned; simulate
it as above; decode the base64 `returnData` as `ObservedPrice`: `price` i64,
`conf` u64, `expo` i32, `publish_time` i64, `prev_publish_time` i64, all
little-endian, 36 bytes. The cluster trims trailing zero bytes from return
data, so pad it with zeros to 36 bytes first. USD = `price × 10^expo`
(`expo` is −12).

## Local fork example

`keeper/examples/dex_fork.rs` accepts only bare loopback RPC URLs. After loading
the release feeds binary at the program's declared address in a mainnet fork:

Surfpool's local `surfnet_writeProgram` RPC accepts
`[program_id, hex_encoded_elf, 0]` and creates the loader accounts. Use declared
program id `4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS` and
`target/deploy/mintbeam_feeds.so`; a build-generated keypair may have a different
address. This local shortcut needs no deployment keypair.

```sh
cargo run -p mintbeam_keeper --example dex_fork -- \
  http://127.0.0.1:19899 tests/fixtures/keys/local-test-payer.json
```

It registers SOL/USD and two real tokens, reads each pool through `read_price`,
and prints reserves, token/SOL, SOL/USD, the on-chain USD return value and
compute units. Pyth is read from the forked public account; no price is posted.
The hardcoded curve may eventually graduate; update the example's active
token then.

A long-lived fork does not keep the public SOL/USD account fresh by itself:
surfpool serves the first copy it fetched, and its clock drifts behind wall
time, so a just-published price reads as dated in the future. A fork that serves
DEX feeds for longer than a minute needs a helper that keeps the clock near wall
time (`surfnet_timeTravel`) and copies SOL/USD and every pool and vault from
mainnet every few seconds (`surfnet_setAccount`). `surfnet_streamAccount` is
not a substitute: with it, simulations intermittently saw the account as
missing. Mainnet updates that account about every 50–55 s, which leaves only a
few seconds of slack against a 60 s maximum age.

## Devnet

pump.fun and PumpSwap run on devnet at the mainnet program ids the decoders
pin, and the public SOL/USD account there is kept fresh (observed ages 4–18 s),
so DEX feeds work there without posting a price; a pump-swap feed has been
registered and read on devnet (`deployments/devnet.json`).
Raydium CPMM runs on devnet under a different program id, so `raydium-cpmm`
pools are not readable there. Devnet tokens have little real liquidity; choose
the floor from `find-pool`'s `real_paired_liquidity`.

## Client layout migration

Only **`FeedConfig`** changes:

* its original authority/symbol/source/limits/bump prefix is preserved;
* append `asset_mint: Pubkey`;
* append `dex: Option<DexFeedConfig>`, whose fields are pool, layout,
  paired mint, token decimals, paired decimals, major feed and liquidity floor.

Maximum allocated size is **240 bytes including the discriminator**, previously
100. Pyth feeds serialize the `None` variant; do not assume every serialized
feed is the maximum size. Existing pre-change accounts need re-registration;
there is no account migration instruction. Feed PDA seeds and source enum
ordinals are unchanged. `ObservedPrice`, `PriceObservation`, Predict accounts
and the existing instruction arguments are unchanged. New registration and
re-point instructions and types appear in the regenerated Anchor IDL.

## Sources and verification

Decoder headers pin the official upstream commits. Real account provenance,
slots, independent price arithmetic and refetch commands are in
[`tests/fixtures/dex/README.md`](../tests/fixtures/dex/README.md).
Run all verification with `./scripts/test.sh`.
