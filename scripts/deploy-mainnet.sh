#!/usr/bin/env bash
# Deploys `mintbeam_feeds` alone to mainnet: its mainnet build (`--features mainnet`, in
# target/mainnet/), paid by the mainnet payer, under a separate upgrade authority.
# `mintbeam_predict` stays on devnet. Prints the plan and the cost before sending anything.
#
# Refuses to run when:
#   - the RPC's genesis hash is not mainnet's; with --rehearsal, when the URL is not a local
#     surfpool fork (a local URL could be a tunnel to a public RPC);
#   - --max-spend-lamports is missing (mainnet), or the estimate is above it;
#   - a key file is missing or holds another address than expected: the payer
#     .keys/mainnet-payer.json must be MAINNET_PAYER, the upgrade authority
#     .keys/mainnet-upgrade-authority.json must be MAINNET_UPGRADE_AUTHORITY (a different
#     key), and .keys/mintbeam_feeds-mainnet-keypair.json must hold the mainnet
#     `declare_id!` of programs/mintbeam_feeds/src/lib.rs, which must be MAINNET_PROGRAM_ID;
#   - the program's sources have uncommitted changes (mainnet: the deployed binary must be
#     reproducible from the printed commit);
#   - a pinned tool is missing; the binary is not SBPF v3, or does not carry the mainnet id
#     alone (scripts/program_ids.py: a devnet build never goes here);
#   - the Pyth receiver, whose accounts the feeds read, is not deployed;
#   - the program id is already taken by another upgrade authority;
#   - the payer holds less than the estimate.
# While the upload runs, it stops it as soon as the payer's balance has dropped by more than
# --max-spend-lamports since the start. After the deploy it compares the on-chain binary with
# the local build and prints the program's upgrade authority. A rerun after a deploy is an
# upgrade, signed by the same upgrade authority.
#
# Keys are read by path only and never printed, and neither is a recovery phrase: the buffer
# key .keys/mintbeam_feeds-mainnet-buffer.json is made with --silent, so that an
# interrupted upload resumes into the same buffer (or --close-buffers gives its rent back).
# The full RPC URL is never printed either: a private one carries an API key.
#
# Usage: scripts/deploy-mainnet.sh --dry-run --url <mainnet rpc> --max-spend-lamports <n>
#        scripts/deploy-mainnet.sh --url <mainnet rpc> --max-spend-lamports <n> [--priority-fee <µL/CU>]
#        scripts/deploy-mainnet.sh --close-buffers --url <mainnet rpc>
#        scripts/deploy-mainnet.sh --rehearsal --url http://127.0.0.1:<port> --payer <key> \
#            --upgrade-authority <key> --program-keypair <key> [--max-spend-lamports <n>]
#   --dry-run              build and run every check, print the plan and the cost, send nothing.
#   --max-spend-lamports   the most the payer may spend in this run (required on mainnet).
#   --priority-fee         micro-lamports per compute unit (default 20000); in the estimate.
#   --rehearsal            target a local surfpool fork with throwaway keys given by path.
#   --close-buffers        close the buffer an interrupted upload left, then exit.
# SOLANA_RPC_URL stands in for a missing --url, so that a keyed URL stays out of the history.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
# shellcheck source=scripts/toolchain.sh
. scripts/toolchain.sh
# shellcheck source=scripts/deploy_lib.sh
. scripts/deploy_lib.sh

