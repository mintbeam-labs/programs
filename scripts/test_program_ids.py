"""Check program id lookup and the ELF id check with named fake binaries; run with unittest."""

import pathlib
import tempfile
import tomllib
import unittest

import program_ids

ROOT = pathlib.Path(__file__).resolve().parent.parent
DEVNET = "4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS"
OTHER = "5Rj6PgTxzMTmLvB6ES4Q89TUsJXCi6WX1zLys82td7bj"
TWO_CLUSTERS = """pub use state::*;
#[cfg(not(feature = "mainnet"))] // devnet
declare_id!("4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS");
#[program]
#[cfg(feature = "mainnet")]
declare_id!("5Rj6PgTxzMTmLvB6ES4Q89TUsJXCi6WX1zLys82td7bj");
"""


class FakeSbfBinary:
    """Bytes laid out like an SBPF ELF: ids as 32-byte data, ids' words as immediates."""

    def __init__(self) -> None:
        self.data = bytearray(64)
        self.code = bytearray()

    def with_data_copy(self, address: str) -> "FakeSbfBinary":
        """Add the id as data; example: FakeSbfBinary().with_data_copy(DEVNET)."""
        self.data += program_ids.id_bytes(address)
        return self

    def with_immediates(self, address: str, words: range = range(8)) -> "FakeSbfBinary":
        """Add instructions whose immediates are the id's words; example: .with_immediates(DEVNET)."""
        key = program_ids.id_bytes(address)
        for word in words:
            self.code += b"\xb7\x01\x00\x00" + key[4 * word : 4 * word + 4]
        return self

    def build(self) -> bytes:
        """Data padded to 8 bytes, then code; example: FakeSbfBinary().build()."""
        padding = bytes(-len(self.data) % 8)
        return bytes(self.data) + padding + bytes(self.code) + bytes(8)


class IdLookupTests(unittest.TestCase):
    def test_base58_addresses_decode_to_32_bytes(self) -> None:
        self.assertEqual(program_ids.id_bytes("1" * 32), bytes(32))
        self.assertEqual(len(program_ids.id_bytes(DEVNET)), 32)
        with self.assertRaisesRegex(ValueError, "'0', expected base58"):
            program_ids.id_bytes("0" * 32)
        with self.assertRaisesRegex(ValueError, "decodes to 3 bytes, expected 32"):
            program_ids.id_bytes("abc")

    def test_the_line_before_a_declaration_names_its_cluster(self) -> None:
        self.assertEqual(program_ids.cluster_of('#[cfg(feature = "mainnet")]'), "mainnet")
        self.assertEqual(program_ids.cluster_of('#[cfg(not(feature = "mainnet"))] // x'), "devnet")
        self.assertEqual(program_ids.cluster_of("pub use state::*;"), "devnet")

    def test_ids_are_read_per_cluster(self) -> None:
        self.assertEqual(
            program_ids.declared_ids(TWO_CLUSTERS), {"devnet": DEVNET, "mainnet": OTHER}
        )
        single = 'use x;\ndeclare_id!("4NhZzw5WCuyMVzAijr2o8B3j4zPMQeKG6Ywx8C2vHYjS");\n'
        self.assertEqual(program_ids.declared_ids(single), {"devnet": DEVNET})

    def test_a_missing_cluster_is_named(self) -> None:
        with tempfile.TemporaryDirectory(prefix="mintbeam-ids-test-") as folder:
            source = pathlib.Path(folder, "programs/only_devnet/src")
            source.mkdir(parents=True)
            (source / "lib.rs").write_text(f'declare_id!("{DEVNET}");\n')
            root = pathlib.Path(folder)
            self.assertEqual(program_ids.declared("only_devnet", "devnet", root), DEVNET)
            with self.assertRaisesRegex(ValueError, r"\['devnet'\], expected one for mainnet"):
                program_ids.declared("only_devnet", "mainnet", root)

    def test_the_devnet_ids_match_anchor_toml(self) -> None:
        anchor = tomllib.loads((ROOT / "Anchor.toml").read_text())["programs"]["localnet"]
        for program in ("mintbeam_feeds", "mintbeam_predict"):
            self.assertEqual(program_ids.declared(program, "devnet"), anchor[program])
        self.assertNotEqual(
            program_ids.declared("mintbeam_feeds", "mainnet"), anchor["mintbeam_feeds"]
        )


