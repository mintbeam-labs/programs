# CLAUDE.md

Standards for anyone working in this repository, human or agent. Read this before changing code.

## What this is

Solana programs for Mintbeam's Up/Down rounds (`mintbeam_feeds`, `mintbeam_predict`), their
integration tests and the keeper's read side. `README.md` has the layout and the details.

Run every test with one command, from the repository root:

```sh
./scripts/test.sh
```

Use `scripts/toolchain.sh` for the project pins: Agave 4.5.0-rc.1, cargo-build-sbf 4.6.0,
platform-tools v1.58, Anchor 1.2.2, Rust 1.100.1 and SBPF v3. The scripts select them without
changing global configuration. Do not call the global `anchor test`: the single command
builds separate mock/release binaries and checks the ELF architecture and mock exclusion.
Do not bypass `scripts/bin/cargo-build-sbf`: it prevents rustup alias races between builds.
Pass `--tools-version` explicitly when invoking the pinned Anchor builder manually.

## Commits

- Conventional Commits, one line: `type(scope): summary`, lower-case type, imperative summary.
  Examples: `feat(predict): add close_round`, `fix(feeds): reject stale boundary`,
  `test(keeper): cover hermes errors`, `docs: update readme`, `chore: bump anchor`.
- Types: `feat`, `fix`, `chore`, `docs`, `test`, `refactor`, `style`, `build`, `perf`.
- No body and no trailers. Never add `Co-Authored-By` or any mention of AI tools.
- Small commits, one change each. The tests pass at every commit.
- Never commit secrets (`.env`, `.env.*`), build output, or agent working files: plans, specs,
  reports, evidence, session notes. This file is the only agent-facing file in the repository.
- No personal details in code, config or docs: no real names, email addresses or absolute
  home paths.

## Safety

- Everything runs locally (LiteSVM). Do not deploy, airdrop or send transactions to devnet or
  mainnet without the repository owner's explicit go-ahead. Read-only RPC calls are fine.
- Never read, use or modify `~/.config/solana` or any personal keypair. The only key in this
  repository is the throwaway test payer in `tests/fixtures/keys/`.
- The Hermes API key lives only in `.env.pyth` (git-ignored). Never print it, log it or write
  it to a file. No test calls the network.
- `vendor/` holds third-party source for reading only. The pm-AMM and the Pyth receiver are
  not ours: integrate with them, do not patch them.

## Code style

- Functions: 4-20 lines. Split if longer.
- Files: under 500 lines. Split by responsibility.
- One thing per function, one responsibility per module (SRP).
- Names: specific and unique. Avoid `data`, `handler`, `Manager`. Prefer names that return
  fewer than 5 grep hits in the codebase.
- Types: explicit. No untyped functions.
- No code duplication. Extract shared logic into a function or module.
- Early returns over nested ifs. Max 2 levels of indentation.
- Error messages must include the offending value and the expected shape. Anchor error codes
  are static, so write the detail to the program log right before returning the error
  (`programs/mintbeam_feeds/src/guard.rs`).

## Comments

- Keep existing comments on refactor: they carry intent and provenance.
- Write why, not what.
- Docstrings on public functions: intent plus one usage example.
- Reference the issue or commit when a line exists because of a specific bug or upstream
  constraint.

## Tests

- Every new function gets a test. Bug fixes get a regression test.
- Fake external I/O (RPC, HTTP, filesystem) with named fake types, not inline stubs.
- Tests are fast, independent, repeatable, self-validating and written with the change.
- Integration tests run against the deployed third-party binaries in `tests/fixtures/programs/`,
  not against mocks of them.

## Dependencies and structure

- Inject dependencies through parameters or constructors, not globals.
- Wrap third-party libraries behind a thin interface owned by this project. The price source
  sits behind the `QuoteDecoder` trait; the keeper's HTTP access behind `HermesClient` and
  `DemandClient`.
- Follow Anchor's conventions. Prefer small focused modules over large files.
- The `mock-oracle` feature is for tests only and stays off by default; the release build must
  keep refusing the mock.

## Formatting and logging

- `cargo fmt` defaults. Do not discuss style beyond that.
- Structured JSON for measurement and debug output; plain text only for user-facing CLI output.
