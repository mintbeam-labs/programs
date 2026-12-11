#!/usr/bin/env bash
# Rehearses the whole mainnet path of Feeds on a local surfpool fork, with throwaway keys
# and a throwaway program id standing in for the mainnet one, and prints what each step
# cost. One command, rerunnable on any checkout (the cost figures come from its output):
#
#   scripts/rehearse-mainnet.sh --scratch <folder outside the repository> [--port 28899]
#
# Sends nothing to mainnet or devnet. Reads from mainnet (MAINNET_READ_URL, default the
# public endpoint): one getMultipleAccounts for the accounts below plus the Pyth receiver's
# programdata, then the three Pyth accounts again before each step that reads prices. Reads
# devnet's genesis hash twice, for the wrong-cluster refusals. Never uses port 18899 (a
# shared fork). Keys, the source copy, builds, logs and the fork's mainnet.json stay in the
# scratch folder.
#
# Steps, each printed with its command, its output and the lamports it moved:
#   1. keys (payer = publisher, separate upgrade authority, another authority, a visitor,
#      the stand-in program id); a copy of the source whose mainnet declare_id! is the
#      stand-in (the binary then differs from the real one in the id bytes only); builds;
#   2. `surfpool start --offline`, seeded from mainnet with the Rent sysvar (so rent is
#      mainnet's), the Pyth receiver, the three majors' Pyth accounts and the visitor's pool;
#   3. refusals: wrong genesis, a local fork without --rehearsal, wrong build for the
#      cluster (a devnet build, a mainnet build with `mock-oracle`, the default keeper),
#      estimate above the ceiling;
#   4. deploy (dry run, then real), then refusal: the id held by another authority;
#   5. register-mainnet-majors (dry run, then real), each read compared with the account it
#      went through, on the fork: a refusal passes only as StalePrice from an account past
#      the feed's limit at the fork's clock (a public account may turn stale mid-run);
#   6. register-dex from an unprivileged visitor on a real PumpSwap pool, and read-dex;
#   7. second deploy (an upgrade by the separate authority), second setup (nothing to do);
#   8. publish-mainnet-prices from a separate hot key: refusals (the publisher's or the
#      upgrade authority's key, --hermes-url outside a rehearsal, the default build), a
#      ceiling below one publication (nothing sent), then two publications of the saved
#      signed updates (tests/fixtures/pyth) served by scripts/fake_hermes.py, the BTC/USD
#      and ETH/USD accounts first aged to before them (the fork's clock cannot go back),
#      each account checked to hold exactly the posted message; then the visitor sends
#      lamports to both of the hot key's encoded VAA addresses, as anybody can, and a third
#      publication must still land, taking both over (its rent move is minus what was sent);
#      then setup again with each read compared as in 5. Without the Hermes key nothing else
#      runs; with PYTH_API_KEY in the environment, one more publication from Pyth's Hermes,
#      read back fresh;
#   9. the fork's mainnet.json and the cost table. The fork is stopped on exit.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

