# shellcheck shell=bash disable=SC2034,SC2153  # sourced: the deploy scripts set and read these
# What scripts/deploy-devnet.sh and scripts/deploy-mainnet.sh share: RPC access that never
# prints a full URL, key and binary checks, the cost estimate, a resumable upload with
# retries, buffer clean-up and the post-deploy hash check.
#
# The caller sets, before using these: DEPLOY_NAME (message prefix), CLI_CONFIG, URL,
# PAYER (keypair path), PAYER_ADDRESS, AUTHORITY (keypair path that signs deploys and
# upgrades), AUTHORITY_ADDRESS and COMPUTE_UNIT_PRICE (micro-lamports per compute unit).
# Every solana call passes -C, --url and --keypair: ~/.config/solana is never read.

# Each run resumes the same buffer, so a retry only sends the writes that did not land.
readonly DEPLOY_ATTEMPTS=5
readonly READ_ATTEMPTS=4
# Seconds between read attempts (tests shorten it).
readonly READ_RETRY_SECS="${DEPLOY_READ_RETRY_SECS:-3}"
readonly MAX_SIGN_ATTEMPTS=50
# Upgradeable loader (v3) sizes: program account, and the header before the program bytes.
readonly PROGRAM_ACCOUNT_BYTES=36
readonly PROGRAMDATA_HEADER_BYTES=45
readonly SIGNATURE_FEE_LAMPORTS=5000
# Create buffer and deploy, besides the writes; each takes the payer's and the authority's
# signature when they are different keys.
readonly FIXED_TRANSACTIONS=2
# The priority fee is charged on the compute unit limit, at most 200,000 units per
# instruction when the CLI does not lower it: the estimate assumes that ceiling.
readonly COMPUTE_UNIT_LIMIT_CEILING=200000
# Probe that only a local surfpool fork answers (public RPCs say "Method not found").
readonly SURFNET_PROBE='{"jsonrpc":"2.0","id":1,"method":"surfnet_getSurfnetInfo","params":[]}'

die() {
    printf '%s: %s\n' "$DEPLOY_NAME" "$*" >&2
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
        [ "$attempt" -lt "$READ_ATTEMPTS" ] && sleep "$READ_RETRY_SECS"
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

# Example: `whole_number --max-spend-lamports 900000000`.
whole_number() {
    case "$2" in
        '' | *[!0-9]*) die "$1 got '$2', expected a whole number" ;;
    esac
    printf '%s\n' "$2"
}

is_local_url() {
    case "$1" in
        http://127.0.0.1:* | http://localhost:*) return 0 ;;
        *) return 1 ;;
    esac
}

# A rehearsal targets a local surfpool fork and nothing else: a local URL could still be a
# tunnel to a public RPC, which would not answer surfpool's own method.
check_rehearsal_cluster() {
    is_local_url "$URL" || die "--rehearsal needs a local RPC, got '$(shown_url)', expected http://127.0.0.1:<port>"
    curl -s -m 10 -H 'Content-Type: application/json' -d "$SURFNET_PROBE" "$URL" | grep -q '"result"' ||
        die "'$(shown_url)' does not answer surfnet_getSurfnetInfo, expected a local surfpool fork for --rehearsal"
}

check_tools() {
    local tool
    use_pinned_toolchain
    echo "tools:    solana $(solana --version | cut -d' ' -f2), anchor-cli $ANCHOR_VERSION, SBPF $SBPF_ARCH"
    for tool in solana solana-keygen shasum od python3 curl; do
        command -v "$tool" >/dev/null || die "missing tool '$tool', expected it on PATH"
    done
}

# Example: `check_key_address .keys/mainnet-payer.json "$EXPECTED" "payer"`.
check_key_address() {
    local actual
    [ -f "$1" ] || die "$3 keypair '$1' not found, expected a solana-keygen JSON file"
    actual="$(solana-keygen pubkey "$1")"
    [ "$actual" = "$2" ] || die "$3 keypair '$1' holds $actual, expected $2"
}

# The ELF header's e_flags holds the SBPF version (3 for v3), and the binary must carry
# its cluster's program id and no other (scripts/program_ids.py).
# Example: `check_release_binary target/mainnet/mintbeam_feeds.so mintbeam_feeds mainnet`.
check_release_binary() {
    local so="$1" flags expected="${SBPF_ARCH#v}" ids
    [ -f "$so" ] || die "'$so' missing after the build, expected the release binary"
    flags="$(od -An -t u4 -j 48 -N 4 "$so" | tr -d ' ')"
    [ "$flags" = "$expected" ] || die "'$so' has ELF e_flags '$flags', expected $expected (SBPF $SBPF_ARCH, scripts/toolchain.sh)"
    ids="$(python3 scripts/program_ids.py check-elf "$so" "$2" "$3" 2>&1)" ||
        die "'$so' is not a $3 build of $2: $ids"
    echo "binary:   $so $ids"
}

# deploy, or upgrade when the program exists under our authority; refuses any other.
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

