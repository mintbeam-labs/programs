# Real Pyth fixtures

Everything in this folder is **real, public data**: signed Pyth price updates and
mainnet account state. No API key, keypair or private data is stored here. The tests
read these files and never call the network.

## Signed updates (Hermes)

Fetched on **2026-12-06 at 21:43:09–21:43:12 UTC** with four read-only GETs to
`https://hermes.pyth.network`. Each file is the full response body, exactly as
returned (`binary` holds the signed payload in hex, `parsed` holds Hermes's unsigned
parse of it).

| File | Feed | Boundary (`publish_time`) | Price (expo −8) | Conf | Guardians that signed |
|---|---|---|---|---|---|
| `btc_usd_1796591400.json` | BTC/USD | 1796591400 = 2026-12-06T21:10:00Z (window open) | 4656824955344 (46,568.25 USD) | 2255044656 (0.048%) | 1, 2, 3 |
| `btc_usd_1796591700.json` | BTC/USD | 1796591700 = 21:15:00Z (window close) | 4645845660599 (46,458.46 USD) | 2064339401 (0.044%) | 0, 1, 2 |
| `sol_usd_1796591400.json` | SOL/USD | 1796591400 | 6198947477 (61.99 USD) | 2052523 (0.033%) | 1, 2, 3 |
| `eth_usd_1796591400.json` | ETH/USD | 1796591400 | 144517640920 (1,445.18 USD) | 94259080 (0.065%) | 0, 1, 2 |

Every update has `publish_time == T` and `prev_publish_time == T − 1`. The payload is
a PNAU accumulator update (631 bytes): one Wormhole VAA (292 bytes, guardian set 1,
3 signatures over a Merkle root) and one 85-byte price message with a 12-step Merkle
proof. The BTC window closes lower than it opens, so a round on it resolves **Down**.

Hermes picks a different 3-of-5 signer set from one request to the next. A later
request for the BTC open (2026-12-06T22:07:57Z, through `keeper/examples/fetch_boundary.rs`)
returned the same signed body and the same Merkle proof, signed by guardians 0, 1, 2
instead of 1, 2, 3. Both sets verify (`both_guardian_subsets_hermes_served_verify`).

How they were fetched (the key is loaded from `.env.pyth` into the fetching process
only and handed to curl on stdin, so it is on no command line and in no file here):

```sh
set -a; . ./.env.pyth; set +a
printf 'Authorization: Bearer %s\n' "$PYTH_API_KEY" | curl -sS -H @- -o btc_usd_1796591400.json \
  "https://hermes.pyth.network/v2/updates/price/1796591400?ids%5B%5D=e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43&encoding=hex&parsed=true"
# same for 1796591700 (BTC), and 1796591400 for SOL (ef0d8b6f…b56d) and ETH (ff61491a…0ace)
```

The response headers carried no rate-limit or plan information.

## Mainnet accounts (`accounts/`)

Dumped read-only on 2026-12-06 at 21:43:57–21:43:58 UTC with
`solana -C tests/fixtures/solana-cli.yml account -u m <address> --output json --output-file accounts/<address>.json`
(the project-local CLI config, so `~/.config/solana` is never read).

| File | Account | Owner | Size |
|---|---|---|---|
| `DaWUKXCyXsnzcvLUyeJRWou8KTn7XtadgTsdhJ6RHS7b.json` | Pyth receiver config: Wormhole `HDwc…`, fee 0 lamports, minimum 3 signatures, data source chain 26 / emitter `6R92oFT6…` | `rec5EKMG…` | 370 B |
| `8hQfT7SVhkCrzUSgBq6u2wYEt1sH3xmofZ5ss3YaydZW.json` | Receiver treasury 0 | System | 0 B |
| `8d9szTd157GKCLcxBqiLUgB7mek3v65rbsy2ErRyjwQ5.json` | Wormhole guardian set 1 (5 keys, never expires): the set the Hermes VAAs name | `HDwcJBJX…` | 124 B |

The programs that own them are in `../programs/` (see `../README.md`).

## SHA-256

```
633ddfea48cdbdfcdc9c935fd030eb259d1d838404fc2553c243f902e36828ae  btc_usd_1796591400.json
cff50a8a056a79b9b987ba96a1bf13e11283ef459be8229a33778ec8822d3289  btc_usd_1796591700.json
78b0f31a6f8a87db2c0e12fb33bdb2f739787b208e79bdb228160e6819ebc248  eth_usd_1796591400.json
70d1c9c19dfb88e0a368c54aa853e6778f463594e07459db8a653b479c13aadf  sol_usd_1796591400.json
4366e189f3f427321bdc9c3dbdda849f2e99695b2139dac087bb287aa3230371  accounts/8d9szTd157GKCLcxBqiLUgB7mek3v65rbsy2ErRyjwQ5.json
06c3d08e84749ec41df1cd69c2ffcb61906975fd82ff7731bb9923904d9317b3  accounts/8hQfT7SVhkCrzUSgBq6u2wYEt1sH3xmofZ5ss3YaydZW.json
c5776f645330e26e34979459a403c050974c33e04294d9cb4615371eeac724ae  accounts/DaWUKXCyXsnzcvLUyeJRWou8KTn7XtadgTsdhJ6RHS7b.json
```
