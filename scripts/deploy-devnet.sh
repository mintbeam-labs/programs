#!/usr/bin/env bash
# Deploys exactly `mintbeam_feeds` and `mintbeam_predict` to devnet, paid by the deployer
# key. The upgrade authority is a separate key when .keys/devnet-upgrade-authority.json
# exists (the deployer key also runs the keeper, so it may sit on a server), else the
# deployer key itself. Prints the plan before sending anything.
#
# Refuses to run when:
#   - the RPC's genesis hash is not devnet's (a local URL needs --rehearsal instead,
#     because a local fork such as surfpool reports its datasource's genesis hash, and
#     --rehearsal only accepts a local URL that answers as a surfpool fork);
#   - a program keypair in .keys/ does not match the devnet `declare_id!` in the code;
#   - a pinned tool is missing (versions in scripts/toolchain.sh, put first on PATH here);
#   - a release binary is not the SBPF version pinned there (devnet refuses v0-v2 deploys),
#     or does not carry its devnet program id alone (a mainnet build never goes here);
#   - a program the code calls (pm-AMM, Metaplex, Pyth receiver, Wormhole) is missing;
#   - a program id is already taken by another upgrade authority;
#   - the payer holds less than the estimate (rent of both programs plus write fees).
#
# Keys, all git-ignored in .keys/ (mode 600): devnet-deployer.json (payer),
# devnet-upgrade-authority.json (upgrade authority, optional: without it the payer is the
# authority), mintbeam_feeds-keypair.json and mintbeam_predict-keypair.json (the program
# ids, copied from target/deploy/ so that a clean build cannot lose them), and
# <program>-buffer.json, created here so that an interrupted upload resumes into the same
# buffer instead of starting over (and no recovery phrase is ever printed).
# The user's ~/.config/solana is never read: every call passes -C, --url and --keypair.
#
# A flaky public RPC (devnet, 2026-12-07: "Data writes to account failed: Max retries
# exceeded" with CLI 3.1.10, then HTTP 429 rate limits) is survived by: more sign attempts
# per write, a small priority fee, up to DEPLOY_ATTEMPTS runs that each resume the buffer,
# retried reads, and --close-buffers to give the rent of a leftover buffer back.
#
# Usage: scripts/deploy-devnet.sh [--dry-run] [--url <devnet rpc>]
#        scripts/deploy-devnet.sh --rehearsal --url http://127.0.0.1:<port> --payer <key>
#        scripts/deploy-devnet.sh --close-buffers [--url <devnet rpc>]
#   --dry-run        build and run every check, print the plan, send nothing.
#   --rehearsal      target a local cluster (surfpool) with a throwaway payer.
#   --close-buffers  close the buffers left in .keys/ by an interrupted upload, then exit.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
# shellcheck source=scripts/toolchain.sh
. scripts/toolchain.sh
# shellcheck source=scripts/deploy_lib.sh
. scripts/deploy_lib.sh

readonly DEPLOY_NAME="deploy-devnet"
readonly DEVNET_GENESIS="EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
readonly CLI_CONFIG="scripts/solana-devnet.yml"
readonly DEPLOYER_KEY=".keys/devnet-deployer.json"
readonly UPGRADE_AUTHORITY_KEY=".keys/devnet-upgrade-authority.json"
readonly PROGRAMS="mintbeam_feeds mintbeam_predict"
# pm-AMM, Metaplex Token Metadata, Pyth receiver, the Wormhole receiver it names.
readonly DEPENDENCIES="GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y
metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s
rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ
HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ"
# Program bytes per write transaction. In the surfpool rehearsal (2026-12-07) the CLI sent
# 565 writes for the 570,800 bytes of both programs (about 1,010 each); a lower figure keeps
# the fee estimate on the safe side.
readonly WRITE_CHUNK_BYTES=900
# Priority fee in micro-lamports per compute unit: about 1,000 lamports per write.
readonly COMPUTE_UNIT_PRICE=5000

DRY_RUN=0
REHEARSAL=0
CLOSE_BUFFERS=0
URL="https://api.devnet.solana.com"
PAYER="$DEPLOYER_KEY"
PAYER_ADDRESS=""
AUTHORITY=""
AUTHORITY_ADDRESS=""
ESTIMATE_LAMPORTS=0
PARSED_COUNT=1

parse_one() {
    PARSED_COUNT=1
    case "$1" in
        --dry-run) DRY_RUN=1 ;;
        --rehearsal) REHEARSAL=1 ;;
        --url) URL="$(require_value "$@")" && PARSED_COUNT=2 ;;
        --payer) PAYER="$(require_value "$@")" && PARSED_COUNT=2 ;;
        --close-buffers) CLOSE_BUFFERS=1 ;;
        -h | --help) usage && exit 0 ;;
        *) die "unknown argument '$1', expected --dry-run, --rehearsal, --url <rpc>, --payer <keypair> or --close-buffers" ;;
    esac
}

