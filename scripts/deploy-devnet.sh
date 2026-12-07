#!/usr/bin/env bash
# Deploys exactly `mintbeam_feeds` and `mintbeam_predict` to devnet, with the deployer key
# as payer and upgrade authority. Prints the plan before sending anything.
#
# Refuses to run when:
#   - the RPC's genesis hash is not devnet's (a local URL needs --rehearsal instead,
#     because a local fork such as surfpool reports its datasource's genesis hash);
#   - a program keypair in .keys/ does not match the `declare_id!` in the code;
#   - a pinned tool is missing (versions in scripts/toolchain.sh, put first on PATH here);
#   - a release binary is not the SBPF version pinned there (devnet refuses v0-v2 deploys);
#   - a program the code calls (pm-AMM, Metaplex, Pyth receiver, Wormhole) is missing;
#   - a program id is already taken by another upgrade authority;
#   - the payer holds less than the estimate (rent of both programs plus write fees).
#
# Keys, all git-ignored in .keys/ (mode 600): devnet-deployer.json (payer and upgrade
# authority), mintbeam_feeds-keypair.json and mintbeam_predict-keypair.json (the program
# ids, copied from target/deploy/ so that a clean build cannot lose them).
# The user's ~/.config/solana is never read: every call passes -C, --url and --keypair.
#
# Usage: scripts/deploy-devnet.sh [--dry-run] [--url <devnet rpc>]
#        scripts/deploy-devnet.sh --rehearsal --url http://127.0.0.1:<port> --payer <key>
#   --dry-run    build and run every check, print the plan, send nothing.
#   --rehearsal  target a local cluster (surfpool) with a throwaway payer.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/toolchain.sh
. scripts/toolchain.sh

readonly DEVNET_GENESIS="EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
readonly CLI_CONFIG="scripts/solana-devnet.yml"
readonly DEPLOYER_KEY=".keys/devnet-deployer.json"
readonly PROGRAMS="mintbeam_feeds mintbeam_predict"
# pm-AMM, Metaplex Token Metadata, Pyth receiver, the Wormhole receiver it names.
readonly DEPENDENCIES="GV1FMGHRYBjQLaghE5fnGuYCuCcpdt3GD5xEX3TwN16y
metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s
rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ
HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ"
# Upgradeable loader (v3) sizes: program account, and the header before the program bytes.
readonly PROGRAM_ACCOUNT_BYTES=36
readonly PROGRAMDATA_HEADER_BYTES=45
# Program bytes per write transaction. In the surfpool rehearsal (2026-12-07) the CLI sent
# 565 writes for the 570,800 bytes of both programs (about 1,010 each); a lower figure keeps
# the fee estimate on the safe side.
readonly WRITE_CHUNK_BYTES=900
# Create buffer (2 signatures) and deploy (2 signatures), besides the writes.
readonly FIXED_SIGNATURES=4
readonly SIGNATURE_FEE_LAMPORTS=5000

DRY_RUN=0
REHEARSAL=0
URL="https://api.devnet.solana.com"
PAYER="$DEPLOYER_KEY"
PAYER_ADDRESS=""
ESTIMATE_LAMPORTS=0
PARSED_COUNT=1

die() {
    printf 'deploy-devnet: %s\n' "$*" >&2
    exit 1
}

sol() {
    solana -C "$CLI_CONFIG" --url "$URL" --keypair "$PAYER" "$@"
}

usage() {
    sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
}

require_value() {
    [ $# -ge 2 ] || die "$1 needs a value, expected '$1 <value>'"
    printf '%s\n' "$2"
}

parse_one() {
    PARSED_COUNT=1
    case "$1" in
        --dry-run) DRY_RUN=1 ;;
        --rehearsal) REHEARSAL=1 ;;
        --url) URL="$(require_value "$@")" && PARSED_COUNT=2 ;;
        --payer) PAYER="$(require_value "$@")" && PARSED_COUNT=2 ;;
        -h | --help) usage && exit 0 ;;
        *) die "unknown argument '$1', expected --dry-run, --rehearsal, --url <rpc> or --payer <keypair>" ;;
    esac
}