readonly SHARED_FORK_PORT=18899
readonly FORK_GENESIS="RehearsaLForkGenesisNotMainnet1111111111111"
readonly MAINNET_READ_URL="${MAINNET_READ_URL:-https://api.mainnet-beta.solana.com}"
readonly DEVNET_URL="https://api.devnet.solana.com"
readonly AIRDROP_LAMPORTS=10000000000
readonly RENT_SYSVAR="SysvarRent111111111111111111111111111111111"
readonly PYTH_RECEIVER="rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
# What the publisher posts through: the push oracle and the Wormhole receiver (with their
# programdata), the receiver's config, treasury 0 and guardian set 1.
readonly PUBLISH_ACCOUNTS="pythWSnswVUd12oZpeFP8e9CVaEqJg25g1Vtc2biRsT HDwcJBJXjL9FpJ7UBsYBtaDjsBUhuLCUYoz3zr8SWWaQ DaWUKXCyXsnzcvLUyeJRWou8KTn7XtadgTsdhJ6RHS7b 8hQfT7SVhkCrzUSgBq6u2wYEt1sH3xmofZ5ss3YaydZW 8d9szTd157GKCLcxBqiLUgB7mek3v65rbsy2ErRyjwQ5"
readonly BTC_PUSH_ACCOUNT="4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo"
readonly ETH_PUSH_ACCOUNT="42amVS4KgzR9rA28tkVYqVXjq9Qa8dcZQMbH5EYFX6XC"
# The saved signed updates' publish time, and the daily ceiling of the rehearsal publisher.
readonly SAVED_PUBLISH_TIME=1796591400
readonly PUBLISH_CEILING=1000000
# What the visitor sends to each of the hot key's VAA addresses: 0.001 SOL, above an empty
# account's rent-exempt minimum (329,600 lamports at mainnet's rent, which the fork copies).
readonly STRANGER_LAMPORTS=1000000
# Shard-zero Pyth push accounts of BTC/USD, SOL/USD and ETH/USD.
readonly PYTH_MAJORS="4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo 7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE 42amVS4KgzR9rA28tkVYqVXjq9Qa8dcZQMbH5EYFX6XC"
readonly SOL_PUSH_ACCOUNT="7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"
# The most a SOL/USD copy may have aged before a read through it: the feeds allow 60 s.
readonly FRESH_SOL_SECS=30
# The visitor's pool: Lucy's canonical PumpSwap pool, its mints and vaults (tests/fixtures/dex).
readonly LUCY_MINT="J3YGucjN813yWeCER9FNKZhy8yLstFhitMn8CbAgpump"
readonly LUCY_POOL="9oWeideRd9yfyCfXQ5pcS6JSiMFoz9DwncLGC475ESEV"
readonly LUCY_ACCOUNTS="$LUCY_POOL $LUCY_MINT So11111111111111111111111111111111111111112 84GpEb8t9SCJ1Huz7JME1aRmErpb3e8mDtunbakCiQkU C7xUCTtV3M2Ycq8ihh6vxE3LpdsytR8MbRg9qFCopnvS"
# The visitor's floor: 1 SOL of real liquidity must stay in the pool for reads to pass.
readonly LUCY_FLOOR=1000000000
readonly DEPLOY_CEILING=1000000000
readonly MAJORS_CEILING=10000000
readonly KEY_NAMES="payer upgrade-authority other-authority visitor program-standin hot"

SCRATCH=""
PORT=28899
FORK=""
FORK_PID=""
HERMES=""
HERMES_PID=""
STEP=0

die() {
    printf 'rehearse-mainnet: %s\n' "$*" >&2
    exit 1
}

parse_args() {
    while [ $# -gt 0 ]; do
        case "$1" in
            --scratch) [ $# -ge 2 ] || die "--scratch needs a folder" && SCRATCH="$2" && shift 2 ;;
            --port) [ $# -ge 2 ] || die "--port needs a number" && PORT="$2" && shift 2 ;;
            -h | --help) sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//' && exit 0 ;;
            *) die "unknown argument '$1', expected --scratch <folder> [--port <port>]" ;;
        esac
    done
}

