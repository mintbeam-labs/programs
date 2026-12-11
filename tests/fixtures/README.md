# Test fixtures

Everything here is local test material. None of it is a real secret or real money.

| File | What it is | Origin |
|---|---|---|
| `keys/local-test-payer.json` | Throwaway keypair (`F6JpXgSu…`), used only as the `[provider] wallet` in `Anchor.toml` and in `solana-cli.yml`. | Generated in this folder. It is never funded on any public cluster. |
| `solana-cli.yml` | Project-local Solana CLI config (localhost RPC, the throwaway key). Passed with `solana -C` so the user's `~/.config/solana` is never read. | Written by hand. |
| `programs/pm_amm.so` | The deployed PREDICT pm-AMM (`GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y`), 1,513,032 bytes, SHA-256 `cd12a8a7ec8a5b4e4654a17464b730086a31c864d5901ae5be43d63bb0b3a457`. | Refreshed read-only from devnet on 2026-12-07 at 05:49 UTC; command below, trimmed to ELF length. |
| `programs/mpl_token_metadata.so` | Metaplex Token Metadata (`metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s`), 705,640 bytes, SHA-256 `1fd50aad73e9bda42efc4f87432dd953d693c17d26f7605ae45c4b1033735f83`. The AMM calls it by CPI when it creates a market. | Refreshed read-only from devnet on 2026-12-07 at 05:49 UTC; command below, trimmed to ELF length. |
| `programs/pyth_solana_receiver.so` | The deployed Pyth Solana receiver (`rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ`), 481,504 bytes, SHA-256 `543b7a43b58607ba368a5ce76bff9f51408470f1a1e2fb174393dbdf1f5e1a5a`. | Refreshed read-only from devnet on 2026-12-07 at 05:49 UTC; command below, trimmed to ELF length. |
| `programs/wormhole_receiver.so` | The Wormhole receiver the Pyth receiver config names (`HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ`), 426,864 bytes, SHA-256 `51c30071d5e70492c2c48be869ac29b9f036b5fe2c3552743e01faf4b3160ca2`. It verifies the guardian signatures of the VAA. | Refreshed read-only from devnet on 2026-12-07 at 05:49 UTC; command below, trimmed to ELF length. |
| `programs/raydium_cpmm.so` | The deployed Raydium CPMM (`CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C`), 749,848 bytes, SHA-256 `2d9e1c76fd3f760542b19067f3eafaef5febb66bcbfe86bb09f5c7c7b16591de`. `tests/audit_dex_manipulation.rs` swaps through it in the same transaction as a DEX feed read. | Dumped read-only from mainnet-beta on 2026-12-10 (raw dump 793,824 bytes); command below with `--url mainnet-beta`, trimmed to ELF length. |
| `programs/pyth_push_oracle.so` | The Pyth push oracle (`pythWSnswVUd12oZpeFP8e9CVaEqJg25g1Vtc2biRsT`), 277,192 bytes, SHA-256 `b88b7220f48f2316ace59083b5f9ad73c82393609c5020f9fcf232103b14218d`. Its permissionless `update_price_feed` writes the shard-0 accounts Feeds' mainnet majors read; `tests/push_oracle_publication.rs` posts through it what `publish-mainnet-prices` sends. | Dumped read-only from mainnet-beta on 2026-12-10 (raw dump 279,184 bytes; last deployed in slot 261073328); command below with `--url mainnet-beta`, trimmed to ELF length. |
| `pyth/` | REAL signed Pyth updates from Hermes (BTC/USD for one 5-minute window, SOL/USD and ETH/USD for one boundary) and three mainnet accounts the receiver reads. Public data; see `pyth/README.md`. | Fetched and dumped read-only on 2026-12-06. |

Price data in the tests comes in two kinds:
- **FIXTURE** prices: the round tests use the `tests/mock_oracle` program, a test double, and the
  edge-case Pyth tests (`pyth_fixture.rs`) write hand-built `PriceUpdateV2` accounts straight
  into the in-process chain. Neither carries a signature.
- **REAL** prices: `pyth_real_receiver.rs`, `pyth_real_round.rs`, `push_oracle_publication.rs`
  and `release_build.rs` post the signed Hermes updates in `pyth/` through the deployed binaries above, so every
  `PriceUpdateV2` they read was created by the real receiver after real Wormhole verification.

## Refresh program binaries

Use the pinned CLI with the throwaway fixture key and explicit cluster:

```sh
. scripts/toolchain.sh
use_pinned_toolchain
solana -C tests/fixtures/solana-cli.yml --url devnet \
  --keypair tests/fixtures/keys/local-test-payer.json \
  program dump <program-id> /tmp/program.so
```

The dump includes unused allocation bytes. Keep the ELF through the end of its section
header table (`e_shoff + e_shentsize * e_shnum`) and hash those bytes. The raw dumps were
1,532,584 (pm-AMM), 1,295,344 (Metaplex), 1,355,920 (Pyth), and 1,356,352 bytes (Wormhole).
The refresh changed only Metaplex: the previous mainnet fixture had a different hash;
the other three trimmed programs match byte for byte. Existing SBPF v0 deployments remain
executable even though devnet now requires SBPF v3 for new deployments.
