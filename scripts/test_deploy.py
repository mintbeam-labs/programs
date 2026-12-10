"""Exercise the deploy scripts' checks with a named fake Solana CLI; run with unittest.

Each test sources scripts/deploy-mainnet.sh (or deploy-devnet.sh) in bash and calls one
function, with fake `solana`, `solana-keygen` and `curl` first on PATH. Nothing touches a
cluster, a real key or the pinned toolchain.
"""

import os
import pathlib
import shlex
import subprocess
import tempfile
import unittest

from test_program_ids import FakeSbfBinary

ROOT = pathlib.Path(__file__).resolve().parent.parent
MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
DEVNET_FEEDS = "4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS"
# The id the owner created for mainnet (F-11: the artifact must embed it).
MAINNET_FEEDS = "MintFARaAEAME7FFqPppEKENXmUgkr6SEFMDwnRaYDE"
MAINNET_PAYER = "3JUPTgTadJ7E16gDF6c1VuSNCyqwAjKAFzThVp7tL8q9"
MAINNET_AUTHORITY = "CJ841sEqsA3rKPauVL7YPJpnSpjaG2xfwsqBWkZKqEwz"
KEYED_URL = "https://user:pw@rpc.example.com/v1/k3y?api-key=s3cret"

FAKE_SOLANA = """#!/bin/sh
# Named fake of the Solana CLI: answers from files in $FAKE_DIR.
while [ $# -gt 0 ]; do
    case "$1" in -C | --url | --keypair) shift 2 ;; *) break ;; esac
done
case "$1 $2" in
    "--version "*) echo "solana-cli 4.5.0-rc.1 (src:fake)" ;;
    "genesis-hash "*) cat "$FAKE_DIR/genesis" ;;
    "balance "*) sed -n 1p "$FAKE_DIR/balances"
        [ "$(wc -l <"$FAKE_DIR/balances")" -gt 1 ] && sed -i.old 1d "$FAKE_DIR/balances"
        exit 0 ;;
    "rent "*) echo "Rent-exempt minimum: $((($2 + 128) * 10)) lamports" ;;
    "program show") [ -f "$FAKE_DIR/show-$3" ] && cat "$FAKE_DIR/show-$3" && exit 0
        echo "Error: Unable to find the account $3"; exit 1 ;;
    "program dump") cp "$FAKE_DIR/dumped.so" "$4" ;;
    "program deploy") echo "$*" >>"$FAKE_DIR/sent"; exec sleep "${FAKE_DEPLOY_SECS:-0}" ;;
    *) echo "fake solana: unexpected $*" >&2; exit 2 ;;
esac
"""
FAKE_KEYGEN = """#!/bin/sh
# Named fake of solana-keygen: a fake key file holds its address as text.
case "$1" in
    pubkey) cat "$2" ;;
    new) while [ "$1" != "-o" ]; do shift; done; echo "FakeBuffer1111111111111111111111111111111" >"$2" ;;
esac
"""
FAKE_CURL = """#!/bin/sh
# Named fake of curl: prints the canned JSON-RPC reply.
cat "$FAKE_DIR/curl"
"""


class FakeSolanaCli:
    """Fake CLI tools in a temporary folder, and fake key files holding addresses."""

    def __init__(self, root: pathlib.Path) -> None:
        self.root = root
        self.bin = root / "bin"
        self.bin.mkdir()
        for name, text in {"solana": FAKE_SOLANA, "solana-keygen": FAKE_KEYGEN, "curl": FAKE_CURL}.items():
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        self.answer(genesis=MAINNET_GENESIS, balances=["1000000 lamports"])

    def answer(self, **files: object) -> None:
        """Set what the fakes answer; example: fake.answer(genesis=DEVNET_GENESIS)."""
        for name, value in files.items():
            text = "\n".join(value) if isinstance(value, list) else str(value)
            (self.root / name.replace("_", "-")).write_text(text + "\n")

    def key(self, name: str, address: str) -> str:
        """A fake key file holding `address`; example: fake.key("payer.json", MAINNET_PAYER)."""
        path = self.root / name
        path.write_text(address + "\n")
        return str(path)

    def run(self, script: str, commands: str, **extra: str) -> subprocess.CompletedProcess[str]:
        """Source `script` and run `commands`; example: fake.run("deploy-mainnet.sh", "check_cluster")."""
        environment = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}", FAKE_DIR=str(self.root))
        environment.pop("SOLANA_RPC_URL", None)
        environment.update(DEPLOY_READ_RETRY_SECS="0", DEPLOY_SPEND_POLL_SECS="0.2", **extra)
        source = f". {shlex.quote(str(ROOT / 'scripts' / script))}; {commands}"
        return subprocess.run(["bash", "-c", source], cwd=ROOT, env=environment, text=True, capture_output=True)

    def run_script(self, script: str, *arguments: str) -> subprocess.CompletedProcess[str]:
        """Run `script` with `arguments`; example: fake.run_script("deploy-mainnet.sh", "--dry-run")."""
        command = " ".join(shlex.quote(argument) for argument in arguments)
        return self.run(script, f"main {command}")