parse_args() {
    while [ $# -gt 0 ]; do
        parse_one "$@"
        shift "$PARSED_COUNT"
    done
}

is_local_url() {
    case "$1" in
        http://127.0.0.1:* | http://localhost:*) return 0 ;;
        *) return 1 ;;
    esac
}

check_options() {
    if [ "$REHEARSAL" -eq 1 ]; then
        is_local_url "$URL" || die "--rehearsal needs a local RPC, got '$URL', expected http://127.0.0.1:<port>"
        return 0
    fi
    [ "$PAYER" = "$DEPLOYER_KEY" ] || die "--payer '$PAYER' is for --rehearsal only, expected devnet to be paid by $DEPLOYER_KEY"
    if is_local_url "$URL"; then
        die "'$URL' is a local cluster, expected a devnet RPC; add --rehearsal to target it"
    fi
}

check_tools() {
    local tool
    use_pinned_toolchain
    echo "tools:    solana $(solana --version | cut -d' ' -f2), anchor-cli $ANCHOR_VERSION, SBPF $SBPF_ARCH"
    for tool in solana solana-keygen shasum od; do
        command -v "$tool" >/dev/null || die "missing tool '$tool', expected it on PATH"
    done
}

check_cluster() {
    local genesis
    genesis="$(sol genesis-hash)" || die "cannot read the genesis hash from '$URL'"
    echo "cluster:  $URL (genesis $genesis)"
    [ "$REHEARSAL" -eq 1 ] && echo "          REHEARSAL: local cluster, devnet guard skipped" && return 0
    [ "$genesis" = "$DEVNET_GENESIS" ] || die "genesis hash '$genesis' at '$URL', expected devnet's $DEVNET_GENESIS"
}

check_payer() {
    [ -f "$PAYER" ] || die "payer keypair '$PAYER' not found, expected a solana-keygen JSON file"
    PAYER_ADDRESS="$(solana-keygen pubkey "$PAYER")"
    echo "payer:    $PAYER_ADDRESS ($PAYER), also the upgrade authority"
}

declared_id() {
    sed -n 's/^declare_id!("\([1-9A-HJ-NP-Za-km-z]*\)");$/\1/p' "programs/$1/src/lib.rs"
}

check_program_key() {
    local keypair=".keys/$1-keypair.json" expected actual
    [ -f "$keypair" ] || die "program keypair '$keypair' not found, expected a copy of target/deploy/$1-keypair.json"
    expected="$(declared_id "$1")"
    actual="$(solana-keygen pubkey "$keypair")"
    [ "$actual" = "$expected" ] || die "'$keypair' holds $actual, expected $expected (declare_id! in programs/$1/src/lib.rs)"
}

build_release() {
    local log
    log="$(mktemp)"
    echo "build:    anchor build --arch $SBPF_ARCH (release: no test features)"
    "$ANCHOR" build --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" >"$log" 2>&1 || die "anchor build --arch $SBPF_ARCH failed (exit $?), log in $log"
    rm -f "$log"
}

# The ELF header's e_flags holds the SBPF version: 1 for v1, 3 for v3.
check_binary() {
    local so="target/deploy/$1.so" flags expected="${SBPF_ARCH#v}"
    [ -f "$so" ] || die "'$so' missing after anchor build, expected the release binary"
    flags="$(od -An -t u4 -j 48 -N 4 "$so" | tr -d ' ')"
    [ "$flags" = "$expected" ] || die "'$so' has ELF e_flags '$flags', expected $expected (SBPF $SBPF_ARCH, scripts/toolchain.sh)"
}

check_dependencies() {
    local id
    for id in $DEPENDENCIES; do
        sol program show "$id" >/dev/null 2>&1 || die "program $id not found at '$URL', expected it deployed (the code calls it)"
    done
    echo "depends:  pm-AMM, Metaplex, Pyth receiver and Wormhole receiver are deployed here"
}

program_action() {
    local id="$1" shown authority
    if ! shown="$(sol program show "$id" 2>&1)"; then
        case "$shown" in *"Unable to find the account"*) echo "deploy" && return 0 ;; esac
        die "cannot read program $id at '$URL': $shown"
    fi
    authority="$(printf '%s\n' "$shown" | sed -n 's/^Authority: //p')"
    [ "$authority" = "$PAYER_ADDRESS" ] || die "program $id exists with upgrade authority '$authority', expected $PAYER_ADDRESS"
    echo "upgrade"
}

