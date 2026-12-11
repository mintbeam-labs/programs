"""Check the keeper container's pins and secret hygiene; run with unittest."""

import pathlib
import re
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent


def from_lines(dockerfile: str) -> list[str]:
    """FROM instructions in order; example: from_lines(text)[-1] is the runtime stage."""
    return [line for line in dockerfile.splitlines() if line.startswith("FROM ")]


def toolchain_channel(toml: str) -> str:
    """Channel of rust-toolchain.toml; example: toolchain_channel(text) == "1.100.1"."""
    found = re.search(r'^channel = "([^"]+)"', toml, re.MULTILINE)
    if found is None:
        raise ValueError(f"no channel line in {toml[:80]!r}, expected 'channel = \"<version>\"'")
    return found.group(1)


def feature_arguments(dockerfile: str, features: str) -> list[str]:
    """The arguments the build's `${KEEPER_FEATURES:+...}` expands to, run by `sh` as the
    build stage's RUN does, with KEEPER_FEATURES set to `features`.

    Example: `feature_arguments(dockerfile, "mainnet") == ["--features", "mainnet"]`.
    """
    found = re.search(r"\$\{KEEPER_FEATURES:\+[^}]*\}", dockerfile)
    if found is None:
        raise ValueError("no ${KEEPER_FEATURES:+...} in the Dockerfile, expected one in the build")
    script = f'KEEPER_FEATURES="$1"; set -- {found.group(0)}; for a; do printf "%s\\n" "$a"; done'
    shown = subprocess.run(["sh", "-c", script, "sh", features], capture_output=True, text=True, check=True)
    return shown.stdout.splitlines()


class ContainerTests(unittest.TestCase):
    dockerfile = (ROOT / "Dockerfile").read_text()
    ignore = (ROOT / ".dockerignore").read_text()

    def test_build_rust_matches_the_project_toolchain(self) -> None:
        channel = toolchain_channel((ROOT / "rust-toolchain.toml").read_text())
        self.assertIn(f" rust:{channel}-", from_lines(self.dockerfile)[0])

    def test_every_stage_is_amd64_and_pinned_by_digest(self) -> None:
        for line in from_lines(self.dockerfile):
            self.assertIn("--platform=linux/amd64", line)
            self.assertRegex(line, r"@sha256:[0-9a-f]{64}")

    def test_the_runtime_stage_is_not_root(self) -> None:
        runtime = self.dockerfile.split(from_lines(self.dockerfile)[-1])[1]
        self.assertIn(":nonroot@", from_lines(self.dockerfile)[-1])
        self.assertRegex(runtime, r"(?m)^USER nonroot$")

    def test_the_build_context_is_an_allow_list_without_secrets(self) -> None:
        rules = [line for line in self.ignore.splitlines() if line and not line.startswith("#")]
        self.assertEqual(rules[0], "*")
        allowed = " ".join(rule for rule in rules if rule.startswith("!"))
        for secret in (".keys", ".env", "tests/fixtures"):
            self.assertNotIn(secret, allowed)

    def test_the_default_build_is_the_devnet_keeper_and_mainnet_is_opt_in(self) -> None:
        self.assertRegex(self.dockerfile, r'(?m)^ARG KEEPER_FEATURES=""$')
        self.assertEqual(feature_arguments(self.dockerfile, ""), [])
        self.assertEqual(feature_arguments(self.dockerfile, "mainnet"), ["--features", "mainnet"])

    def test_builds_of_both_features_take_the_target_cache_in_turn(self) -> None:
        self.assertIn("--mount=type=cache,target=/src/target,sharing=locked", self.dockerfile)

    def test_helpers_reject_what_they_cannot_read(self) -> None:
        with self.assertRaisesRegex(ValueError, "KEEPER_FEATURES"):
            feature_arguments("RUN cargo build\n", "")
        with self.assertRaisesRegex(ValueError, "no channel line"):
            toolchain_channel("[toolchain]\n")
        self.assertEqual(from_lines("RUN x\nFROM a AS b\n"), ["FROM a AS b"])


if __name__ == "__main__":
    unittest.main()
