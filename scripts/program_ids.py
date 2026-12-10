"""The program id each cluster gets, read from the source, and checked inside a built ELF.

`programs/<program>/src/lib.rs` declares the ids: a `declare_id!` under
`#[cfg(feature = "mainnet")]` is mainnet's; one under `#[cfg(not(feature = "mainnet"))]`,
or with no cfg at all, is devnet's. The deploy scripts ask this file which id to expect and
whether the binary they are about to send carries it and no other declared id.

An SBPF binary holds its id twice over: one 32-byte copy in its data, and the id's 4-byte
words as instruction immediates (the compiler inlines the entrypoint's id comparison). Two
mainnet builds that differ only in their id differ exactly in those bytes (checked
2026-12-10), so both forms are searched for the ids that must be absent. The test-only mock
oracle's id is one of them: a build with `mock-oracle` compares price owners against it, so
its absence shows the binary was built without the feature (audit F-11).

Usage: python3 scripts/program_ids.py declared <program> <devnet|mainnet>
       python3 scripts/program_ids.py check-elf <elf> <program> <devnet|mainnet>
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
CLUSTERS = ("devnet", "mainnet")
DECLARE = re.compile(r'^declare_id!\("([1-9A-HJ-NP-Za-km-z]+)"\);$')
CFG_CLUSTER = {
    '#[cfg(feature = "mainnet")]': "mainnet",
    '#[cfg(not(feature = "mainnet"))]': "devnet",
}
MOCK_ORACLE_SOURCE = "tests/mock_oracle/src/lib.rs"
USAGE = "declared <program> <devnet|mainnet> | check-elf <elf> <program> <devnet|mainnet>"


def id_bytes(text: str) -> bytes:
    """The 32 bytes of a base58 address; example: id_bytes("1" * 32) == bytes(32)."""
    number = 0
    for char in text:
        if char not in BASE58:
            raise ValueError(f"address {text!r} has {char!r}, expected base58 characters")
        number = number * 58 + BASE58.index(char)
    zeros = len(text) - len(text.lstrip("1"))
    raw = number.to_bytes((number.bit_length() + 7) // 8, "big") if number else b""
    if zeros + len(raw) != 32:
        raise ValueError(f"address {text!r} decodes to {zeros + len(raw)} bytes, expected 32")
    return bytes(zeros) + raw


def cluster_of(attribute: str) -> str:
    """Cluster named by the line before a declare_id!; example: cluster_of("") == "devnet"."""
    for cfg, cluster in CFG_CLUSTER.items():
        if attribute.startswith(cfg):
            return cluster
    return "devnet"


def declared_ids(source: str) -> dict[str, str]:
    """Ids a lib.rs text declares, by cluster; example: declared_ids(text)["mainnet"]."""
    ids: dict[str, str] = {}
    previous = ""
    for line in source.splitlines():
        found = DECLARE.match(line.strip())
        if found:
            ids[cluster_of(previous.strip())] = found.group(1)
        previous = line
    return ids


def program_ids(program: str, root: pathlib.Path = ROOT) -> dict[str, str]:
    """Ids programs/<program>/src/lib.rs declares; example: program_ids("mintbeam_predict")."""
    return declared_ids((root / "programs" / program / "src/lib.rs").read_text())


def declared(program: str, cluster: str, root: pathlib.Path = ROOT) -> str:
    """Id `program` declares for `cluster`; example: declared("mintbeam_feeds", "devnet")."""
    ids = program_ids(program, root)
    if cluster not in ids:
        raise ValueError(f"{program} declares ids for {sorted(ids)}, expected one for {cluster}")
    return ids[cluster]


def immediate_words(elf: bytes, key: bytes) -> list[int]:
    """How often each 4-byte word of `key` is an instruction immediate (offset % 8 == 4).

    Example: immediate_words(elf, id_bytes(address)) == [16, 17, 12, 13, 12, 13, 12, 13].
    """
    words = [key[at : at + 4] for at in range(0, 32, 4)]
    immediates = [elf[at : at + 4] for at in range(4, len(elf) - 3, 8)]
    return [immediates.count(word) for word in words]


def check_elf(elf: bytes, expected: str, absent: list[str]) -> str:
    """Refuse unless `elf` carries `expected` and none of `absent`; returns a summary.

    Example: check_elf(path.read_bytes(), mainnet_id, [devnet_id]).
    """
    copies = elf.count(id_bytes(expected))
    if copies < 1:
        raise ValueError(f"binary carries no copy of {expected}, expected its declared id")
    for other in absent:
        data, code = elf.count(id_bytes(other)), immediate_words(elf, id_bytes(other))
        if data or min(code) > 0:
            raise ValueError(
                f"binary carries {other} ({data} data copies, immediates {code}), "
                f"expected only {expected}"
            )
    words = immediate_words(elf, id_bytes(expected))
    return f"declares {expected} (data copies {copies}, words in code {words}), none of {absent}"


def mock_oracle_id(root: pathlib.Path = ROOT) -> str:
    """The id of the test-only mock oracle, which no release binary may carry.

    Example: mock_oracle_id() == "DYGJP3EVWVxWyDAmvGQ3fmHgTBaAuCzqYPtDZJJzX6jG".
    """
    ids = set(declared_ids((root / MOCK_ORACLE_SOURCE).read_text()).values())
    if len(ids) != 1:
        raise ValueError(f"{MOCK_ORACLE_SOURCE} declares {sorted(ids)}, expected one id")
    return ids.pop()


def check_program_elf(path: pathlib.Path, program: str, cluster: str) -> str:
    """check_elf against lib.rs and the mock oracle; example: check_program_elf(so, "mintbeam_feeds", "mainnet")."""
    expected = declared(program, cluster)
    others = [address for address in program_ids(program).values() if address != expected]
    summary = check_elf(path.read_bytes(), expected, others + [mock_oracle_id()])
    return f"{summary}, the last being the test-only mock oracle"


def run(arguments: list[str]) -> str:
    """The command line; example: run(["declared", "mintbeam_feeds", "mainnet"])."""
    match arguments:
        case ["declared", program, cluster] if cluster in CLUSTERS:
            return declared(program, cluster)
        case ["check-elf", elf, program, cluster] if cluster in CLUSTERS:
            return check_program_elf(pathlib.Path(elf), program, cluster)
    raise ValueError(f"arguments {arguments}, expected {USAGE}")


if __name__ == "__main__":
    try:
        print(run(sys.argv[1:]))
    except (OSError, ValueError) as error:
        print(f"program_ids: {error}", file=sys.stderr)
        sys.exit(1)
