"""Helpers of scripts/rehearse-mainnet.sh: a stand-in mainnet id in a copy of the source,
an offline surfpool fork seeded with mainnet accounts read once, its clock, and the check
that each major's simulated read matches the Pyth account it read through.

The fork runs offline (`surfpool start --offline`) and is seeded up front: a fork that
fetches lazily from the public mainnet RPC (2026-12-10) answered each upload transaction
after a remote round trip, fell behind the 60 s blockhash window, and rejected every write
with "Blockhash not found" after the first 120 of 343. Offline, the same upload took 5 s.

Usage: python3 scripts/fork_rehearsal.py stand-in-source <lib.rs> <stand-in id>
       python3 scripts/fork_rehearsal.py seed <fork url> <mainnet url> <address>...
       python3 scripts/fork_rehearsal.py sync-clock <fork url>
       python3 scripts/fork_rehearsal.py compare-reads <fork url> <register-mainnet-majors output.json>
       python3 scripts/fork_rehearsal.py age-accounts <fork url> <publish time> <address>...
       python3 scripts/fork_rehearsal.py check-posted <fork url> <address>=<saved update.json>...
       python3 scripts/fork_rehearsal.py check-published <fork url> <publish-mainnet-prices output>
       python3 scripts/fork_rehearsal.py price-age <fork url> <Pyth account>
"""

import base64
import json
import pathlib
import sys
import time
import urllib.parse
import urllib.request
from typing import Callable

import account_layouts as layouts
import program_ids

UPGRADEABLE_LOADER = "BPFLoaderUpgradeab1e11111111111111111111111"
# UpgradeableLoaderState::Program: u32 tag 2, then the programdata address.
PROGRAM_TAG = (2).to_bytes(4, "little")
# The Anchor error name `read_price` reports for a price past the feed's age limit.
STALE_PRICE = "StalePrice"
USAGE = __doc__.split("Usage: ")[1].strip()

# (url, method, params) -> the JSON-RPC result; tests pass a named fake.
JsonRpc = Callable[[str, str, list], object]


def shown_url(url: str) -> str:
    """Scheme and host only (a keyed URL stays secret); example: shown_url("https://h/k?x")."""
    parts = urllib.parse.urlsplit(url)
    return f"{parts.scheme}://{parts.hostname}" + (f":{parts.port}" if parts.port else "")