check_args() {
    [ -n "$SCRATCH" ] || die "--scratch is required, expected a folder outside the repository"
    mkdir -p "$SCRATCH" && SCRATCH="$(cd "$SCRATCH" && pwd)"
    case "$SCRATCH/" in "$ROOT"/*) die "--scratch '$SCRATCH' is inside the repository, expected a folder outside it" ;; esac
    case "$PORT" in '' | *[!0-9]*) die "--port got '$PORT', expected a number" ;; esac
    [ "$PORT" != "$SHARED_FORK_PORT" ] || die "--port $PORT is the shared fork's, expected another port"
    FORK="http://127.0.0.1:$PORT"
    check_port_free
    mkdir -p "$SCRATCH/keys" "$SCRATCH/logs" "$SCRATCH/fork-logs"
}

key() {
    echo "$SCRATCH/keys/$1.json"
}

address() {
    solana-keygen pubkey "$(key "$1")"
}

make_keys() {
    local name
    for name in $KEY_NAMES; do
        [ -f "$(key "$name")" ] && continue
        (umask 077 && solana-keygen new --no-bip39-passphrase --silent --force -o "$(key "$name")" >/dev/null)
    done
    for name in $KEY_NAMES; do echo "key:      $name $(address "$name")"; done
}

# The source without build output, history, keys or env files; its mainnet id is the stand-in.
make_stand_in_source() {
    rsync -a --delete --exclude target --exclude .git --exclude .keys --exclude '.env*' \
        --exclude node_modules "$ROOT/" "$SCRATCH/src/"
    python3 "$ROOT/scripts/fork_rehearsal.py" stand-in-source \
        "$SCRATCH/src/programs/mintbeam_feeds/src/lib.rs" "$(address program-standin)"
}

# Keeper builds (default and mainnet) and two wrong Feeds builds: devnet's, and mainnet's
# with the test-only `mock-oracle`, for the refusals.
build_tools() (
    cd "$SCRATCH/src"
    # shellcheck source=scripts/toolchain.sh
    . scripts/toolchain.sh && use_pinned_toolchain
    cargo build -q -p mintbeam_keeper --release && cp target/release/mintbeam-keeper "$SCRATCH/keeper-default"
    cargo build -q -p mintbeam_keeper --release --features mainnet && cp target/release/mintbeam-keeper "$SCRATCH/keeper-mainnet"
    build_wrong_feeds devnet-build
    build_wrong_feeds mock-build --features mainnet,mock-oracle
    echo "built:    keeper-default, keeper-mainnet, devnet-build/ and mock-build/mintbeam_feeds.so"
)

build_wrong_feeds() {
    local folder="$1"
    shift
    # shellcheck disable=SC2031  # set by toolchain.sh in build_tools' subshell, the only caller
    cargo build-sbf --arch "$SBPF_ARCH" --tools-version "$PLATFORM_TOOLS_VERSION" "$@" \
        --manifest-path programs/mintbeam_feeds/Cargo.toml --sbf-out-dir "$SCRATCH/$folder" \
        >"$SCRATCH/logs/$folder.log" 2>&1
}

# Another rehearsal on the same port would be seeded and driven by this one: surfpool
# cannot bind, exits, and the other fork answers in its place (seen on 2026-12-10).
# Checked before the builds and again right before surfpool starts.
check_port_free() {
    ! fork_answers || die "$FORK already serves a cluster, expected a free port; pass another --port"
}

fork_answers() {
    curl -s -m 2 -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"getGenesisHash"}' \
        "$FORK" | grep -q result
}

start_fork() {
    local name flags=()
    check_port_free
    for name in payer visitor other-authority hot; do flags+=(--airdrop-keypair-path "$(key "$name")"); done
    surfpool start --offline --port "$PORT" --ws-port $((PORT + 1)) --no-tui --no-studio --no-deploy \
        --db ":memory:" --log-path "$SCRATCH/fork-logs" --genesis-hash "$FORK_GENESIS" \
        "${flags[@]}" --airdrop-amount "$AIRDROP_LAMPORTS" >"$SCRATCH/fork.out" 2>&1 &
    FORK_PID=$!
    trap stop_all EXIT
    wait_for_fork
    echo "fork:     $FORK (surfpool pid $FORK_PID, genesis $FORK_GENESIS)"
}

wait_for_fork() {
    local attempt
    for attempt in $(seq 1 60); do
        kill -0 "$FORK_PID" 2>/dev/null || die "surfpool exited, log in $SCRATCH/fork.out"
        fork_answers && kill -0 "$FORK_PID" 2>/dev/null && return 0
        sleep 1
    done
    die "surfpool did not answer at $FORK after $attempt s, log in $SCRATCH/fork.out"
}

stop_fork() {
    [ -n "$FORK_PID" ] || return 0
    kill "$FORK_PID" 2>/dev/null || true
    wait "$FORK_PID" 2>/dev/null || true
    echo "fork:     stopped (pid $FORK_PID)"
    FORK_PID=""
}

stop_all() {
    [ -z "$HERMES_PID" ] || kill "$HERMES_PID" 2>/dev/null || true
    stop_fork
}

# scripts/fake_hermes.py on the port after the fork's websocket, serving the saved updates.
start_hermes() {
    local attempt
    HERMES="http://127.0.0.1:$((PORT + 2))"
    python3 "$ROOT/scripts/fake_hermes.py" $((PORT + 2)) "$ROOT"/tests/fixtures/pyth/{btc,sol,eth}_usd_$SAVED_PUBLISH_TIME.json \
        >"$SCRATCH/hermes.out" 2>&1 &
    HERMES_PID=$!
    for attempt in $(seq 1 40); do
        kill -0 "$HERMES_PID" 2>/dev/null || die "the fake Hermes exited, log in $SCRATCH/hermes.out"
        [ "$(curl -s -o /dev/null -w '%{http_code}' "$HERMES/v2/updates/price/latest")" = 404 ] && break
        sleep 0.25
    done
    [ "$attempt" -lt 40 ] || die "the fake Hermes did not answer at $HERMES"
    echo "hermes:   $HERMES (fake, saved updates of $SAVED_PUBLISH_TIME)"
}

seed() {
    # shellcheck disable=SC2086  # address lists without spaces inside
    python3 "$ROOT/scripts/fork_rehearsal.py" seed "$FORK" "$MAINNET_READ_URL" "$@"
}

# The majors' Pyth accounts as mainnet has them now, and the fork's clock at now.
refresh_prices() {
    # shellcheck disable=SC2086
    seed $PYTH_MAJORS >/dev/null
    python3 "$ROOT/scripts/fork_rehearsal.py" sync-clock "$FORK" >/dev/null
    echo "prices:   Pyth accounts of BTC/USD, SOL/USD, ETH/USD copied from mainnet; fork clock at now"
}

# SOL/USD copied from mainnet no more than FRESH_SOL_SECS after its sponsor wrote it, which
# it does about every 55 s: a copy taken late in that cycle passes the feeds' 60 s limit
# while a transaction lands on the fork (about 8 s each). At most 12 reads of one account.
fresh_sol() {
    local attempt age
    for attempt in $(seq 1 12); do
        seed "$SOL_PUSH_ACCOUNT" >/dev/null
        python3 "$ROOT/scripts/fork_rehearsal.py" sync-clock "$FORK" >/dev/null
        age=$(python3 "$ROOT/scripts/fork_rehearsal.py" price-age "$FORK" "$SOL_PUSH_ACCOUNT")
        if [ "$age" -le "$FRESH_SOL_SECS" ]; then
            echo "prices:   SOL/USD copied from mainnet $age s after its sponsor wrote it (try $attempt)"
            return 0
        fi
        sleep 5
    done
    die "SOL/USD stayed older than $FRESH_SOL_SECS s on mainnet for a minute; rerun later"
}

lamports_of() {
    solana -u "$FORK" balance --lamports "$(address "$1")" | sed 's/ lamports$//'
}

balances() {
    echo "$(lamports_of payer) $(lamports_of upgrade-authority) $(lamports_of visitor) $(lamports_of hot)"
}

# Run a step, print its command and output, record what payer, authority and visitor spent.
step() {
    local label="$1" before after
    shift
    STEP=$((STEP + 1))
    before="$(balances)"
    printf '\n== %s. %s\n$ %s\n' "$STEP" "$label" "$(shown_command "$@")"
    "$@" >"$SCRATCH/logs/$STEP.out" 2>"$SCRATCH/logs/$STEP.err" || {
        cat "$SCRATCH/logs/$STEP.err" "$SCRATCH/logs/$STEP.out"
        die "step $STEP ($label) failed"
    }
    cat "$SCRATCH/logs/$STEP.err" "$SCRATCH/logs/$STEP.out"
    after="$(balances)"
    record_cost "$label" "$before" "$after"
}

# A step that must be refused with `expected` in its message; it must cost nothing.
refused() {
    local label="$1" expected="$2" output
    shift 2
    STEP=$((STEP + 1))
    printf '\n== %s. refusal: %s\n$ %s\n' "$STEP" "$label" "$(shown_command "$@")"
    if output="$("$@" 2>&1)"; then
        printf '%s\n' "$output"
        die "step $STEP ($label) was not refused, expected '$expected'"
    fi
    printf '%s\n' "$output" | grep -F -- "$expected" | head -3 || die "step $STEP ($label) refused without '$expected': $output"
}

record_cost() {
    local label="$1" before after
    read -r -a before <<<"$2"
    read -r -a after <<<"$3"
    printf '%s\t%s\t%s\t%s\t%s\n' "$label" $((before[0] - after[0])) $((before[1] - after[1])) $((before[2] - after[2])) \
        $((before[3] - after[3])) >>"$SCRATCH/costs.tsv"
    echo "cost:     payer $((before[0] - after[0])), upgrade authority $((before[1] - after[1])), visitor $((before[2] - after[2])), hot key $((before[3] - after[3])) lamports"
}

# Commands as printed: the scratch folder shortened, so nothing machine-specific shows.
shown_command() {
    local text="$*"
    printf '%s\n' "${text//$SCRATCH/<scratch>}"
}

deploy() {
    (cd "$SCRATCH/src" && scripts/deploy-mainnet.sh "$@")
}

rehearsal_deploy() {
    deploy --rehearsal --url "$FORK" --payer "$(key payer)" --program-keypair "$(key program-standin)" "$@"
}

majors() {
    "$SCRATCH/keeper-$1" register-mainnet-majors "${@:2}"
}

rehearsal_majors() {
    majors mainnet --rehearsal --url "$FORK" --keypair "$(key payer)" --deployments "$SCRATCH/mainnet.json" "$@"
}

# The publisher on the fork, without the Hermes key: a step that uses Pyth's Hermes passes
# no --hermes-url and runs only when PYTH_API_KEY is set (publish_live).
publisher() {
    env -u PYTH_API_KEY "$SCRATCH/keeper-$1" publish-mainnet-prices --rehearsal --url "$FORK" \
        --deployments "$SCRATCH/mainnet.json" --once "${@:2}"
}

# A step's printed JSON line must report `event`.
expect_event() {
    grep -q "\"event\":\"$1\"" "$SCRATCH/logs/$STEP.out" || die "step $STEP printed no $1 event"
}

# The deploy script's own binary check on a wrong build, in a fresh shell of its own.
mock_oracle_id() {
    python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import program_ids; print(program_ids.mock_oracle_id())' \
        "$ROOT/scripts"
}

check_wrong_build() {
    # shellcheck disable=SC2016  # expanded by the inner shell
    bash -c 'cd "$1" && . scripts/deploy-mainnet.sh && check_release_binary "$2" mintbeam_feeds mainnet' \
        _ "$SCRATCH/src" "$SCRATCH/$1/mintbeam_feeds.so"
}

prepare() {
    printf '== setup\n'
    make_keys
    make_stand_in_source
    build_tools
    start_fork
    # shellcheck disable=SC2086
    seed "$RENT_SYSVAR" "$PYTH_RECEIVER" $PYTH_MAJORS $LUCY_ACCOUNTS $PUBLISH_ACCOUNTS
    start_hermes
    : >"$SCRATCH/costs.tsv"
}

refusals_before_deploy() {
    refused "wrong genesis (deploy)" "expected mainnet's" deploy --url "$DEVNET_URL" --max-spend-lamports 1 --dry-run
    refused "wrong genesis (keeper)" "(devnet)" majors mainnet --url "$DEVNET_URL" --keypair "$(key payer)" --max-spend-lamports 1 --dry-run
    refused "a local fork without --rehearsal" "is a local cluster" deploy --url "$FORK" --max-spend-lamports 1 --dry-run
    refused "devnet build sent to mainnet" "is not a mainnet build" check_wrong_build devnet-build
    refused "mainnet build with mock-oracle" "carries $(mock_oracle_id)" check_wrong_build mock-build
    refused "default keeper build" "needs the keeper's mainnet build" majors default --rehearsal --url "$FORK" --keypair "$(key payer)" --deployments "$SCRATCH/mainnet.json"
    refused "deploy estimate above the ceiling" "above --max-spend-lamports" rehearsal_deploy --upgrade-authority "$(key upgrade-authority)" --max-spend-lamports 100000000 --dry-run
}

deploy_and_register() {
    step "deploy, dry run" rehearsal_deploy --upgrade-authority "$(key upgrade-authority)" --max-spend-lamports "$DEPLOY_CEILING" --dry-run
    step "deploy" rehearsal_deploy --upgrade-authority "$(key upgrade-authority)" --max-spend-lamports "$DEPLOY_CEILING"
    refused "program id held by another authority" "exists with upgrade authority" rehearsal_deploy --upgrade-authority "$(key other-authority)" --max-spend-lamports "$DEPLOY_CEILING" --dry-run
    refresh_prices
    refused "setup estimate above the ceiling" "above --max-spend-lamports" rehearsal_majors --max-spend-lamports 1000 --dry-run
    step "register-mainnet-majors, dry run" rehearsal_majors --max-spend-lamports "$MAJORS_CEILING" --dry-run
    refresh_prices
    step "register-mainnet-majors" rehearsal_majors --max-spend-lamports "$MAJORS_CEILING"
    python3 "$ROOT/scripts/fork_rehearsal.py" compare-reads "$FORK" "$SCRATCH/logs/$STEP.out"
}

visitor_and_reruns() {
    refresh_prices
    step "register-dex by the visitor" "$SCRATCH/keeper-mainnet" register-dex "$LUCY_MINT" --url "$FORK" \
        --keypair "$(key visitor)" --symbol LUCY/USD --floor "$LUCY_FLOOR" --pool "pump-swap:$LUCY_POOL" \
        --deployments "$SCRATCH/mainnet.json" --rehearsal
    fresh_sol
    step "read-dex" "$SCRATCH/keeper-mainnet" read-dex LUCY/USD --url "$FORK" --deployments "$SCRATCH/mainnet.json"
    step "second deploy (upgrade)" rehearsal_deploy --upgrade-authority "$(key upgrade-authority)" --max-spend-lamports "$DEPLOY_CEILING"
    refresh_prices
    step "second register-mainnet-majors" rehearsal_majors --max-spend-lamports "$MAJORS_CEILING"
}

publisher_refusals() {
    refused "publisher key = the deploy payer" "deployments file's publisher" \
        publisher mainnet --keypair "$(key payer)" --max-spend-lamports-per-day "$PUBLISH_CEILING" --hermes-url "$HERMES"
    refused "publisher key = the upgrade authority" "deployments file's upgrade authority" \
        publisher mainnet --keypair "$(key upgrade-authority)" --max-spend-lamports-per-day "$PUBLISH_CEILING" --hermes-url "$HERMES"
    refused "--hermes-url outside a rehearsal" "--hermes-url needs --rehearsal" "$SCRATCH/keeper-mainnet" \
        publish-mainnet-prices --url "$FORK" --keypair "$(key hot)" --max-spend-lamports-per-day 1 \
        --spend-ledger "$SCRATCH/ledger.jsonl" --hermes-url "$HERMES"
    refused "default keeper build (publisher)" "needs the keeper's mainnet build" \
        publisher default --keypair "$(key hot)" --max-spend-lamports-per-day "$PUBLISH_CEILING" --hermes-url "$HERMES"
    step "publish-mainnet-prices, ceiling below one publication" \
        publisher mainnet --keypair "$(key hot)" --max-spend-lamports-per-day 1 --hermes-url "$HERMES"
    expect_event capped
}

# Ages BTC/USD and ETH/USD to before the saved updates, publishes them, checks the accounts.
publish_saved() {
    python3 "$ROOT/scripts/fork_rehearsal.py" age-accounts "$FORK" $((SAVED_PUBLISH_TIME - 600)) \
        "$BTC_PUSH_ACCOUNT" "$ETH_PUSH_ACCOUNT" >/dev/null
    step "$1" publisher mainnet --keypair "$(key hot)" --max-spend-lamports-per-day "$PUBLISH_CEILING" --hermes-url "$HERMES"
    expect_event published
    python3 "$ROOT/scripts/fork_rehearsal.py" check-posted "$FORK" \
        "$BTC_PUSH_ACCOUNT=$ROOT/tests/fixtures/pyth/btc_usd_$SAVED_PUBLISH_TIME.json" \
        "$ETH_PUSH_ACCOUNT=$ROOT/tests/fixtures/pyth/eth_usd_$SAVED_PUBLISH_TIME.json"
    python3 "$ROOT/scripts/fork_rehearsal.py" check-published "$FORK" "$SCRATCH/logs/$STEP.out" >/dev/null
}

# The visitor sends lamports to both VAA addresses the last publication printed (`vaas:`),
# with a CLI config that does not exist, so no personal default is read.
fund_vaa_addresses() {
    local addresses
    addresses="$(sed -n 's/^vaas: *\([^ ]*\) \([^ ]*\) .*/\1 \2/p' "$SCRATCH/logs/$STEP.err")"
    [ -n "$addresses" ] || die "step $STEP printed no vaas: line"
    # shellcheck disable=SC2086  # two addresses
    step "the visitor funds both of the hot key's VAA addresses" visitor_transfers $addresses
}