readonly DEPLOY_NAME="deploy-mainnet"
readonly MAINNET_GENESIS="5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
readonly CLI_CONFIG="scripts/solana-mainnet.yml"
readonly PROGRAM="mintbeam_feeds"
# Created by the repository owner for mainnet (public addresses only).
readonly MAINNET_PAYER="3JUPTgTadJ7E16gDF6c1VuSNCyqwAjKAFzThVp7tL8q9"
readonly MAINNET_UPGRADE_AUTHORITY="CJ841sEqsA3rKPauVL7YPJpnSpjaG2xfwsqBWkZKqEwz"
# The program id the owner created; the mainnet `declare_id!` must name it (a rehearsal
# replaces both with a throwaway stand-in).
readonly MAINNET_PROGRAM_ID="MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE"
readonly PAYER_KEY=".keys/mainnet-payer.json"
readonly UPGRADE_AUTHORITY_KEY=".keys/mainnet-upgrade-authority.json"
readonly PROGRAM_KEY=".keys/mintbeam_feeds-mainnet-keypair.json"
readonly BUFFER_KEY=".keys/mintbeam_feeds-mainnet-buffer.json"
readonly PYTH_RECEIVER="rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
# What a commit pins of the binary: the program, the lockfile and the toolchain pins.
readonly BUILD_INPUTS="programs/mintbeam_feeds Cargo.toml Cargo.lock rust-toolchain.toml scripts/toolchain.sh"
# Program bytes per write transaction with two signers (payer and upgrade authority) and
# the compute budget instructions. In the rehearsal of 2026-12-10 the CLI wrote the 307,256
# bytes in 341 writes (about 901 each); a lower figure keeps the estimate on the safe side.
readonly WRITE_CHUNK_BYTES=800
readonly DEFAULT_PRIORITY_FEE=20000
# How often the payer's balance is read while the upload runs (tests shorten it).
readonly SPEND_POLL_SECS="${DEPLOY_SPEND_POLL_SECS:-5}"

DRY_RUN=0
REHEARSAL=0
CLOSE_BUFFERS=0
URL="${SOLANA_RPC_URL:-}"
PAYER="$PAYER_KEY"
AUTHORITY="$UPGRADE_AUTHORITY_KEY"
PROGRAM_KEYPAIR="$PROGRAM_KEY"
PAYER_ADDRESS=""
AUTHORITY_ADDRESS=""
PROGRAM_ID=""
MAX_SPEND_LAMPORTS=""
COMPUTE_UNIT_PRICE="$DEFAULT_PRIORITY_FEE"
ESTIMATE_LAMPORTS=0
START_BALANCE=0
PARSED_COUNT=1

parse_one() {
    PARSED_COUNT=2
    case "$1" in
        --url) URL="$(require_value "$@")" ;;
        --max-spend-lamports) MAX_SPEND_LAMPORTS="$(whole_number "$1" "$(require_value "$@")")" ;;
        --priority-fee) COMPUTE_UNIT_PRICE="$(whole_number "$1" "$(require_value "$@")")" ;;
        --payer) PAYER="$(require_value "$@")" ;;
        --upgrade-authority) AUTHORITY="$(require_value "$@")" ;;
        --program-keypair) PROGRAM_KEYPAIR="$(require_value "$@")" ;;
        *) PARSED_COUNT=1 && parse_switch "$1" ;;
    esac
}

parse_switch() {
    case "$1" in
        --dry-run) DRY_RUN=1 ;;
        --rehearsal) REHEARSAL=1 ;;
        --close-buffers) CLOSE_BUFFERS=1 ;;
        -h | --help) usage && exit 0 ;;
        *) die "unknown argument '$1', expected --dry-run, --rehearsal, --close-buffers, --url, --max-spend-lamports, --priority-fee, --payer, --upgrade-authority or --program-keypair" ;;
    esac
}