def http_json_rpc(url: str, method: str, params: list) -> object:
    """One JSON-RPC call over HTTP; example: http_json_rpc(url, "getSlot", [])."""
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    request = urllib.request.Request(url, body, {"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=60) as response:
        reply = json.load(response)
    if "error" in reply:
        raise RuntimeError(f"{method} at {shown_url(url)} answered {reply['error']}, expected a result")
    return reply["result"]


def base58(raw: bytes) -> str:
    """Base58 text of `raw`; example: base58(bytes(32)) == "1" * 32."""
    number = int.from_bytes(raw, "big")
    text = ""
    while number:
        number, digit = divmod(number, 58)
        text = program_ids.BASE58[digit] + text
    return "1" * (len(raw) - len(raw.lstrip(b"\0"))) + text


def stand_in_source(lib_rs: pathlib.Path, stand_in: str) -> str:
    """Point the mainnet declare_id! of `lib_rs` at `stand_in`; returns the id replaced.

    Example: stand_in_source(pathlib.Path("src/programs/mintbeam_feeds/src/lib.rs"), key).
    """
    program_ids.id_bytes(stand_in)
    text = lib_rs.read_text()
    current = program_ids.declared_ids(text)["mainnet"]
    line = f'declare_id!("{current}");'
    if text.count(line) != 1:
        raise ValueError(f"{lib_rs} names {current} {text.count(line)} times, expected once")
    lib_rs.write_text(text.replace(line, f'declare_id!("{stand_in}");'))
    return current


def fetch_accounts(rpc: JsonRpc, url: str, addresses: list[str]) -> dict[str, dict]:
    """Accounts at `url` in one getMultipleAccounts; refuses a missing one.

    Example: fetch_accounts(http_json_rpc, MAINNET, [pyth_receiver])[pyth_receiver]["owner"].
    """
    reply = rpc(url, "getMultipleAccounts", [addresses, {"encoding": "base64"}])
    accounts = dict(zip(addresses, reply["value"]))
    missing = [address for address, account in accounts.items() if account is None]
    if missing:
        raise ValueError(f"{missing} absent at {shown_url(url)}, expected existing mainnet accounts")
    return accounts


def programdata_of(account: dict) -> str | None:
    """The programdata address of an upgradeable program account, else None.

    Example: programdata_of(accounts[pyth_receiver]) names the account holding its code.
    """
    raw = base64.b64decode(account["data"][0])
    if account["owner"] != UPGRADEABLE_LOADER or raw[:4] != PROGRAM_TAG:
        return None
    return base58(raw[4:36])


def set_account(rpc: JsonRpc, fork: str, address: str, account: dict) -> dict:
    """Copy `account` onto the fork at `address`; returns what was set, without the bytes.

    Example: set_account(http_json_rpc, fork, address, accounts[address])["bytes"].
    """
    raw = base64.b64decode(account["data"][0])
    update = {"lamports": account["lamports"], "owner": account["owner"],
              "executable": account["executable"], "data": raw.hex()}
    rpc(fork, "surfnet_setAccount", [address, update])
    return {"address": address, "owner": account["owner"], "bytes": len(raw)}


def seed(rpc: JsonRpc, fork: str, mainnet: str, addresses: list[str]) -> list[dict]:
    """Copy `addresses` (and the programdata of any upgradeable program) from mainnet.

    Example: seed(http_json_rpc, "http://127.0.0.1:28899", MAINNET, [pyth_receiver]).
    """
    accounts = fetch_accounts(rpc, mainnet, addresses)
    followed = [data for data in map(programdata_of, accounts.values()) if data]
    code = fetch_accounts(rpc, mainnet, followed) if followed else {}
    # Code first: surfpool loads a program when its account is set, and one set before its
    # programdata then runs as a stub that succeeds in 2 compute units without doing anything.
    ordered = {**code, **{address: account for address, account in accounts.items() if address not in code}}
    return [set_account(rpc, fork, address, account) for address, account in ordered.items()]


def sync_clock(rpc: JsonRpc, fork: str, now_ms: int) -> object:
    """Move the fork's Clock to `now_ms`: an offline fork drifts behind (66 s in 24 min),
    and a Pyth price it has not reached yet is refused as from the future.

    Example: sync_clock(http_json_rpc, "http://127.0.0.1:28899", int(time.time() * 1000)).
    """
    return rpc(fork, "surfnet_timeTravel", [{"absoluteTimestamp": now_ms}])


def compare_reads(rpc: JsonRpc, fork: str, output: dict) -> list[str]:
    """Each major's simulated read beside the account it was read through, as printed
    lines. The account, the feed's limit and the clock come from the fork itself, after the
    read: a price must equal the account's, and a refusal is accepted only when it names
    StalePrice and the account is older than the feed's limit at the fork's clock. The
    plan's Pyth state is not used: it predates registration, and a public account can turn
    stale in between (SOL/USD went from 55 s to 67 s on 2026-12-10).

    Example: compare_reads(http_json_rpc, fork, json.loads(register_mainnet_majors_stdout)).
    """
    reads = output["reads"]
    addresses = [layouts.CLOCK] + [key for read in reads for key in (read["price_account"], read["feed"])]
    raw = {address: base64.b64decode(account["data"][0])
           for address, account in fetch_accounts(rpc, fork, addresses).items()}
    now = layouts.clock_unix_timestamp(raw[layouts.CLOCK])
    return [compared(read, raw, now) for read in reads]


def price_age(rpc: JsonRpc, fork: str, address: str) -> int:
    """Seconds between a Pyth account's publish time and the fork's clock, as Feeds counts.

    Example: price_age(http_json_rpc, fork, sol_account) <= 30.
    """
    accounts = fetch_accounts(rpc, fork, [layouts.CLOCK, address])
    raw = {key: base64.b64decode(account["data"][0]) for key, account in accounts.items()}
    now = layouts.clock_unix_timestamp(raw[layouts.CLOCK])
    return now - layouts.pyth_price(raw[address])["publish_time"]


def compared(read: dict, raw: dict[str, bytes], now: int) -> str:
    """One major's read checked against its account at fork time `now`, as a printed line.

    Example: compared(output["reads"][1], raw_accounts, clock_unix_timestamp(raw[CLOCK])).
    """
    symbol, account = read["symbol"], read["price_account"]
    pyth = layouts.pyth_price(raw[account])
    age, limit = now - pyth["publish_time"], layouts.feed_max_price_age(raw[read["feed"]])
    measured = f"its price account {account} is {age} s old at the fork's clock, limit {limit} s"
    if read["price"] is None:
        return refusal_checked(symbol, read["refusal"], age > limit, measured)
    if int(read["price"]["mantissa"]) != pyth["mantissa"]:
        raise ValueError(f"{symbol} read {read['price']['mantissa']}, "
                         f"expected the account's {pyth['mantissa']}; {measured}")
    return f"{symbol}: {read['price']['decimal']} = the account's price; {measured}"


def refusal_checked(symbol: str, refusal: str, stale: bool, measured: str) -> str:
    """A refusal is right only as a stale price from a stale account; else it is an error.

    Example: refusal_checked("SOL/USD", read["refusal"], age > limit, measured).
    """
    if not stale or STALE_PRICE not in refusal:
        raise ValueError(f"{symbol} read refused ({refusal}) while {measured}, "
                         f"expected a price, or {STALE_PRICE} from an account past its limit")
    return f"{symbol}: refused as {STALE_PRICE}, rightly: {measured}"


def age_accounts(rpc: JsonRpc, fork: str, publish_time: int, addresses: list[str]) -> list[dict]:
    """Move the stored update of each Pyth account on the fork back to `publish_time`, so
    an older saved update is newer than it: surfpool's clock cannot go back to the saved
    updates, and the push oracle writes only a newer one.

    Example: age_accounts(http_json_rpc, fork, 1_796_591_000, [btc_account, eth_account]).
    """
    accounts = fetch_accounts(rpc, fork, addresses)
    for account in accounts.values():
        raw = layouts.with_publish_time(base64.b64decode(account["data"][0]), publish_time)
        account["data"] = [base64.b64encode(raw).decode(), "base64"]
    return [set_account(rpc, fork, address, account) for address, account in accounts.items()]


def check_posted(rpc: JsonRpc, fork: str, expected: dict[str, dict]) -> list[str]:
    """Each account against the state the update posted into it leaves: the same price and
    publish time, fully verified. Refuses any difference.

    Example: check_posted(http_json_rpc, fork, {btc_account: posted_state(7, 1_796_591_400)}).
    """
    accounts = fetch_accounts(rpc, fork, list(expected))
    lines = []
    for address, wanted in expected.items():
        stored = layouts.pyth_price(base64.b64decode(accounts[address]["data"][0]))
        if stored != wanted:
            raise RuntimeError(f"{address} holds {stored}, expected the posted update {wanted}")
        lines.append(f"{address}: price {stored['mantissa']} at {stored['publish_time']}, Full, as posted")
    return lines


def posted_state(mantissa: int, publish_time: int) -> dict:
    """What a fully verified post of a price leaves in its Pyth account.

    Example: check_posted(rpc, fork, {btc_account: posted_state(4_656_824_955_344, 1_796_591_400)}).
    """
    return {"mantissa": mantissa, "publish_time": publish_time, "full": True}


def saved_expectations(pairs: list[str]) -> dict[str, dict]:
    """`address=saved.json` arguments as {address: the state posting that saved update leaves}.

    Example: saved_expectations(["4cSM…=tests/fixtures/pyth/btc_usd_1796591400.json"]).
    """
    if not all("=" in pair for pair in pairs):
        raise ValueError(f"arguments {pairs}, expected <address>=<saved update.json> each")
    split = (pair.split("=", 1) for pair in pairs)
    prices = {address: json.loads(pathlib.Path(saved).read_text())["parsed"][0]["price"] for address, saved in split}
    return {address: posted_state(int(price["price"]), price["publish_time"]) for address, price in prices.items()}


def published_expectations(output: str) -> dict[str, dict]:
    """The posts of a `publish-mainnet-prices --once` output, as {account: state}: with a
    live Hermes there is no saved update to compare with, only what the publisher says it
    posted. Refuses an output whose last JSON line is not a `published` event.

    Example: published_expectations(pathlib.Path("logs/27.out").read_text()).
    """
    lines = [line for line in output.splitlines() if line.startswith("{")]
    publication = json.loads(lines[-1]) if lines else {}
    if publication.get("event") != "published":
        raise ValueError(f"publication event {publication.get('event')!r}, expected a 'published' line")
    posts = publication["posts"]
    return {post["account"]: posted_state(int(post["price"]), post["publish_time"]) for post in posts}


def run(arguments: list[str], rpc: JsonRpc = http_json_rpc) -> str:
    """The command line; example: run(["sync-clock", "http://127.0.0.1:28899"])."""
    command, *rest = arguments or [""]
    if command == "stand-in-source" and len(rest) == 2:
        return f"replaced {stand_in_source(pathlib.Path(rest[0]), rest[1])} with {rest[1]}"
    if command == "seed" and len(rest) >= 3:
        lines = seed(rpc, rest[0], rest[1], rest[2:])
        return "\n".join(json.dumps(line) for line in lines)
    if command == "sync-clock" and len(rest) == 1:
        return json.dumps(sync_clock(rpc, rest[0], int(time.time() * 1000)))
    if command == "compare-reads" and len(rest) == 2:
        output = json.loads(pathlib.Path(rest[1]).read_text())
        return "\n".join(compare_reads(rpc, rest[0], output))
    if command == "age-accounts" and len(rest) >= 3:
        lines = age_accounts(rpc, rest[0], int(rest[1]), rest[2:])
        return "\n".join(json.dumps(line) for line in lines)
    if command == "check-posted" and len(rest) >= 2:
        return "\n".join(check_posted(rpc, rest[0], saved_expectations(rest[1:])))
    if command == "price-age" and len(rest) == 2:
        return str(price_age(rpc, rest[0], rest[1]))
    if command == "check-published" and len(rest) == 2:
        expected = published_expectations(pathlib.Path(rest[1]).read_text())
        return "\n".join(check_posted(rpc, rest[0], expected))
    raise ValueError(f"arguments {arguments}, expected {USAGE}")


if __name__ == "__main__":
    try:
        print(run(sys.argv[1:]))
    except (ValueError, RuntimeError, OSError, KeyError) as error:
        print(f"fork_rehearsal: {error}", file=sys.stderr)
        sys.exit(1)
