# DEX spot feeds

`mintbeam_feeds` prices a token from an authenticated pool and a Pyth-priced
paired asset, returning `ObservedPrice` through the existing `read_price`
instruction. Pool state and every dependency travel with the transaction;
the program performs no RPC requests.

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
token then. Surfpool lazily caches accounts, so restart or refresh a long-lived
fork if its Pyth account has become stale.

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
