"""Tests of scripts/fork_rehearsal.py with a named fake JSON-RPC; run with unittest."""

import base64
import json
import pathlib
import tempfile
import unittest

import account_layouts as layouts
import fake_accounts
import fork_rehearsal
import program_ids

FORK = "http://127.0.0.1:28899"
MAINNET = "https://rpc.example.com/v1/k3y?api-key=s3cret"
RECEIVER = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
PROGRAMDATA = "4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo"
PYTH = "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"
FEED = "42amVS4KgzR9rA28tkVYqVXjq9Qa8dcZQMbH5EYFX6XC"
SYSVAR = "Sysvar1111111111111111111111111111111111111"
NOW = 1_796_927_228
# How the keeper prints a read_price refused for age (keeper/src/mainnet_majors.rs).
STALE_REFUSAL = ('{"InstructionError":[0,{"Custom":6009}]} ["Program log: age=67s '
                 '(publish_time=1796927161 now=1796927228), expected <= 60s", "Error Code: StalePrice"]')


def account(owner: str, raw: bytes, executable: bool = False) -> dict:
    return {"lamports": 1_000, "owner": owner, "executable": executable,
            "data": [base64.b64encode(raw).decode(), "base64"], "rentEpoch": 0}


class FakeJsonRpc:
    """Answers getMultipleAccounts from `mainnet` and records every call."""

    def __init__(self, mainnet: dict[str, dict]) -> None:
        self.mainnet = mainnet
        self.calls: list[tuple[str, str, list]] = []

    def __call__(self, url: str, method: str, params: list) -> object:
        self.calls.append((url, method, params))
        if method == "getMultipleAccounts":
            return {"value": [self.mainnet.get(address) for address in params[0]]}
        return {"ok": True}

    def methods(self) -> list[str]:
        return [method for _, method, _ in self.calls]


class StandInTests(unittest.TestCase):
    def test_only_the_mainnet_id_is_replaced(self) -> None:
        source = (fork_rehearsal.program_ids.ROOT / "programs/mintbeam_feeds/src/lib.rs").read_text()
        with tempfile.TemporaryDirectory() as folder:
            lib_rs = pathlib.Path(folder) / "lib.rs"
            lib_rs.write_text(source)
            replaced = fork_rehearsal.stand_in_source(lib_rs, PROGRAMDATA)
            after = program_ids.declared_ids(lib_rs.read_text())
        before = program_ids.declared_ids(source)
        self.assertEqual(replaced, before["mainnet"])
        self.assertEqual(after, {"devnet": before["devnet"], "mainnet": PROGRAMDATA})

    def test_a_bad_stand_in_is_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "base58"):
            fork_rehearsal.stand_in_source(pathlib.Path("unused"), "not-base58-0OIl")


class SeedTests(unittest.TestCase):
    def test_an_upgradeable_program_brings_its_programdata(self) -> None:
        program = account(fork_rehearsal.UPGRADEABLE_LOADER,
                          fork_rehearsal.PROGRAM_TAG + program_ids.id_bytes(PROGRAMDATA), True)
        rpc = FakeJsonRpc({RECEIVER: program, PROGRAMDATA: account(fork_rehearsal.UPGRADEABLE_LOADER, b"\x03" * 50),
                           PYTH: account(RECEIVER, b"\x22" * 134)})
        lines = fork_rehearsal.seed(rpc, FORK, MAINNET, [RECEIVER, PYTH])
        self.assertEqual([line["address"] for line in lines], [PROGRAMDATA, RECEIVER, PYTH],
                         "a program set before its code runs as a stub on surfpool")
        self.assertEqual(rpc.methods(), ["getMultipleAccounts"] * 2 + ["surfnet_setAccount"] * 3)
        set_pyth = [params for url, method, params in rpc.calls if method == "surfnet_setAccount"][2]
        self.assertEqual(set_pyth[1]["data"], "22" * 134)
        self.assertTrue(all(url == FORK for url, method, _ in rpc.calls if method == "surfnet_setAccount"))

    def test_a_missing_account_stops_before_the_fork_is_touched(self) -> None:
        rpc = FakeJsonRpc({})
        with self.assertRaises(ValueError) as refused:
            fork_rehearsal.seed(rpc, FORK, MAINNET, [PYTH])
        self.assertIn("https://rpc.example.com", str(refused.exception))
        self.assertNotIn("s3cret", str(refused.exception))
        self.assertEqual(rpc.methods(), ["getMultipleAccounts"])

    def test_base58_round_trips_and_keeps_leading_zeros(self) -> None:
        self.assertEqual(fork_rehearsal.base58(bytes(32)), "1" * 32)
        self.assertEqual(fork_rehearsal.base58(program_ids.id_bytes(RECEIVER)), RECEIVER)


