#!/usr/bin/env sh
# Every Mintbeam test in one command: build the programs, then run unit tests, the
# keeper's read-side tests and the in-process (LiteSVM) integration tests against
# the deployed pm-AMM, Pyth receiver and Wormhole receiver binaries. No network.
#
# Why `--arch v1`: Anchor 1.2.1 defaults to SBPF v3, which is not active on devnet
# or mainnet (checked 2026-12-06) and which LiteSVM refuses to load.
#
# Two builds of `mintbeam_feeds`:
#   1. TEST build with the test-only `mock-oracle` feature, copied to target/test-sbf/
#      (the mock-oracle integration tests load it);
#   2. RELEASE build (`target/deploy`, what a deploy would ship), which cannot read
#      mock prices; `tests/tests/release_build.rs` checks exactly that.
#
# Usage: ./scripts/test.sh            (all tests)
#        ./scripts/test.sh -- --nocapture   (also print compute-unit metrics)
set -eu
cd "$(dirname "$0")/.."
anchor build --arch v1 -p mintbeam_feeds --no-idl -- --features mock-oracle
mkdir -p target/test-sbf
cp target/deploy/mintbeam_feeds.so target/test-sbf/mintbeam_feeds.so
anchor build --arch v1
cargo test --workspace "$@"
# Cargo unifies features across the workspace (the tests crate enables
# `mock-oracle`), so the feeds unit tests run once more without it.
cargo test -p mintbeam_feeds "$@"
