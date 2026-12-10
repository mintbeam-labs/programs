#!/usr/bin/env sh
# Every Mintbeam test in one command: build the programs, then run unit tests, the
# keeper's tests and the in-process (LiteSVM) integration tests against the deployed
# pm-AMM, Pyth receiver and Wormhole receiver binaries. No network.
#
# The toolchain (Solana CLI, cargo-build-sbf, platform-tools, anchor-cli, SBPF version)
# is pinned in scripts/toolchain.sh; this script puts it first on PATH and fails with
# install instructions when a pinned tool is missing. Nothing global is switched.
#
# Three kinds of binaries:
#   1. TEST builds in target/test-sbf/, made with `cargo build-sbf`: the test double
#      `tests/mock_oracle`, and `mintbeam_feeds` with the test-only `mock-oracle`
#      feature (the mock-price integration tests load both). Never deployed.
#   2. RELEASE builds in target/deploy/, made with `anchor build`: exactly the two
#      programs listed in Anchor.toml, what a deploy ships. The release feeds build
#      cannot read mock prices; `tests/tests/release_build.rs` checks exactly that.
#   3. The MAINNET build of `mintbeam_feeds` in target/mainnet/ (`build_mainnet_feeds`),
#      the same program declaring its mainnet id. `scripts/program_ids.py` checks that
#      each release binary carries its cluster's id and not the other one.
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
    # Anchor's platform-tools default differs from cargo-build-sbf's: pass the pin.
    "$ANCHOR" build --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION"
    build_mainnet_feeds
}

check_release_ids() {
    python3 scripts/program_ids.py check-elf target/deploy/mintbeam_feeds.so mintbeam_feeds devnet
    python3 scripts/program_ids.py check-elf target/deploy/mintbeam_predict.so mintbeam_predict devnet
    python3 scripts/program_ids.py check-elf "$MAINNET_BUILD_DIR/mintbeam_feeds.so" mintbeam_feeds mainnet
    # Predict calls Feeds by CPI with Feeds' id compiled in: its release build must carry
    # the devnet Feeds id and not the mainnet one (no feature unification reaches it).
    python3 scripts/program_ids.py check-elf target/deploy/mintbeam_predict.so mintbeam_feeds devnet
}

run_tests() {
    cargo test --workspace "$@"
    cargo test -p mintbeam_keeper --example dex_fork "$@"
    # Cargo unifies features across the workspace (the tests crate enables
    # `mock-oracle`), so the feeds unit tests run once more without it.
    cargo test -p mintbeam_feeds "$@"
    # The release-build tests once more, against the mainnet artifact at the mainnet id.
    cargo test -p mintbeam_integration_tests --features mainnet --test release_build --test release_artifacts "$@"
    # The keeper's mainnet build (register-mainnet-majors) answers to the mainnet id.
    cargo test -p mintbeam_keeper --features mainnet "$@"
}

build_test_binaries
build_release_programs
check_release_ids
run_tests "$@"