class ClockAndReadTests(unittest.TestCase):
    def test_the_clock_moves_to_the_given_time(self) -> None:
        rpc = FakeJsonRpc({})
        fork_rehearsal.sync_clock(rpc, FORK, 1_796_927_228_000)
        self.assertEqual(rpc.calls, [(FORK, "surfnet_timeTravel", [{"absoluteTimestamp": 1_796_927_228_000}])])

    def fork_with(self, publish_time: int) -> FakeJsonRpc:
        """A fork whose clock is NOW and whose SOL/USD account was published at `publish_time`."""
        return FakeJsonRpc({fork_rehearsal.layouts.CLOCK: account(SYSVAR, fake_accounts.clock_bytes(NOW)),
                            PYTH: account(RECEIVER, fake_accounts.price_update_bytes(13_312_345_678, publish_time)),
                            FEED: account(PROGRAMDATA, fake_accounts.feed_config_bytes(60))})

    def test_a_price_age_is_counted_at_the_forks_clock(self) -> None:
        self.assertEqual(fork_rehearsal.price_age(self.fork_with(NOW - 52), FORK, PYTH), 52)
        printed = fork_rehearsal.run(["price-age", FORK, PYTH], self.fork_with(NOW - 7))
        self.assertEqual(printed, "7")

    def output(self, read_price: dict | None, refusal: str | None = None) -> dict:
        read = {"symbol": "SOL/USD", "feed": FEED, "price_account": PYTH, "price": read_price, "refusal": refusal}
        return {"plan": {"pyth": []}, "reads": [read]}

    def test_a_read_must_equal_the_account_it_read_through(self) -> None:
        same = {"mantissa": "13312345678", "decimal": "133.12345678"}
        line = fork_rehearsal.compare_reads(self.fork_with(NOW - 3), FORK, self.output(same))[0]
        self.assertIn("133.12345678 = the account's price", line)
        self.assertIn("is 3 s old at the fork's clock, limit 60 s", line)
        with self.assertRaisesRegex(ValueError, "expected the account's 13312345678"):
            fork_rehearsal.compare_reads(self.fork_with(NOW - 3), FORK, self.output({"mantissa": "1", "decimal": "x"}))

    def test_a_stale_refusal_is_accepted_when_the_account_is_past_the_limit(self) -> None:
        rpc = self.fork_with(NOW - 67)
        line = fork_rehearsal.compare_reads(rpc, FORK, self.output(None, STALE_REFUSAL))[0]
        self.assertIn("refused as StalePrice, rightly", line)
        self.assertIn("is 67 s old", line)
        addresses = rpc.calls[0][2][0]
        self.assertEqual((rpc.calls[0][0], addresses), (FORK, [fork_rehearsal.layouts.CLOCK, PYTH, FEED]))

    def test_a_refusal_with_a_fresh_account_fails(self) -> None:
        with self.assertRaisesRegex(ValueError, "is 60 s old at the fork's clock, limit 60 s, expected a price"):
            fork_rehearsal.compare_reads(self.fork_with(NOW - 60), FORK, self.output(None, STALE_REFUSAL))

    def test_another_refusal_fails_even_with_a_stale_account(self) -> None:
        refusal = '{"InstructionError":[0,{"Custom":6010}]} ["Error Code: ConfidenceTooWide"]'
        with self.assertRaisesRegex(ValueError, "ConfidenceTooWide"):
            fork_rehearsal.compare_reads(self.fork_with(NOW - 67), FORK, self.output(None, refusal))

    def test_the_command_line_names_its_usage(self) -> None:
        with self.assertRaisesRegex(ValueError, "stand-in-source"):
            fork_rehearsal.run(["nope"], FakeJsonRpc({}))
        printed = fork_rehearsal.run(["sync-clock", FORK], FakeJsonRpc({}))
        self.assertEqual(json.loads(printed), {"ok": True})
        with tempfile.TemporaryDirectory() as folder:
            output = pathlib.Path(folder) / "majors.json"
            output.write_text(json.dumps(self.output(None, STALE_REFUSAL)))
            printed = fork_rehearsal.run(["compare-reads", FORK, str(output)], self.fork_with(NOW - 67))
        self.assertIn("rightly", printed)


