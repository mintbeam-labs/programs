"""Tests of scripts/fork_rehearsal.py with a named fake JSON-RPC; run with unittest."""

import base64
import json
import pathlib
import tempfile
import unittest

import fork_rehearsal
import program_ids

FORK = "http://127.0.0.1:28899"
MAINNET = "https://rpc.example.com/v1/k3y?api-key=s3cret"
RECEIVER = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
PROGRAMDATA = "4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo"
PYTH = "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"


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
        self.assertEqual([line["address"] for line in lines], [RECEIVER, PYTH, PROGRAMDATA])
        self.assertEqual(rpc.methods(), ["getMultipleAccounts"] * 2 + ["surfnet_setAccount"] * 3)
        set_pyth = [params for url, method, params in rpc.calls if method == "surfnet_setAccount"][1]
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

    def output(self, read_price: dict | None, readable: bool) -> dict:
        state = {"symbol": "SOL/USD", "price_account": PYTH, "readable": readable, "age_secs": 3,
                 "confidence_bps": 4, "refusal": None if readable else "StalePrice",
                 "price": {"mantissa": "13312345678", "decimal": "133.12345678"}}
        read = {"symbol": "SOL/USD", "price": read_price, "refusal": None if read_price else "0x1771"}
        return {"plan": {"pyth": [state]}, "reads": [read]}

    def test_a_read_must_match_its_pyth_account(self) -> None:
        same = {"mantissa": "13312345678", "decimal": "133.12345678"}
        line = fork_rehearsal.compare_reads(self.output(same, True))[0]
        self.assertIn("133.12345678 = Pyth account", line)
        with self.assertRaisesRegex(ValueError, "expected Pyth's 13312345678"):
            fork_rehearsal.compare_reads(self.output({"mantissa": "1", "decimal": "x"}, True))

    def test_a_refusal_is_accepted_only_when_pyth_is_unreadable(self) -> None:
        self.assertIn("refused as Pyth is (StalePrice", fork_rehearsal.compare_reads(self.output(None, False))[0])
        with self.assertRaisesRegex(ValueError, "expected the readable Pyth price"):
            fork_rehearsal.compare_reads(self.output(None, True))

    def test_the_command_line_names_its_usage(self) -> None:
        with self.assertRaisesRegex(ValueError, "stand-in-source"):
            fork_rehearsal.run(["nope"], FakeJsonRpc({}))
        printed = fork_rehearsal.run(["sync-clock", FORK], FakeJsonRpc({}))
        self.assertEqual(json.loads(printed), {"ok": True})


if __name__ == "__main__":
    unittest.main()
