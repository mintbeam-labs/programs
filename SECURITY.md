# Security policy

## Reporting a vulnerability

Report it privately through GitHub's private vulnerability reporting:
<https://github.com/mintbeam-labs/programs/security/advisories/new>.

Do not open a public issue, and allow time for a fix before you disclose it. Name the
program, the instruction and the accounts involved. A local test (LiteSVM, as in
`tests/`) that shows the problem helps most. Never test against mainnet with real funds.

## In scope

- `programs/mintbeam_feeds`, as deployed on mainnet and devnet.
- `programs/mintbeam_predict`, as deployed on devnet.
- `keeper/`, the off-chain keeper that builds and signs Mintbeam's own transactions.

## Out of scope

- The third-party programs Mintbeam integrates with: the pm-AMM, the Pyth receiver,
  Wormhole, pump.fun, PumpSwap and Raydium. Report those to their maintainers.
- The limits stated in the README under "What a feed read promises", such as moving a
  DEX pool's spot price inside one transaction. They are known and documented.
- Test-only code under `tests/`, including the mock oracle.

## Upgrades

The programs are upgradeable. One key holds each program's upgrade authority, with no
multisig and no timelock: a fix can ship quickly, and so can any other change of behaviour.