class DeployTestCase(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="mintbeam-deploy-test-")
        self.addCleanup(folder.cleanup)
        self.fake = FakeSolanaCli(pathlib.Path(folder.name))

    def refused(self, result: subprocess.CompletedProcess[str], expected: str) -> None:
        """Assert a refusal naming `expected` that never shows the keyed part of a URL."""
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(expected, result.stderr)
        for secret in ("k3y", "s3cret", "user:pw"):
            self.assertNotIn(secret, result.stdout + result.stderr)


class MainnetOptionTests(DeployTestCase):
    def test_mainnet_needs_a_spending_ceiling(self) -> None:
        result = self.fake.run_script("deploy-mainnet.sh", "--url", KEYED_URL)
        self.refused(result, "--max-spend-lamports is required on mainnet")

    def test_a_local_url_needs_rehearsal_and_keys_by_path_too(self) -> None:
        local = self.fake.run_script("deploy-mainnet.sh", "--url", "http://127.0.0.1:28899", "--max-spend-lamports", "1")
        self.refused(local, "is a local cluster, expected a mainnet RPC")
        other_key = self.fake.run_script("deploy-mainnet.sh", "--url", KEYED_URL, "--max-spend-lamports", "1", "--payer", "k.json")
        self.refused(other_key, "are for --rehearsal only")

    def test_numbers_and_the_rpc_are_checked(self) -> None:
        self.refused(self.fake.run_script("deploy-mainnet.sh", "--max-spend-lamports", "1e9"), "got '1e9', expected a whole number")
        self.refused(self.fake.run("deploy-mainnet.sh", "URL=; check_options"), "expected --url <mainnet rpc> or SOLANA_RPC_URL")


class ClusterTests(DeployTestCase):
    def test_mainnet_accepts_mainnet_genesis_only(self) -> None:
        accepted = self.fake.run("deploy-mainnet.sh", f"URL={shlex.quote(KEYED_URL)}; check_cluster")
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("https://rpc.example.com (genesis 5eykt", accepted.stdout)
        self.fake.answer(genesis=DEVNET_GENESIS)
        refused = self.fake.run("deploy-mainnet.sh", f"URL={shlex.quote(KEYED_URL)}; check_cluster")
        self.refused(refused, f"expected mainnet's {MAINNET_GENESIS}")

    def test_devnet_keeps_refusing_mainnet(self) -> None:
        result = self.fake.run("deploy-devnet.sh", "URL=https://api.mainnet-beta.solana.com; check_cluster")
        self.refused(result, f"'{MAINNET_GENESIS}' at 'https://api.mainnet-beta.solana.com', expected devnet's")

    def test_a_rehearsal_needs_a_local_surfpool_fork(self) -> None:
        self.fake.answer(curl='{"jsonrpc":"2.0","error":{"code":-32601,"message":"Method not found"}}')
        tunnel = self.fake.run("deploy-mainnet.sh", "REHEARSAL=1; URL=http://127.0.0.1:9; check_cluster")
        self.refused(tunnel, "does not answer surfnet_getSurfnetInfo")
        self.fake.answer(curl='{"jsonrpc":"2.0","result":{"value":{}}}')
        fork = self.fake.run("deploy-mainnet.sh", "REHEARSAL=1; URL=http://127.0.0.1:9; check_cluster")
        self.assertIn("REHEARSAL: local surfpool fork", fork.stdout)
        public = self.fake.run("deploy-mainnet.sh", f"REHEARSAL=1; URL={shlex.quote(KEYED_URL)}; check_cluster")
        self.refused(public, "--rehearsal needs a local RPC")

    def test_printed_urls_keep_scheme_and_host_only(self) -> None:
        result = self.fake.run("deploy-mainnet.sh", f"URL={shlex.quote(KEYED_URL)}; shown_url; echo \"x $URL y\" | redact_url")
        self.assertEqual(result.stdout.splitlines(), ["https://rpc.example.com", "x https://rpc.example.com y"])


