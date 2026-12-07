#!/usr/bin/env sh
# Every Mintbeam test in one command: build the programs, then run unit tests, the
# keeper's read-side tests and the in-process (LiteSVM) integration tests against
# the deployed pm-AMM, Pyth receiver and Wormhole receiver binaries. No network.
#
# Why `--arch v1`: Anchor 1.2.1 defaults to SBPF v3, which is not active on devnet
# or mainnet (checked 2026-12-06) and which LiteSVM refuses to load.
#
# Two kinds of binaries:
#   1. TEST builds in target/test-sbf/, made with `cargo build-sbf`: the test double
#      `tests/mock_oracle`, and `mintbeam_feeds` with the test-only `mock-oracle`
#      feature (the mock-price integration tests load both). Never deployed.
#   2. RELEASE builds in target/deploy/, made with `anchor build`: exactly the two
#      programs listed in Anchor.toml, what a deploy ships. The release feeds build
#      cannot read mock prices; `tests/tests/release_build.rs` checks exactly that.
#
# Usage: ./scripts/test.sh            (all tests)
#        ./scripts/test.sh -- --nocapture   (also print compute-unit metrics)
set -eu
cd "$(dirname "$0")/.."

TEST_OUT=target/test-sbf

build_test_binaries() {
    cargo build-sbf --arch v1 --manifest-path tests/mock_oracle/Cargo.toml \
        --sbf-out-dir "$TEST_OUT"
    cargo build-sbf --arch v1 --manifest-path programs/mintbeam_feeds/Cargo.toml \
        --sbf-out-dir "$TEST_OUT" --features mock-oracle
}

build_release_programs() {
    anchor build --arch v1
}

run_tests() {
    cargo test --workspace "$@"
    # Cargo unifies features across the workspace (the tests crate enables
    # `mock-oracle`), so the feeds unit tests run once more without it.
    cargo test -p mintbeam_feeds "$@"
}

build_test_binaries
build_release_programs
run_tests "$@"
