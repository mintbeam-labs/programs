# vendor/

Third-party source, cloned for reading only. Nothing here is compiled into Mintbeam's
programs, and the Cargo workspace excludes this folder (`exclude = ["vendor"]`).

| Folder | Upstream | Commit | Why it is here |
|---|---|---|---|
| `pm-amm/` | <https://github.com/sparkfun-labs/pm-amm> | `d5b407b6dbb83272e7dcd5b767270d5fd64786f1` (2026-10-15, merge of PR #9 "vault launch authority fix") | Reading the PREDICT pm-AMM's account rules and errors, and the source of its published IDL. |
| `pyth-crosschain/` | <https://github.com/pyth-network/pyth-crosschain> | `511def93bb69c1c0835660effb3676c90233e1ab` (2026-12-02). Shallow, sparse clone: `target_chains/solana/programs/pyth-solana-receiver` and `target_chains/solana/sdk/js/pyth_solana_receiver/src` | Reading the Pyth receiver's account constraints and verification-level rule, and the JS SDK's posting flow and Wormhole receiver IDL, to build `tests/src/wormhole_vaa.rs` and `tests/src/pyth_receiver.rs`. |

The pm-AMM and the Pyth receiver are not Mintbeam's code. Mintbeam calls the AMM by CPI
and reads the receiver's `PriceUpdateV2` accounts.

Derived files outside this folder:
- `idls/pm_amm.json` is a byte-for-byte copy of `pm-amm/idl/pm_amm.json` at the commit above
  (SHA-256 `c1b26cbf6cae4a69d74766aeca635594a03a2bd1f386ea5e0616a5ff4de3795e`).
  `mintbeam_predict` generates its CPI client from it with `declare_program!`.
- `tests/fixtures/programs/pm_amm.so` was not built from this source. It is the deployed
  binary, dumped read-only from devnet; details are in `tests/fixtures/README.md`.
- `tests/fixtures/programs/pyth_solana_receiver.so` and `wormhole_receiver.so` were not built
  from this source either: they are the deployed binaries, dumped read-only from mainnet-beta.
  The deployed binaries are what the tests prove; the vendored source only explains them.