# Lamports of one transaction: signature fees plus the priority fee at the unit ceiling.
transaction_lamports() {
    local signatures=1
    [ "$AUTHORITY_ADDRESS" = "$PAYER_ADDRESS" ] || signatures=2
    echo $((signatures * SIGNATURE_FEE_LAMPORTS + (COMPUTE_UNIT_PRICE * COMPUTE_UNIT_LIMIT_CEILING + 999999) / 1000000))
}

# Rent of the program and its data, plus every transaction of a fresh upload of `bytes`
# in chunks of `chunk` bytes. Example: `program_estimate 307256 800`.
program_estimate() {
    local bytes="$1" chunk="$2" data_rent account_rent writes
    data_rent="$(rent_lamports $((bytes + PROGRAMDATA_HEADER_BYTES)))"
    account_rent="$(rent_lamports "$PROGRAM_ACCOUNT_BYTES")"
    writes=$(((bytes + chunk - 1) / chunk))
    echo $((data_rent + account_rent + (writes + FIXED_TRANSACTIONS) * $(transaction_lamports)))
}

sha256_of() {
    shasum -a 256 | cut -d' ' -f1
}

payer_balance() {
    sol_read balance --lamports "$PAYER_ADDRESS" 2>/dev/null | sed 's/ lamports$//'
}

# The buffer keypair of one upload, created once and kept until its deploy succeeds, so
# that an interrupted upload resumes into the same buffer (and no recovery phrase prints).
ensure_buffer_key() {
    [ -f "$1" ] && return 0
    mkdir -p "$(dirname "$1")"
    (umask 077 && solana-keygen new --no-bip39-passphrase --silent --force -o "$1" >/dev/null)
}

# Example: `deploy_flags .keys/mintbeam_feeds-keypair.json .keys/mintbeam_feeds-buffer.json`.
deploy_flags() {
    echo "--program-id $1 --buffer $2 --upgrade-authority $AUTHORITY" \
        "--use-rpc --max-sign-attempts $MAX_SIGN_ATTEMPTS --with-compute-unit-price $COMPUTE_UNIT_PRICE"
}

# The command line as printed: the URL reduced to scheme and host, keys by path only.
deploy_command() {
    echo "solana -C $CLI_CONFIG --url $(shown_url) --keypair $PAYER program deploy $1 $(deploy_flags "$2" "$3")"
}

# Example: `deploy_once target/deploy/mintbeam_feeds.so "$program_key" "$buffer_key"`.
deploy_once() {
    # shellcheck disable=SC2046  # deploy_flags is a list of flags without spaces inside
    sol program deploy "$1" $(deploy_flags "$2" "$3") 2>&1 | redact_url
}

# Retry into the same buffer with `runner` (deploy_once, or a watched variant); the deploy
# consumes the buffer, so its key goes after success.
# Example: `deploy_program deploy_once "$so" "$program_key" "$buffer_key"`.
deploy_program() {
    local runner="$1" so="$2" attempt
    ensure_buffer_key "$4"
    for attempt in $(seq 1 "$DEPLOY_ATTEMPTS"); do
        echo "deploy:   $so attempt $attempt of $DEPLOY_ATTEMPTS (resumes buffer $(solana-keygen pubkey "$4"))"
        "$runner" "$so" "$3" "$4" && rm -f "$4" && return 0
    done
    die "$so not deployed after $DEPLOY_ATTEMPTS attempts; rerun to resume, or run --close-buffers to get the buffer rent back"
}

# Close the buffer an interrupted upload left behind; its rent goes back to the payer.
close_buffer() {
    local address
    [ -f "$1" ] || return 0
    address="$(solana-keygen pubkey "$1")"
    if sol_read account "$address" >/dev/null 2>&1; then
        # The loader makes a buffer's authority the program's upgrade authority.
        sol program close "$address" --authority "$AUTHORITY" --recipient "$PAYER_ADDRESS" --bypass-warning 2>&1 | redact_url
    fi
    rm -f "$1"
    echo "closed:   buffer $address"
}

# The upgrade authority the cluster records for `id`. Example: `program_authority "$id"`.
program_authority() {
    sol_read program show "$1" 2>/dev/null | sed -n 's/^Authority: //p'
}

# Compare the on-chain program bytes with the local build; print its authority.
# Example: `verify_program target/mainnet/mintbeam_feeds.so "$id"`.
verify_program() {
    local so="$1" id="$2" bytes dump_dir local_hash remote_hash
    bytes="$(wc -c <"$so" | tr -d ' ')"
    dump_dir="$(mktemp -d)"
    sol_read program dump "$id" "$dump_dir/program.so" 2>&1 >/dev/null | redact_url >&2
    local_hash="$(sha256_of <"$so")"
    remote_hash="$(head -c "$bytes" "$dump_dir/program.so" | sha256_of)"
    rm -rf "$dump_dir"
    [ "$remote_hash" = "$local_hash" ] || die "$id hashes to $remote_hash, expected $local_hash (the local build $so)"
    echo "verified: $id matches the local build ($local_hash), upgrade authority $(program_authority "$id")"
}
