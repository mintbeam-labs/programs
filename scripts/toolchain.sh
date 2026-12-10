# shellcheck shell=sh disable=SC2034  # sourced: the callers read these variables
# The one place that names the toolchain. scripts/test.sh and scripts/deploy-devnet.sh
# source this file and call `use_pinned_toolchain`, which puts the pinned Solana CLI and
# isolated cargo-build-sbf launcher first on PATH and points $ANCHOR at anchor-cli. Nothing global
# is switched: no `agave-install init`, no `avm use`, no edit of ~/.config/solana.
#
# Rust for host builds is pinned in rust-toolchain.toml (rustup reads only that file) and
# anchor-lang/anchor-spl in Cargo.toml; `check_pins` fails if they drift from the values here.
#
# Why these versions (checked 2026-12-07):
#   - Agave 4.5.0-rc.1 is what devnet, testnet and mainnet RPCs report, and Anza publishes
#     it as a normal (not pre-) release: "Mainnet-beta Upgrade Candidate ... also
#     recommended for Testnet and Devnet". From 4.5, cargo-build-sbf ships separately.
#   - cargo-build-sbf 4.6.0 is its latest release; it defaults to platform-tools v1.58.
#   - SBPF v3: active on devnet (epoch 1069) and mainnet (epoch 993); devnet refuses new
#     v0-v2 deployments since epoch 1224 (SIMD-0500). No cluster has a v4 feature gate.

SOLANA_VERSION=4.5.0-rc.1
CARGO_BUILD_SBF_VERSION=4.6.0
PLATFORM_TOOLS_VERSION=v1.58
ANCHOR_VERSION=1.2.2
RUST_VERSION=1.100.1
SBPF_ARCH=v3

SOLANA_RELEASES="$HOME/.local/share/solana/install/releases"
CARGO_BUILD_SBF_HOME="$HOME/.local/share/solana/cargo-build-sbf"
ANCHOR_BIN_DIR="$HOME/.avm/bin"

toolchain_die() {
    printf 'toolchain: %s\n' "$*" >&2
    exit 1
}

# Where each pinned tool must be, and how to install it there without touching the
# global state.
require_pinned_tools() {
    [ -x "$SOLANA_BIN/solana" ] || toolchain_die "Solana CLI $SOLANA_VERSION missing at $SOLANA_BIN;" \
        "download solana-release-<target>.tar.bz2 from https://github.com/anza-xyz/agave/releases/tag/v$SOLANA_VERSION" \
        "and unpack it into $SOLANA_RELEASES/$SOLANA_VERSION/ (not agave-install init, which switches the active release)"
    [ -x "$SBF_BIN/cargo-build-sbf" ] || toolchain_die "cargo-build-sbf $CARGO_BUILD_SBF_VERSION missing at $SBF_BIN;" \
        "install it with: cargo install cargo-build-sbf --version $CARGO_BUILD_SBF_VERSION --locked --root $CARGO_BUILD_SBF_HOME/$CARGO_BUILD_SBF_VERSION"
    [ -x "$ANCHOR" ] || toolchain_die "anchor-cli $ANCHOR_VERSION missing at $ANCHOR;" \
        "download anchor-$ANCHOR_VERSION-<target> from https://github.com/otter-sec/anchor/releases/tag/v$ANCHOR_VERSION" \
        "to that path (avm's own source); do not run avm use or change the active version"
}

# rust-toolchain.toml, the anchor-lang pin and the builder's platform-tools default
# must agree with this file. Anchor also receives --tools-version explicitly.
check_pins() {
    check_tool_version "$SOLANA_BIN/solana" "solana-cli $SOLANA_VERSION"
    check_tool_version "$SBF_BIN/cargo-build-sbf" "cargo-build-sbf $CARGO_BUILD_SBF_VERSION"
    check_tool_version "$ANCHOR" "anchor-cli $ANCHOR_VERSION"
    "$SBF_BIN/cargo-build-sbf" --version | grep -q "^Default platform-tools: $PLATFORM_TOOLS_VERSION$" ||
        toolchain_die "cargo-build-sbf $CARGO_BUILD_SBF_VERSION does not default to platform-tools $PLATFORM_TOOLS_VERSION, expected the pair named in scripts/toolchain.sh"
    grep -q "^channel = \"$RUST_VERSION\"$" rust-toolchain.toml ||
        toolchain_die "rust-toolchain.toml does not pin channel \"$RUST_VERSION\", expected it to match scripts/toolchain.sh"
    grep -q "^anchor-lang = { version = \"=$ANCHOR_VERSION\"" Cargo.toml ||
        toolchain_die "Cargo.toml does not pin anchor-lang \"=$ANCHOR_VERSION\", expected it to match scripts/toolchain.sh"
    grep -q "^anchor-spl = { version = \"=$ANCHOR_VERSION\"" Cargo.toml ||
        toolchain_die "Cargo.toml does not pin anchor-spl \"=$ANCHOR_VERSION\", expected it to match scripts/toolchain.sh"
}

# An executable at the expected path can still belong to a different release.
# Example: `check_tool_version "$ANCHOR" "anchor-cli $ANCHOR_VERSION"`.
check_tool_version() {
    actual_version="$("$1" --version | head -n 1)"
    [ "${actual_version%%" ("*}" = "$2" ] ||
        toolchain_die "'$1' reports '$actual_version', expected '$2'"
}

# Where the mainnet build of mintbeam_feeds goes: never target/deploy/, so that it cannot
# stand in for the devnet release (or the other way round).
MAINNET_BUILD_DIR=target/mainnet

# The mainnet build of mintbeam_feeds: the same program with `--features mainnet`, which
# only changes its declared id (programs/mintbeam_feeds/src/lib.rs).
# Example: `use_pinned_toolchain && build_mainnet_feeds && ls "$MAINNET_BUILD_DIR"`.
build_mainnet_feeds() {
    cargo build-sbf --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" \
        --manifest-path programs/mintbeam_feeds/Cargo.toml --features mainnet \
        --sbf-out-dir "$MAINNET_BUILD_DIR" || return 1
    # cargo-build-sbf leaves a fresh program keypair beside the binary when none is there.
    # The mainnet id's keypair lives in .keys/; this random one would only mislead.
    rm -f "$MAINNET_BUILD_DIR/mintbeam_feeds-keypair.json"
}

# Example: `. scripts/toolchain.sh && use_pinned_toolchain && "$ANCHOR" build --arch "$SBPF_ARCH"`
use_pinned_toolchain() {
    SOLANA_BIN="$SOLANA_RELEASES/$SOLANA_VERSION/solana-release/bin"
    SBF_BIN="$CARGO_BUILD_SBF_HOME/$CARGO_BUILD_SBF_VERSION/bin"
    ANCHOR="$ANCHOR_BIN_DIR/anchor-$ANCHOR_VERSION"
    require_pinned_tools
    check_pins
    PATH="$PWD/scripts/bin:$SOLANA_BIN:$SBF_BIN:$PATH"
    export PATH
}
