# Test fixtures

Everything here is local test material. None of it is a real secret or real money.

| File | What it is | Origin |
|---|---|---|
| `keys/local-test-payer.json` | Throwaway keypair (`F6JpXgSu…`), used only as the `[provider] wallet` in `Anchor.toml` and in `solana-cli.yml`. | Generated in this folder. It is never funded on any public cluster. |
| `solana-cli.yml` | Project-local Solana CLI config (localhost RPC, the throwaway key). Passed with `solana -C` so the user's `~/.config/solana` is never read. | Written by hand. |
| `programs/pm_amm.so` | The deployed PREDICT pm-AMM (`GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y`), 1,513,032 bytes, SHA-256 `cd12a8a7ec8a5b4e4654a17464b730086a31c864d5901ae5be43d63bb0b3a457`. | `solana -C tests/fixtures/solana-cli.yml program dump -u devnet GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y`, trimmed to the ELF length. Identical on mainnet-beta. |
| `programs/mpl_token_metadata.so` | Metaplex Token Metadata (`metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s`), 707,448 bytes, SHA-256 `99ee61a5159e15a359b01298b52c9f9f912eb19e47bdfe83987c16de52a4b1ff`. The AMM calls it by CPI when it creates a market. | Dumped read-only from mainnet-beta with `solana program dump` and the same local config. |
| `programs/pyth_solana_receiver.so` | The deployed Pyth Solana receiver (`rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ`), 481,504 bytes, SHA-256 `543b7a43b58607ba368a5ce76bff9f51408470f1a1e2fb174393dbdf1f5e1a5a`. | `solana -C tests/fixtures/solana-cli.yml program dump -u m rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ` on 2026-12-06 (21:43:55 UTC), trimmed to the ELF length. |
| `programs/wormhole_receiver.so` | The Wormhole receiver the Pyth receiver config names (`HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ`), 426,864 bytes, SHA-256 `51c30071d5e70492c2c48be869ac29b9f036b5fe2c3552743e01faf4b3160ca2`. It verifies the guardian signatures of the VAA. | Same command and day (21:43:56 UTC), trimmed to the ELF length. |
| `pyth/` | REAL signed Pyth updates from Hermes (BTC/USD for one 5-minute window, SOL/USD and ETH/USD for one boundary) and three mainnet accounts the receiver reads. Public data; see `pyth/README.md`. | Fetched and dumped read-only on 2026-12-06. |

Price data in the tests comes in two kinds:
- **FIXTURE** prices: the round tests use the `tests/mock_oracle` program, a test double, and the
  edge-case Pyth tests (`pyth_fixture.rs`) write hand-built `PriceUpdateV2` accounts straight
  into the in-process chain. Neither carries a signature.
- **REAL** prices: `pyth_real_receiver.rs`, `pyth_real_round.rs` and `release_build.rs` post
  the signed Hermes updates in `pyth/` through the two deployed binaries above, so every
  `PriceUpdateV2` they read was created by the real receiver after real Wormhole verification.