visitor_transfers() {
    local address
    for address in "$@"; do
        solana -C "$SCRATCH/no-cli-config.yml" -u "$FORK" transfer --keypair "$(key visitor)" \
            --allow-unfunded-recipient "$address" "$(lamports_in_sol "$STRANGER_LAMPORTS")"
    done
}

lamports_in_sol() {
    python3 -c 'import sys; print(f"{int(sys.argv[1]) / 1e9:.9f}")' "$1"
}

# Pyth's Hermes needs the key; without it this says so and moves on.
publish_live() {
    if [ -z "${PYTH_API_KEY:-}" ]; then
        printf '\n== skipped: publish-mainnet-prices from Pyth'"'"'s Hermes (PYTH_API_KEY is not set)\n'
        return 0
    fi
    refresh_prices
    step "publish-mainnet-prices from Hermes" "$SCRATCH/keeper-mainnet" publish-mainnet-prices --rehearsal \
        --url "$FORK" --deployments "$SCRATCH/mainnet.json" --once --keypair "$(key hot)" \
        --max-spend-lamports-per-day "$PUBLISH_CEILING"
    expect_event published
    python3 "$ROOT/scripts/fork_rehearsal.py" check-published "$FORK" "$SCRATCH/logs/$STEP.out"
    # A fresh update is seconds old and the offline fork runs slow: a read behind its
    # publish time would be refused as from the future.
    python3 "$ROOT/scripts/fork_rehearsal.py" sync-clock "$FORK" >/dev/null
    step "register-mainnet-majors after a Hermes publication" rehearsal_majors --max-spend-lamports "$MAJORS_CEILING"
    python3 "$ROOT/scripts/fork_rehearsal.py" compare-reads "$FORK" "$SCRATCH/logs/$STEP.out"
}

