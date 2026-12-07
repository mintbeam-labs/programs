"""Exercise project pin guards with named fake executables; run with unittest."""

import pathlib
import shlex
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
PIN_SCRIPT = ROOT / "scripts/toolchain.sh"


class FakeToolchain:
    """Temporary installed tools without touching a real toolchain or configuration."""

    def __init__(self, root: pathlib.Path) -> None:
        self.root = root
        self.bin = root / "bin"
        self.bin.mkdir()
        versions: dict[str, str] = {
            "solana": "solana-cli 4.5.0-rc.1 (src:fake)",
            "anchor": "anchor-cli 1.2.2",
            "cargo-build-sbf": "cargo-build-sbf 4.6.0\\nDefault platform-tools: v1.58",
        }
        for name, version in versions.items():
            executable = self.bin / name
            executable.write_text(f"#!/bin/sh\nprintf '{version}\\n'\n")
            executable.chmod(0o755)

    def run(self, command: str, shell: str = "sh") -> subprocess.CompletedProcess[str]:
        """Run a guard using fake tools; example: fake.run("check_pins")."""
        prefix = f". {shlex.quote(str(PIN_SCRIPT))}; "
        prefix += f"SOLANA_BIN={shlex.quote(str(self.bin))}; SBF_BIN=$SOLANA_BIN; "
        prefix += 'ANCHOR="$SOLANA_BIN/anchor"; '
        return subprocess.run(
            [shell, "-c", prefix + command], cwd=ROOT, text=True, capture_output=True
        )


class ToolchainTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory(prefix="mintbeam-toolchain-test-")
        self.addCleanup(self.directory.cleanup)
        self.fake = FakeToolchain(pathlib.Path(self.directory.name))

    def test_installed_tools_are_accepted(self) -> None:
        result = self.fake.run("require_pinned_tools; check_pins")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "")

    def test_wrong_executable_at_pinned_path_is_rejected(self) -> None:
        (self.fake.bin / "anchor").write_text(
            "#!/bin/sh\nprintf 'anchor-cli 9.9.9\\n'\n"
        )
        result = self.fake.run("check_pins")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(
            "reports 'anchor-cli 9.9.9', expected 'anchor-cli 1.2.2'", result.stderr
        )

    def test_version_suffix_is_accepted_when_sourced_by_zsh(self) -> None:
        if not pathlib.Path("/bin/zsh").exists():
            self.skipTest("zsh is not installed")
        result = self.fake.run("require_pinned_tools; check_pins", "/bin/zsh")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_versions_name_the_install_source(self) -> None:
        for name, source in (
            ("solana", "anza-xyz/agave"),
            ("anchor", "otter-sec/anchor"),
        ):
            with self.subTest(tool=name):
                executable = self.fake.bin / name
                executable.chmod(0o644)
                result = self.fake.run("require_pinned_tools")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(source, result.stderr)
                executable.chmod(0o755)

    def test_missing_builder_names_pinned_version(self) -> None:
        (self.fake.bin / "cargo-build-sbf").unlink()
        result = self.fake.run("require_pinned_tools")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cargo-build-sbf 4.6.0 missing", result.stderr)

    def test_pin_drift_is_rejected(self) -> None:
        for assignment in ("RUST_VERSION=0.0.0", "ANCHOR_VERSION=0.0.0"):
            with self.subTest(assignment=assignment):
                result = self.fake.run(f"{assignment}; check_pins")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("0.0.0", result.stderr)

    def test_platform_tools_drift_is_rejected(self) -> None:
        result = self.fake.run("PLATFORM_TOOLS_VERSION=v0; check_pins")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("platform-tools v0", result.stderr)


if __name__ == "__main__":
    unittest.main()
