# Real DEX accounts

Read-only `getMultipleAccounts` snapshots from public mainnet RPC on 2026-12-07.
Each JSON preserves the address, complete RPC account, finalized slot, UTC fetch
time and endpoint. Tests never use the network. No account bytes are fabricated.
Mutation tests copy these snapshots only inside their fresh LiteSVM.

## First snapshot

All seven accounts below were fetched together at **slot 478489421**,
**2026-12-07T06:43:00Z**.

| Address | Role |
|---|---|
| `7LYsx9MobffdYMpL4gviezXeAhxHJ49S6Fjn7qtq9NWs` | Active pump.fun curve |
| `2GqU5XmeXxkkAUWNFYGJSsj9vWup3bybVmRCNz13pump` | Curve token mint (Token-2022, 6 decimals) |
| `9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV` | Canonical PumpSwap pool (Lucy) |
| `J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump` | Lucy mint (Token-2022, 6 decimals) |
| `So11111111111111111111111111111111111111112` | Wrapped SOL mint (9 decimals) |
| `84GpEb8t9SCJ1Huz7JME1aRmErpb3e8mDtunbakCiQkU` | PumpSwap base vault |
| `C7xUCTtV3M2Ycq8ihh6vxE3LpdsytR8MbRg9qFCopnvS` | PumpSwap quote vault |

Source: official `pump-fun/pump-public-docs` commit
`e244b35ba70864c029411e81ed1bbd4dee4d2926`, `idl/pump.json`,
`idl/pump_amm.json`, `docs/PUMP_PROGRAM_README.md`,
`docs/VIRTUAL_QUOTE_RESERVES_FEE_ADJUSTMENT.md`.
The current PumpSwap signed adjustment is material; raw-vault division is wrong.

### Independent arithmetic

Use the real signed SOL/USD update in `../pyth/sol_usd_1796591400.json`,
verified by the real Wormhole and Pyth receiver binaries in LiteSVM:
`6,198,947,477 × 10^-8 USD/SOL`, confidence `2,052,523 × 10^-8`.
The pool snapshot and historical major update are deliberately independent;
the runtime clock is set to the signed update's timestamp for deterministic tests.
This is arithmetic proof, not a claim of contemporaneous market price.

At output exponent -12, with base decimals 6 and paired decimals 9:

* Curve virtual base `458,578,946,919,359`, virtual quote `70,195,113,073`;
  real quote `40,195,113,073` (used for liquidity floor).
  `floor(70,195,113,073 × 6,198,947,477 × 10 / 458,578,946,919,359)`
  = **9,488,787**, or **$0.000009488787**.
* PumpSwap base vault `165,914,053,858,167`, quote vault `107,794,258,757`;
  signed virtual quote `17,579,676,189`, effective quote `125,373,934,946`.
  Protocol/creator fees `123,864 + 4,706,713` are excluded from real liquidity,
  but are already included in the signed pricing adjustment.
  `floor(125,373,934,946 × 6,198,947,477 × 10 / 165,914,053,858,167)`
  = **46,842,712**, or **$0.000046842712**.

Confidence is scaled with the same ratio, rounded upward: 3,142 and 15,511.
It measures the Pyth leg only, not spot manipulation or executable slippage.

## Raydium CPMM snapshot

Fetched together at **slot 478490054**, **2026-12-07T06:45:17Z**.
The shared wrapped-SOL mint is immutable and reused from the first snapshot.

| Address | Role |
|---|---|
| `Q2sPHPdUWFMg7M7wwrQKLrn619cAucfRsmhVJffodSp` | USELESS/SOL CPMM pool |
| `Dz9mQ9NzkBcCsuGPFJ3r1bS4wgqKMHBPiVuniW8Mbonk` | Token mint (6 decimals) |
| `HgNPDD8bpbSrGyHegiCT5xrYxHTfwLfZydwGkjNCJRKA` | Vault 0: SOL |
| `9xsCiNwYQXM3ZeHFSVj9JQdP1vREJREpN23f6wvxA1ty` | Vault 1: token |

Source: official `raydium-io/raydium-cp-swap` commit
`3d69122790e97cd6aff24e8ba95940793773f58c`, `programs/cp-swap/src/lib.rs`,
`states/pool.rs`: packed `PoolState`, `vault_amount_without_fee` and
`token_price_x32`. Pool length 637 bytes and discriminator match the mainnet account.

The token is side 1, proving reversed ordering. SOL net:
`18,569,970,544,283 - 78,368,088 - 38,307,080 = 18,569,853,869,115`.
Token net:
`14,463,940,174,909 - 55,363,249 - 32,016,888 = 14,463,852,794,772`.
Creator fees are zero in this snapshot; mutations test their inclusion.

`floor(18,569,853,869,115 × 6,198,947,477 × 10 / 14,463,852,794,772)`
= **79,587,057,766**, exponent −12, or **$0.079587057766**.
Confidence rounds up to **26,351,936**.

## Raydium CPMM swap accounts

Fetched read-only with `solana -C tests/fixtures/solana-cli.yml account <address>
--output json` from public mainnet RPC on 2026-12-10, around slot **479884417**,
for the swap in `tests/audit_dex_manipulation.rs`. They are later than the pool
snapshot above; the swap reads only the config's fee rates and writes the
observation's ring buffer, so the price arithmetic still comes from that snapshot.

| Address | Role |
|---|---|
| `D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2` | The pool's `amm_config`: index 0, trade fee 2,500 ppm (0.25%), protocol 120,000 and fund 40,000 ppm of the trade fee |
| `4UdSz2kMddtX4woMmdgkWg75fdBP8FgYwqfkh4ri7mnD` | The pool's `observation_key` (4,075 bytes) |

## Public Pyth shard-zero account

`7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE.json` was fetched at
**slot 478492145**, **2026-12-07T06:52:40Z**. It is a 134-byte
receiver-owned `PriceUpdateV2` with full verification and SOL/USD feed id.
Tests deserialize the fixture and read DEX USD prices without posting an
update. Its PDA follows Pyth's SDK `getPriceFeedAccountForProgram`: seeds
`[shard_u16_le, feed_id]`, shard 0, program
`pythWSnswVUd12oZpeFP8e9CVaEqJg25g1Vtc2biRsT`.

## Refetch

Pass the addresses as one batch to keep pool and vaults at a single slot:

```sh
curl https://api.mainnet-beta.solana.com -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getMultipleAccounts","params":[["<pool>","<mint>","<paired mint>","<vault0>","<vault1>"],{"encoding":"base64","commitment":"finalized"}]}'
```

Wrap each `result.value[i]` as `{"pubkey": address, "account": value,
"slot": result.context.slot, "fetched_at": UTC, "rpc": endpoint}`.
A refetch changes reserves and requires recalculating the exact expected prices.