class KeyTests(DeployTestCase):
    def keys(self, payer: str, authority: str) -> str:
        return f"PAYER={self.fake.key('payer.json', payer)}; AUTHORITY={self.fake.key('authority.json', authority)}"

    def test_mainnet_keys_must_hold_the_expected_addresses(self) -> None:
        good = self.fake.run("deploy-mainnet.sh", f"{self.keys(MAINNET_PAYER, MAINNET_AUTHORITY)}; check_keys")
        self.assertEqual(good.returncode, 0, good.stderr)
        wrong = self.fake.run("deploy-mainnet.sh", f"{self.keys(DEVNET_FEEDS, MAINNET_AUTHORITY)}; check_keys")
        self.refused(wrong, f"holds {DEVNET_FEEDS}, expected {MAINNET_PAYER}")

    def test_payer_and_upgrade_authority_must_be_two_keys(self) -> None:
        same = self.fake.run("deploy-mainnet.sh", f"REHEARSAL=1; {self.keys(MAINNET_PAYER, MAINNET_PAYER)}; check_keys")
        self.refused(same, "expected two separate keys")

    def test_the_program_keypair_must_hold_the_mainnet_id(self) -> None:
        devnet_key = self.fake.key("program.json", DEVNET_FEEDS)
        result = self.fake.run("deploy-mainnet.sh", f"PROGRAM_KEYPAIR={devnet_key}; check_program_key")
        self.refused(result, f"holds {DEVNET_FEEDS}, expected {MAINNET_FEEDS}")

    def test_the_declared_mainnet_id_is_the_owners(self) -> None:
        owners = self.fake.key("program.json", MAINNET_FEEDS)
        good = self.fake.run("deploy-mainnet.sh", f"PROGRAM_KEYPAIR={owners}; check_program_key")
        self.assertIn(f"id:       {MAINNET_FEEDS}", good.stdout, good.stderr)
        pinned = self.fake.run("deploy-mainnet.sh", "echo $MAINNET_PROGRAM_ID")
        self.assertEqual(pinned.stdout.strip(), MAINNET_FEEDS)


class BinaryTests(DeployTestCase):
    def binary(self, address: str) -> str:
        elf = bytearray(FakeSbfBinary().with_data_copy(address).with_immediates(address).build())
        elf[48:52] = (3).to_bytes(4, "little")
        path = self.fake.root / "program.so"
        path.write_bytes(bytes(elf))
        return str(path)

    def test_a_devnet_build_is_not_sent_to_mainnet(self) -> None:
        result = self.fake.run("deploy-mainnet.sh", f"check_release_binary {self.binary(DEVNET_FEEDS)} mintbeam_feeds mainnet")
        self.refused(result, "is not a mainnet build of mintbeam_feeds")

    def test_a_devnet_build_passes_the_devnet_check(self) -> None:
        result = self.fake.run("deploy-devnet.sh", f"check_release_binary {self.binary(DEVNET_FEEDS)} mintbeam_feeds devnet")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"declares {DEVNET_FEEDS}", result.stdout)

    def test_the_deployed_bytes_must_hash_like_the_local_build(self) -> None:
        so = self.binary(DEVNET_FEEDS)
        (self.fake.root / "dumped.so").write_bytes(b"other bytes")
        result = self.fake.run("deploy-mainnet.sh", f"verify_program {so} SomeProgram")
        self.refused(result, "expected ")
        self.assertIn("(the local build", result.stderr)