rent_lamports() {
    sol rent "$1" --lamports | sed -n 's/^Rent-exempt minimum: \([0-9]*\) lamports$/\1/p'
}

program_estimate() {
    local bytes="$1" data_rent account_rent writes
    data_rent="$(rent_lamports $((bytes + PROGRAMDATA_HEADER_BYTES)))"
    account_rent="$(rent_lamports "$PROGRAM_ACCOUNT_BYTES")"
    writes=$(((bytes + WRITE_CHUNK_BYTES - 1) / WRITE_CHUNK_BYTES))
    echo $((data_rent + account_rent + (writes + FIXED_SIGNATURES) * SIGNATURE_FEE_LAMPORTS))
}

sha256_of() {
    shasum -a 256 | cut -d' ' -f1
}

plan_program() {
    local name="$1" so="target/deploy/$1.so" id bytes action estimate
    id="$(declared_id "$name")"
    bytes="$(wc -c <"$so" | tr -d ' ')"
    action="$(program_action "$id")"
    estimate="$(program_estimate "$bytes")"
    ESTIMATE_LAMPORTS=$((ESTIMATE_LAMPORTS + estimate))
    echo "program:  $name $id: $action, $bytes bytes, sha256 $(sha256_of <"$so"), needs $estimate lamports"
}

check_balance() {
    local balance
    balance="$(sol balance --lamports "$PAYER_ADDRESS" | sed 's/ lamports$//')"
    echo "balance:  $balance lamports; estimate $ESTIMATE_LAMPORTS lamports (rent of both programs + write fees)"
    [ "$balance" -ge "$ESTIMATE_LAMPORTS" ] || die "payer $PAYER_ADDRESS holds $balance lamports, expected at least $ESTIMATE_LAMPORTS; top it up (faucet.solana.com, devnet)"
}

deploy_command() {
    echo "solana -C $CLI_CONFIG --url $URL --keypair $PAYER program deploy target/deploy/$1.so" \
        "--program-id .keys/$1-keypair.json --upgrade-authority $PAYER --use-rpc"
}

print_commands() {
    local name
    for name in $PROGRAMS; do
        echo "run:      $(deploy_command "$name")"
    done
}

deploy_program() {
    sol program deploy "target/deploy/$1.so" --program-id ".keys/$1-keypair.json" \
        --upgrade-authority "$PAYER" --use-rpc
}

verify_program() {
    local name="$1" so="target/deploy/$1.so" id bytes dump_dir local_hash remote_hash
    id="$(declared_id "$name")"
    bytes="$(wc -c <"$so" | tr -d ' ')"
    dump_dir="$(mktemp -d)"
    sol program dump "$id" "$dump_dir/$name.so" >/dev/null
    local_hash="$(sha256_of <"$so")"
    remote_hash="$(head -c "$bytes" "$dump_dir/$name.so" | sha256_of)"
    rm -rf "$dump_dir"
    [ "$remote_hash" = "$local_hash" ] || die "$name at $id hashes to $remote_hash, expected $local_hash (the local build)"
    echo "verified: $name $id matches the local build ($local_hash)"
}

run_checks() {
    local name
    check_options
    check_tools
    check_cluster
    check_payer
    for name in $PROGRAMS; do check_program_key "$name"; done
    build_release
    for name in $PROGRAMS; do check_binary "$name"; done
    check_dependencies
    for name in $PROGRAMS; do plan_program "$name"; done
    check_balance
}

deploy_all() {
    local name
    for name in $PROGRAMS; do
        deploy_program "$name"
        verify_program "$name"
    done
    sol balance --lamports "$PAYER_ADDRESS" | sed 's/^/balance:  after deploy /'
}

main() {
    parse_args "$@"
    run_checks
    print_commands
    [ "$DRY_RUN" -eq 1 ] && echo "dry run:  every check passed; nothing was sent" && return 0
    deploy_all
}

main "$@"