class ElfCheckTests(unittest.TestCase):
    def test_immediate_words_are_counted_at_immediate_offsets_only(self) -> None:
        elf = FakeSbfBinary().with_immediates(DEVNET).build()
        self.assertEqual(program_ids.immediate_words(elf, program_ids.id_bytes(DEVNET)), [1] * 8)
        self.assertEqual(program_ids.immediate_words(elf, program_ids.id_bytes(OTHER)), [0] * 8)
        shifted = bytes(4) + elf
        self.assertEqual(program_ids.immediate_words(shifted, program_ids.id_bytes(DEVNET)), [0] * 8)

    def test_a_binary_with_its_own_id_only_passes(self) -> None:
        elf = FakeSbfBinary().with_data_copy(DEVNET).with_immediates(DEVNET).build()
        summary = program_ids.check_elf(elf, DEVNET, [OTHER])
        self.assertIn(f"declares {DEVNET} (data copies 1,", summary)

    def test_a_binary_without_the_expected_id_is_refused(self) -> None:
        elf = FakeSbfBinary().with_data_copy(OTHER).build()
        with self.assertRaisesRegex(ValueError, f"no copy of {DEVNET}"):
            program_ids.check_elf(elf, DEVNET, [])

    def test_another_id_in_data_or_in_code_is_refused(self) -> None:
        in_data = FakeSbfBinary().with_data_copy(DEVNET).with_data_copy(OTHER).build()
        with self.assertRaisesRegex(ValueError, f"carries {OTHER} \\(1 data copies"):
            program_ids.check_elf(in_data, DEVNET, [OTHER])
        in_code = FakeSbfBinary().with_data_copy(DEVNET).with_immediates(OTHER).build()
        with self.assertRaisesRegex(ValueError, f"expected only {DEVNET}"):
            program_ids.check_elf(in_code, DEVNET, [OTHER])

    def test_a_stray_word_of_another_id_is_not_its_presence(self) -> None:
        elf = FakeSbfBinary().with_data_copy(DEVNET).with_immediates(OTHER, range(3)).build()
        self.assertIn("none of", program_ids.check_elf(elf, DEVNET, [OTHER]))

    def test_the_program_check_uses_the_ids_lib_rs_declares(self) -> None:
        elf = FakeSbfBinary().with_data_copy(DEVNET).with_immediates(DEVNET).build()
        with tempfile.NamedTemporaryFile(suffix=".so") as binary:
            pathlib.Path(binary.name).write_bytes(elf)
            path = pathlib.Path(binary.name)
            self.assertIn(DEVNET, program_ids.check_program_elf(path, "mintbeam_feeds", "devnet"))
            with self.assertRaisesRegex(ValueError, "no copy of"):
                program_ids.check_program_elf(path, "mintbeam_feeds", "mainnet")

    def test_the_mock_oracle_id_is_read_from_its_source(self) -> None:
        self.assertEqual(program_ids.mock_oracle_id(), "DYGJP3EVWVxWyDAmvGQ3fmHgTBaAuCzqYPtDZJJzX6jG")

    def test_a_binary_carrying_the_mock_oracle_is_refused(self) -> None:
        mock = program_ids.mock_oracle_id()
        elf = FakeSbfBinary().with_data_copy(DEVNET).with_immediates(DEVNET).with_data_copy(mock).build()
        with tempfile.NamedTemporaryFile(suffix=".so") as binary:
            pathlib.Path(binary.name).write_bytes(elf)
            with self.assertRaisesRegex(ValueError, f"carries {mock} \\(1 data copies"):
                program_ids.check_program_elf(pathlib.Path(binary.name), "mintbeam_feeds", "devnet")

    def test_the_command_line_names_its_shape(self) -> None:
        self.assertEqual(program_ids.run(["declared", "mintbeam_feeds", "devnet"]), DEVNET)
        with self.assertRaisesRegex(ValueError, "'testnet'.*expected declared <program>"):
            program_ids.run(["declared", "mintbeam_feeds", "testnet"])


if __name__ == "__main__":
    unittest.main()