publish_prices() {
    publisher_refusals
    publish_saved "publish-mainnet-prices, saved updates (first: an encoded VAA's rent is locked)"
    publish_saved "publish-mainnet-prices, saved updates (second: the VAA rotates, fees only)"
    fund_vaa_addresses
    publish_saved "publish-mainnet-prices, saved updates (third: both funded VAA addresses taken over)"
    grep -q "\"rent_moved_lamports\":-$((2 * STRANGER_LAMPORTS))," "$SCRATCH/logs/$STEP.out" ||
        die "step $STEP did not return the visitor's $((2 * STRANGER_LAMPORTS)) lamports"
    step "register-mainnet-majors after publishing" rehearsal_majors --max-spend-lamports "$MAJORS_CEILING"
    python3 "$ROOT/scripts/fork_rehearsal.py" compare-reads "$FORK" "$SCRATCH/logs/$STEP.out"
    publish_live
}

report() {
    printf '\n== the fork'"'"'s mainnet.json\n'
    sed "s|$SCRATCH|<scratch>|g" "$SCRATCH/mainnet.json"
    printf '\n== lamports spent per step (payer, upgrade authority, visitor, hot key)\n'
    column -t -s "$(printf '\t')" "$SCRATCH/costs.tsv"
}

main() {
    parse_args "$@"
    check_args
    prepare
    refusals_before_deploy
    deploy_and_register
    visitor_and_reruns
    publish_prices
    report
}

main "$@"