class PublishedAccountTests(unittest.TestCase):
    """age-accounts and check-posted, against FakeJsonRpc standing for the fork."""

    SAVED = {"parsed": [{"price": {"price": "4656824955344", "publish_time": 1_796_591_400}}]}

    def fork_holding(self, mantissa: int, publish_time: int) -> FakeJsonRpc:
        raw = fake_accounts.price_update_bytes(mantissa, publish_time)
        return FakeJsonRpc({PYTH: account(RECEIVER, raw)})

    def test_an_aged_account_is_written_back_with_the_older_time_only(self) -> None:
        fork = self.fork_holding(7, NOW)
        length = len(fake_accounts.price_update_bytes(7, NOW))
        lines = fork_rehearsal.age_accounts(fork, FORK, 1_796_591_000, [PYTH])
        self.assertEqual(lines, [{"address": PYTH, "owner": RECEIVER, "bytes": length}])
        written = next(params for _, method, params in fork.calls if method == "surfnet_setAccount")
        stored = layouts.pyth_price(bytes.fromhex(written[1]["data"]))
        self.assertEqual(stored, {"mantissa": 7, "publish_time": 1_796_591_000, "full": True})

    def test_a_posted_account_must_hold_the_saved_price_and_time(self) -> None:
        posted = self.fork_holding(4_656_824_955_344, 1_796_591_400)
        wanted = {PYTH: fork_rehearsal.posted_state(4_656_824_955_344, 1_796_591_400)}
        lines = fork_rehearsal.check_posted(posted, FORK, wanted)
        self.assertIn("as posted", lines[0])
        with self.assertRaisesRegex(RuntimeError, "expected the posted update"):
            fork_rehearsal.check_posted(self.fork_holding(4_656_824_955_344, NOW), FORK, wanted)

    def test_a_publication_line_says_what_each_account_must_hold(self) -> None:
        line = {"event": "published", "posts": [{"account": PYTH, "price": "4656824955344",
                                                 "publish_time": 1_796_591_400, "symbol": "BTC/USD"}]}
        output = "cluster:  http://127.0.0.1:28999 (rehearsal)\n" + json.dumps(line) + "\n"
        self.assertEqual(fork_rehearsal.published_expectations(output),
                         {PYTH: fork_rehearsal.posted_state(4_656_824_955_344, 1_796_591_400)})
        with self.assertRaisesRegex(ValueError, "'capped'"):
            fork_rehearsal.published_expectations(json.dumps({"event": "capped"}))
        with self.assertRaisesRegex(ValueError, "None"):
            fork_rehearsal.published_expectations("no line at all")

    def test_check_posted_takes_address_equals_file_pairs(self) -> None:
        with self.assertRaisesRegex(ValueError, "<address>=<saved update.json>"):
            fork_rehearsal.saved_expectations([PYTH])
        with tempfile.TemporaryDirectory() as folder:
            saved = pathlib.Path(folder) / "btc.json"
            saved.write_text(json.dumps(self.SAVED))
            printed = fork_rehearsal.run(["check-posted", FORK, f"{PYTH}={saved}"],
                                         self.fork_holding(4_656_824_955_344, 1_796_591_400))
        self.assertIn(PYTH, printed)


if __name__ == "__main__":
    unittest.main()