class PlanTests(DeployTestCase):
    def test_a_program_held_by_another_authority_is_refused(self) -> None:
        self.fake.answer(show_Prog="Program Id: Prog\nAuthority: SomeoneElse")
        held = self.fake.run("deploy-mainnet.sh", "AUTHORITY_ADDRESS=Mine; program_action Prog")
        self.refused(held, "exists with upgrade authority 'SomeoneElse', expected Mine")
        own = self.fake.run("deploy-mainnet.sh", "AUTHORITY_ADDRESS=SomeoneElse; program_action Prog")
        self.assertEqual(own.stdout.strip(), "upgrade")
        fresh = self.fake.run("deploy-mainnet.sh", "program_action Unused")
        self.assertEqual(fresh.stdout.strip(), "deploy")

    def test_transactions_cost_two_signatures_and_the_priority_ceiling(self) -> None:
        two = self.fake.run("deploy-mainnet.sh", "PAYER_ADDRESS=P; AUTHORITY_ADDRESS=A; transaction_lamports")
        self.assertEqual(two.stdout.strip(), str(2 * 5000 + 20000 * 200000 // 1000000))
        one = self.fake.run("deploy-devnet.sh", "PAYER_ADDRESS=P; AUTHORITY_ADDRESS=P; transaction_lamports")
        self.assertEqual(one.stdout.strip(), str(5000 + 5000 * 200000 // 1000000))

    def test_the_estimate_is_rent_plus_every_transaction(self) -> None:
        result = self.fake.run("deploy-mainnet.sh", "PAYER_ADDRESS=P; AUTHORITY_ADDRESS=A; program_estimate 1600 800")
        rent = (1600 + 45 + 128) * 10 + (36 + 128) * 10
        self.assertEqual(result.stdout.strip(), str(rent + (2 + 2) * 14000))

    def test_an_estimate_above_the_ceiling_or_the_balance_is_refused(self) -> None:
        above = self.fake.run("deploy-mainnet.sh", "ESTIMATE_LAMPORTS=2000; MAX_SPEND_LAMPORTS=1999; check_budget")
        self.refused(above, "estimate 2000 lamports is above --max-spend-lamports 1999")
        self.fake.answer(balances=["1500 lamports"])
        poor = self.fake.run("deploy-mainnet.sh", "PAYER_ADDRESS=P; ESTIMATE_LAMPORTS=2000; MAX_SPEND_LAMPORTS=3000; check_budget")
        self.refused(poor, "holds 1500 lamports, expected at least 2000")


class SpendWatchTests(DeployTestCase):
    def test_spending_is_measured_from_the_start_balance(self) -> None:
        self.fake.answer(balances=["7000 lamports"])
        within = self.fake.run("deploy-mainnet.sh", "START_BALANCE=10000; MAX_SPEND_LAMPORTS=3000; within_ceiling")
        self.assertEqual(within.returncode, 0, within.stderr)
        above = self.fake.run("deploy-mainnet.sh", "START_BALANCE=10000; MAX_SPEND_LAMPORTS=2999; within_ceiling")
        self.assertNotEqual(above.returncode, 0)
        self.assertIn("spent:    3000 lamports, above --max-spend-lamports 2999", above.stderr)

    def test_an_upload_that_overspends_is_stopped(self) -> None:
        # The fake upload would run 30 s; the watch stops it at the first poll.
        self.fake.answer(balances=["10000 lamports", "4000 lamports"])
        commands = "START_BALANCE=10000; MAX_SPEND_LAMPORTS=5000; deploy_watched p.so k.json b.json"
        result = self.fake.run("deploy-mainnet.sh", commands, FAKE_DEPLOY_SECS="30")
        self.refused(result, "stopped the upload: the payer spent more than --max-spend-lamports 5000")
        self.assertIn("program deploy p.so", (self.fake.root / "sent").read_text())

    def test_an_upload_within_the_ceiling_completes(self) -> None:
        self.fake.answer(balances=["9000 lamports"])
        commands = "START_BALANCE=10000; MAX_SPEND_LAMPORTS=5000; deploy_watched p.so k.json b.json"
        result = self.fake.run("deploy-mainnet.sh", commands, FAKE_DEPLOY_SECS="0.5")
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
