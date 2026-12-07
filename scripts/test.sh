#!/usr/bin/env sh
# Every Mintbeam test in one command: build the programs, then run unit tests, the
# keeper's tests and the in-process (LiteSVM) integration tests against the deployed
# pm-AMM, Pyth receiver and Wormhole receiver binaries. No network.
#
# The toolchain (Solana CLI, cargo-build-sbf, platform-tools, anchor-cli, SBPF version)
# is pinned in scripts/toolchain.sh; this script puts it first on PATH and fails with
# install instructions when a pinned tool is missing. Nothing global is switched.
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
. scripts/toolchain.sh
use_pinned_toolchain
python3 -m unittest discover -s scripts -p 'test_*.py'

TEST_OUT=target/test-sbf

build_test_binaries() {
    cargo build-sbf --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" \
        --manifest-path tests/mock_oracle/Cargo.toml --sbf-out-dir "$TEST_OUT"
    cargo build-sbf --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" \
        --manifest-path programs/mintbeam_feeds/Cargo.toml --sbf-out-dir "$TEST_OUT" \
        --features mock-oracle
}

build_release_programs() {
    # anchor passes its own --tools-version; use_pinned_toolchain checks that the
    # pinned cargo-build-sbf defaults to $PLATFORM_TOOLS_VERSION.
    "$ANCHOR" build --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION"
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
