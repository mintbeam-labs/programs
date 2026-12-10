#!/usr/bin/env bash
# Deploys exactly `mintbeam_feeds` and `mintbeam_predict` to devnet, paid by the deployer
# key. The upgrade authority is a separate key when .keys/devnet-upgrade-authority.json
# exists (the deployer key also runs the keeper, so it may sit on a server), else the
# deployer key itself. Prints the plan before sending anything.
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
cd "$(dirname "$0")/.."
# shellcheck source=scripts/toolchain.sh
. scripts/toolchain.sh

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
# Each run resumes the same buffer, so a retry only sends the writes that did not land.
readonly DEPLOY_ATTEMPTS=5
readonly READ_ATTEMPTS=4
readonly MAX_SIGN_ATTEMPTS=50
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

die() {
    printf 'deploy-devnet: %s\n' "$*" >&2
    exit 1
}

sol() {
    solana -C "$CLI_CONFIG" --url "$URL" --keypair "$PAYER" "$@"
}

# The URL as printed: scheme and host only, since a private RPC URL may carry a key.
shown_url() {
    local rest="${URL#*://}" authority
    authority="${rest%%[/?#]*}"
    echo "${URL%%://*}://${authority##*@}"
}

# Filter CLI output so the full URL never reaches the terminal or a log.
redact_url() {
    local line shown
    shown="$(shown_url)"
    while IFS= read -r line; do printf '%s\n' "${line//"$URL"/$shown}"; done
}

# Read-only calls are retried: on 2026-12-07 the public devnet RPC let a getAccountInfo
# for the pm-AMM time out after 30 s, and the dependency check called it missing.
sol_read() {
    local attempt
    for attempt in $(seq 1 "$READ_ATTEMPTS"); do
        sol "$@" && return 0
        [ "$attempt" -lt "$READ_ATTEMPTS" ] && sleep 3
    done
    return 1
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

is_local_url() {
    case "$1" in
        http://127.0.0.1:* | http://localhost:*) return 0 ;;
        *) return 1 ;;
    esac
}

check_options() {
    if [ "$REHEARSAL" -eq 1 ]; then
        is_local_url "$URL" || die "--rehearsal needs a local RPC, got '$(shown_url)', expected http://127.0.0.1:<port>"
        return 0
    fi
    [ "$PAYER" = "$DEPLOYER_KEY" ] || die "--payer '$PAYER' is for --rehearsal only, expected devnet to be paid by $DEPLOYER_KEY"
    if is_local_url "$URL"; then
        die "'$(shown_url)' is a local cluster, expected a devnet RPC; add --rehearsal to target it"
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
    genesis="$(sol_read genesis-hash 2>/dev/null)" || die "cannot read the genesis hash from '$(shown_url)'"
    echo "cluster:  $(shown_url) (genesis $genesis)"
    [ "$REHEARSAL" -eq 1 ] && echo "          REHEARSAL: local cluster, devnet guard skipped" && return 0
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
    # A mainnet build (`--features mainnet`) must never reach devnet.
    python3 scripts/program_ids.py check-elf "$so" "$1" devnet >/dev/null || die "'$so' does not carry only its devnet id"
}

check_dependencies() {
    local id
    for id in $DEPENDENCIES; do
        sol_read program show "$id" >/dev/null 2>&1 || die "program $id not found at '$(shown_url)', expected it deployed (the code calls it)"
    done
    echo "depends:  pm-AMM, Metaplex, Pyth receiver and Wormhole receiver are deployed here"
}