parse_args() {
    while [ $# -gt 0 ]; do
        parse_one "$@"
        shift "$PARSED_COUNT"
    done
}

check_options() {
    [ "$REHEARSAL" -eq 1 ] && return 0
    [ "$PAYER" = "$DEPLOYER_KEY" ] || die "--payer '$PAYER' is for --rehearsal only, expected devnet to be paid by $DEPLOYER_KEY"
    if is_local_url "$URL"; then
        die "'$(shown_url)' is a local cluster, expected a devnet RPC; add --rehearsal to target it"
    fi
}

check_cluster() {
    local genesis
    genesis="$(sol_read genesis-hash 2>/dev/null)" || die "cannot read the genesis hash from '$(shown_url)'"
    echo "cluster:  $(shown_url) (genesis $genesis)"
    if [ "$REHEARSAL" -eq 1 ]; then
        check_rehearsal_cluster && echo "          REHEARSAL: local surfpool fork, devnet guard skipped" && return 0
    fi
    [ "$genesis" = "$DEVNET_GENESIS" ] || die "genesis hash '$genesis' at '$(shown_url)', expected devnet's $DEVNET_GENESIS"
}

check_payer() {
    [ -f "$PAYER" ] || die "payer keypair '$PAYER' not found, expected a solana-keygen JSON file"
    PAYER_ADDRESS="$(solana-keygen pubkey "$PAYER")"
    echo "payer:    $PAYER_ADDRESS ($PAYER)"
    check_authority
}

# The key that signs deploys and upgrades (and owns the upload buffers). A rehearsal's
# throwaway payer is always its own authority.
check_authority() {
    AUTHORITY="$PAYER"
    if [ "$REHEARSAL" -eq 0 ] && [ -f "$UPGRADE_AUTHORITY_KEY" ]; then
        AUTHORITY="$UPGRADE_AUTHORITY_KEY"
    fi
    AUTHORITY_ADDRESS="$(solana-keygen pubkey "$AUTHORITY")"
    echo "authority: $AUTHORITY_ADDRESS ($AUTHORITY), signs deploys and upgrades"
}

# The devnet `declare_id!`: mintbeam_feeds also declares its mainnet id (src/lib.rs).
declared_id() {
    python3 scripts/program_ids.py declared "$1" devnet
}

program_key() {
    echo ".keys/$1-keypair.json"
}

buffer_key() {
    echo ".keys/$1-buffer.json"
}

build_release() {
    local log
    log="$(mktemp)"
    echo "build:    anchor build --arch $SBPF_ARCH (release: no test features)"
    "$ANCHOR" build --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" >"$log" 2>&1 || die "anchor build --arch $SBPF_ARCH failed (exit $?), log in $log"
    rm -f "$log"
}

check_dependencies() {
    local id
    for id in $DEPENDENCIES; do
        sol_read program show "$id" >/dev/null 2>&1 || die "program $id not found at '$(shown_url)', expected it deployed (the code calls it)"
    done
    echo "depends:  pm-AMM, Metaplex, Pyth receiver and Wormhole receiver are deployed here"
}

plan_program() {
    local name="$1" so="target/deploy/$1.so" id bytes action estimate
    id="$(declared_id "$name")"
    bytes="$(wc -c <"$so" | tr -d ' ')"
    action="$(program_action "$id")"
    estimate="$(program_estimate "$bytes" "$WRITE_CHUNK_BYTES")"
    ESTIMATE_LAMPORTS=$((ESTIMATE_LAMPORTS + estimate))
    echo "program:  $name $id: $action, $bytes bytes, sha256 $(sha256_of <"$so"), needs $estimate lamports"
}

check_balance() {
    local balance
    balance="$(payer_balance)" || die "cannot read the balance of $PAYER_ADDRESS at '$(shown_url)'"
    echo "balance:  $balance lamports; estimate $ESTIMATE_LAMPORTS lamports (rent of both programs + write fees)"
    [ "$balance" -ge "$ESTIMATE_LAMPORTS" ] || die "payer $PAYER_ADDRESS holds $balance lamports, expected at least $ESTIMATE_LAMPORTS; top it up (faucet.solana.com, devnet)"
}

print_commands() {
    local name
    for name in $PROGRAMS; do
        echo "run:      $(deploy_command "target/deploy/$name.so" "$(program_key "$name")" "$(buffer_key "$name")")"
    done
}

close_buffers() {
    local name
    for name in $PROGRAMS; do close_buffer "$(buffer_key "$name")"; done
}

run_checks() {
    local name
    check_options
    check_tools
    check_cluster
    check_payer
    for name in $PROGRAMS; do check_key_address "$(program_key "$name")" "$(declared_id "$name")" "program"; done
    build_release
    for name in $PROGRAMS; do check_release_binary "target/deploy/$name.so" "$name" devnet; done
    check_dependencies
    for name in $PROGRAMS; do plan_program "$name"; done
    check_balance
}

deploy_all() {
    local name so
    for name in $PROGRAMS; do
        so="target/deploy/$name.so"
        deploy_program deploy_once "$so" "$(program_key "$name")" "$(buffer_key "$name")"
        verify_program "$so" "$(declared_id "$name")"
    done
    echo "balance:  after deploy $(payer_balance) lamports"
}

main() {
    parse_args "$@"
    if [ "$CLOSE_BUFFERS" -eq 1 ]; then
        check_options && check_tools && check_cluster && check_payer && close_buffers
        return 0
    fi
    run_checks
    print_commands
    [ "$DRY_RUN" -eq 1 ] && echo "dry run:  every check passed; nothing was sent" && return 0
    deploy_all
}

# scripts/test_deploy.py sources this file to test one function at a time.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