parse_args() {
    while [ $# -gt 0 ]; do
        parse_one "$@"
        shift "$PARSED_COUNT"
    done
}

check_options() {
    [ -n "$URL" ] || die "no RPC given, expected --url <mainnet rpc> or SOLANA_RPC_URL"
    [ "$REHEARSAL" -eq 1 ] && return 0
    [ "$PAYER:$AUTHORITY:$PROGRAM_KEYPAIR" = "$PAYER_KEY:$UPGRADE_AUTHORITY_KEY:$PROGRAM_KEY" ] ||
        die "--payer, --upgrade-authority and --program-keypair are for --rehearsal only, expected the keys in .keys/"
    is_local_url "$URL" && die "'$(shown_url)' is a local cluster, expected a mainnet RPC; add --rehearsal to target it"
    [ "$CLOSE_BUFFERS" -eq 1 ] || [ -n "$MAX_SPEND_LAMPORTS" ] ||
        die "--max-spend-lamports is required on mainnet, expected the most this run may spend"
}

check_cluster() {
    local genesis
    genesis="$(sol_read genesis-hash 2>/dev/null)" || die "cannot read the genesis hash from '$(shown_url)'"
    echo "cluster:  $(shown_url) (genesis $genesis)"
    if [ "$REHEARSAL" -eq 1 ]; then
        check_rehearsal_cluster && echo "          REHEARSAL: local surfpool fork, throwaway keys" && return 0
    fi
    [ "$genesis" = "$MAINNET_GENESIS" ] || die "genesis hash '$genesis' at '$(shown_url)', expected mainnet's $MAINNET_GENESIS"
}

# Example: `key_address "$PAYER" payer`.
key_address() {
    [ -f "$1" ] || die "$2 keypair '$1' not found, expected a solana-keygen JSON file"
    solana-keygen pubkey "$1"
}

# The payer, the upgrade authority (a separate key that signs deploys and upgrades and owns
# the upload buffer), and on mainnet the addresses they must hold.
check_keys() {
    PAYER_ADDRESS="$(key_address "$PAYER" payer)"
    AUTHORITY_ADDRESS="$(key_address "$AUTHORITY" "upgrade authority")"
    [ "$PAYER_ADDRESS" != "$AUTHORITY_ADDRESS" ] || die "payer and upgrade authority are both $PAYER_ADDRESS, expected two separate keys"
    if [ "$REHEARSAL" -eq 0 ]; then
        check_key_address "$PAYER" "$MAINNET_PAYER" payer
        check_key_address "$AUTHORITY" "$MAINNET_UPGRADE_AUTHORITY" "upgrade authority"
    fi
    echo "payer:    $PAYER_ADDRESS ($PAYER)"
    echo "authority: $AUTHORITY_ADDRESS ($AUTHORITY), signs deploys and upgrades"
}

check_program_key() {
    PROGRAM_ID="$(python3 scripts/program_ids.py declared "$PROGRAM" mainnet)" || die "cannot read the mainnet id of $PROGRAM"
    [ "$REHEARSAL" -eq 1 ] || [ "$PROGRAM_ID" = "$MAINNET_PROGRAM_ID" ] ||
        die "programs/$PROGRAM/src/lib.rs declares $PROGRAM_ID for mainnet, expected $MAINNET_PROGRAM_ID"
    check_key_address "$PROGRAM_KEYPAIR" "$PROGRAM_ID" program
    echo "id:       $PROGRAM_ID (mainnet declare_id! in programs/$PROGRAM/src/lib.rs, $PROGRAM_KEYPAIR)"
}

# Mainnet only: the binary must come from a commit, so that anyone can rebuild and compare.
check_sources() {
    local changes
    [ "$REHEARSAL" -eq 1 ] && return 0
    # shellcheck disable=SC2086  # BUILD_INPUTS is a list of paths without spaces
    changes="$(git status --porcelain -- $BUILD_INPUTS)" || die "cannot read git status, expected a checkout of the repository"
    [ -z "$changes" ] || die "uncommitted changes in the build inputs: $changes; expected a clean checkout"
    echo "source:   commit $(git rev-parse HEAD)"
}

build_mainnet() {
    local log
    log="$(mktemp)"
    echo "build:    cargo build-sbf --features mainnet --arch $SBPF_ARCH -> $MAINNET_BUILD_DIR/"
    build_mainnet_feeds >"$log" 2>&1 || die "the mainnet build of $PROGRAM failed, log in $log"
    rm -f "$log"
}

check_dependencies() {
    sol_read program show "$PYTH_RECEIVER" >/dev/null 2>&1 || die "program $PYTH_RECEIVER not found at '$(shown_url)', expected the Pyth receiver deployed"
    echo "depends:  Pyth receiver $PYTH_RECEIVER is deployed here"
}

plan_program() {
    local so="$MAINNET_BUILD_DIR/$PROGRAM.so" bytes action
    bytes="$(wc -c <"$so" | tr -d ' ')"
    action="$(program_action "$PROGRAM_ID")"
    ESTIMATE_LAMPORTS="$(program_estimate "$bytes" "$WRITE_CHUNK_BYTES")"
    echo "program:  $PROGRAM $PROGRAM_ID: $action, $bytes bytes, sha256 $(sha256_of <"$so")"
    echo "estimate: $ESTIMATE_LAMPORTS lamports: rent of the program and its data, plus about $(((bytes + WRITE_CHUNK_BYTES - 1) / WRITE_CHUNK_BYTES + FIXED_TRANSACTIONS)) transactions at $(transaction_lamports) lamports each (priority fee $COMPUTE_UNIT_PRICE µL/CU)"
}

check_budget() {
    local balance
    if [ -n "$MAX_SPEND_LAMPORTS" ]; then
        [ "$ESTIMATE_LAMPORTS" -le "$MAX_SPEND_LAMPORTS" ] || die "estimate $ESTIMATE_LAMPORTS lamports is above --max-spend-lamports $MAX_SPEND_LAMPORTS, expected at most the ceiling"
        echo "ceiling:  $MAX_SPEND_LAMPORTS lamports (estimate within it)"
    fi
    balance="$(payer_balance)" || die "cannot read the balance of $PAYER_ADDRESS at '$(shown_url)'"
    echo "balance:  $balance lamports"
    [ "$balance" -ge "$ESTIMATE_LAMPORTS" ] || die "payer $PAYER_ADDRESS holds $balance lamports, expected at least $ESTIMATE_LAMPORTS"
}

# Lamports the payer has spent since START_BALANCE was read.
spent_lamports() {
    local balance
    balance="$(payer_balance)" || return 1
    echo $((START_BALANCE - balance))
}

# Fails when the payer has spent more than the ceiling (no ceiling: never).
within_ceiling() {
    local spent
    [ -n "$MAX_SPEND_LAMPORTS" ] || return 0
    spent="$(spent_lamports)" || return 0
    [ "$spent" -le "$MAX_SPEND_LAMPORTS" ] && return 0
    echo "spent:    $spent lamports, above --max-spend-lamports $MAX_SPEND_LAMPORTS" >&2
    return 1
}

# deploy_once in the background, stopped when the payer's spending passes the ceiling.
# Example: `deploy_program deploy_watched "$so" "$PROGRAM_KEYPAIR" "$BUFFER_KEY"`.
deploy_watched() {
    local pid
    # shellcheck disable=SC2046  # deploy_flags is a list of flags without spaces inside
    (exec solana -C "$CLI_CONFIG" --url "$URL" --keypair "$PAYER" program deploy "$1" $(deploy_flags "$2" "$3")) > >(redact_url) 2>&1 &
    pid=$!
    while kill -0 "$pid" 2>/dev/null; do
        sleep "$SPEND_POLL_SECS"
        within_ceiling && continue
        kill "$pid" 2>/dev/null
        die "stopped the upload: the payer spent more than --max-spend-lamports $MAX_SPEND_LAMPORTS; rerun --close-buffers to get the buffer rent back"
    done
    wait "$pid"
}

run_checks() {
    check_options
    check_tools
    check_cluster
    check_keys
    check_program_key
    check_sources
    build_mainnet
    check_release_binary "$MAINNET_BUILD_DIR/$PROGRAM.so" "$PROGRAM" mainnet
    check_dependencies
    plan_program
    check_budget
}

deploy() {
    local so="$MAINNET_BUILD_DIR/$PROGRAM.so"
    START_BALANCE="$(payer_balance)" || die "cannot read the balance of $PAYER_ADDRESS at '$(shown_url)'"
    deploy_program deploy_watched "$so" "$PROGRAM_KEYPAIR" "$BUFFER_KEY"
    within_ceiling || die "the deploy spent more than --max-spend-lamports $MAX_SPEND_LAMPORTS"
    verify_program "$so" "$PROGRAM_ID"
    echo "spent:    $(spent_lamports) lamports (estimate $ESTIMATE_LAMPORTS); balance $(payer_balance) lamports"
}

main() {
    parse_args "$@"
    if [ "$CLOSE_BUFFERS" -eq 1 ]; then
        check_options && check_tools && check_cluster && check_keys && close_buffer "$BUFFER_KEY"
        return 0
    fi
    run_checks
    echo "run:      $(deploy_command "$MAINNET_BUILD_DIR/$PROGRAM.so" "$PROGRAM_KEYPAIR" "$BUFFER_KEY")"
    [ "$DRY_RUN" -eq 1 ] && echo "dry run:  every check passed; nothing was sent" && return 0
    deploy
}

# scripts/test_deploy.py sources this file to test one function at a time.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