program_action() {
    local id="$1" shown authority
    if ! shown="$(sol_read program show "$id" 2>&1 | redact_url)"; then
        case "$shown" in *"Unable to find the account"*) echo "deploy" && return 0 ;; esac
        die "cannot read program $id at '$(shown_url)': $shown"
    fi
    authority="$(printf '%s\n' "$shown" | sed -n 's/^Authority: //p')"
    [ "$authority" = "$AUTHORITY_ADDRESS" ] || die "program $id exists with upgrade authority '$authority', expected $AUTHORITY_ADDRESS ($AUTHORITY)"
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
    balance="$(sol_read balance --lamports "$PAYER_ADDRESS" 2>/dev/null | sed 's/ lamports$//')" ||
        die "cannot read the balance of $PAYER_ADDRESS at '$(shown_url)'"
    echo "balance:  $balance lamports; estimate $ESTIMATE_LAMPORTS lamports (rent of both programs + write fees)"
    [ "$balance" -ge "$ESTIMATE_LAMPORTS" ] || die "payer $PAYER_ADDRESS holds $balance lamports, expected at least $ESTIMATE_LAMPORTS; top it up (faucet.solana.com, devnet)"
}

buffer_key() {
    echo ".keys/$1-buffer.json"
}

# The buffer keypair of one program, created once and kept until its deploy succeeds.
ensure_buffer_key() {
    local key
    key="$(buffer_key "$1")"
    [ -f "$key" ] && return 0
    (umask 077 && solana-keygen new --no-bip39-passphrase --silent --force -o "$key" >/dev/null)
}

deploy_flags() {
    echo "--program-id .keys/$1-keypair.json --buffer $(buffer_key "$1") --upgrade-authority $AUTHORITY" \
        "--use-rpc --max-sign-attempts $MAX_SIGN_ATTEMPTS --with-compute-unit-price $COMPUTE_UNIT_PRICE"
}

deploy_command() {
    echo "solana -C $CLI_CONFIG --url $(shown_url) --keypair $PAYER program deploy target/deploy/$1.so $(deploy_flags "$1")"
}

print_commands() {
    local name
    for name in $PROGRAMS; do
        echo "run:      $(deploy_command "$name")"
    done
}

deploy_once() {
    # shellcheck disable=SC2046  # deploy_flags is a list of flags without spaces inside
    sol program deploy "target/deploy/$1.so" $(deploy_flags "$1") 2>&1 | redact_url
}

# Retry into the same buffer; the deploy consumes the buffer, so its key goes after success.
deploy_program() {
    local attempt
    ensure_buffer_key "$1"
    for attempt in $(seq 1 "$DEPLOY_ATTEMPTS"); do
        echo "deploy:   $1 attempt $attempt of $DEPLOY_ATTEMPTS (resumes buffer $(solana-keygen pubkey "$(buffer_key "$1")"))"
        deploy_once "$1" && rm -f "$(buffer_key "$1")" && return 0
    done
    die "$1 not deployed after $DEPLOY_ATTEMPTS attempts; rerun to resume, or run --close-buffers to get the buffer rent back"
}

# Close every buffer an interrupted upload left behind; rent goes back to the payer.
close_buffers() {
    local name key address
    for name in $PROGRAMS; do
        key="$(buffer_key "$name")"
        [ -f "$key" ] || continue
        address="$(solana-keygen pubkey "$key")"
        if sol_read account "$address" >/dev/null 2>&1; then
            # The loader makes a buffer's authority the program's upgrade authority.
            sol program close "$address" --authority "$AUTHORITY" --recipient "$PAYER_ADDRESS" --bypass-warning 2>&1 | redact_url
        fi
        rm -f "$key"
        echo "closed:   buffer $address of $name"
    done
}

verify_program() {
    local name="$1" so="target/deploy/$1.so" id bytes dump_dir local_hash remote_hash
    id="$(declared_id "$name")"
    bytes="$(wc -c <"$so" | tr -d ' ')"
    dump_dir="$(mktemp -d)"
    sol_read program dump "$id" "$dump_dir/$name.so" 2>&1 >/dev/null | redact_url >&2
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
    sol_read balance --lamports "$PAYER_ADDRESS" 2>/dev/null | sed 's/^/balance:  after deploy /'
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

main "$@"
