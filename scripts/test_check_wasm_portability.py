"""Exercise the WASM portability guard through its command-line interface."""

import json
import os
from unittest.mock import patch
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("check_wasm_portability.py")
HARD_GATE_CRATES = ("kiana-json", "kiana-telemetry")
MIGRATION_CRATES = (
    "kiana-ai",
    "kiana-agent-core",
    "kiana-session-core",
    "kiana-protocol",
    "kiana-pm-core",
    "kiana-sdk",
)
CORE_CRATES = HARD_GATE_CRATES + MIGRATION_CRATES


class CheckWasmPortabilityTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        members = ",\n".join(f'    "crates/{crate}"' for crate in CORE_CRATES)
        (self.root / "Cargo.toml").write_text(
            f"[workspace]\nmembers = [\n{members}\n]\n\n"
            "[workspace.dependencies]\n"
            'native-db = { package = "rusqlite", version = "0.41" }\n',
            encoding="utf-8",
        )
        for crate in CORE_CRATES:
            self.write_manifest(crate, '[dependencies]\nserde = "1"\n')

    def write_manifest(self, crate, dependencies):
        manifest = self.root / "crates" / crate / "Cargo.toml"
        manifest.parent.mkdir(parents=True, exist_ok=True)
        manifest.write_text(
            f'[package]\nname = "{crate}"\nversion = "0.1.0"\n\n{dependencies}',
            encoding="utf-8",
        )

    def run_guard(self, *options, expected_status=0):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root), *options],
            capture_output=True,
            check=False,
            encoding="utf-8",
        )
        self.assertEqual(result.returncode, expected_status, result.stdout + result.stderr)
        return result.stdout

    def report(self, *options, expected_status=0):
        report = json.loads(self.run_guard("--json", *options, expected_status=expected_status))
        self.assertEqual(report["ok"], expected_status == 0)
        rows = {row["name"]: row for row in report["crates"]}
        self.assertCountEqual([row["name"] for row in report["crates"]], CORE_CRATES)
        return report, rows

    @unittest.skipIf(os.name == "nt", "uses an executable shell fixture")
    def test_actual_check_failure_blocks_even_when_manifests_are_clean(self):
        cargo = self.root / "cargo"
        cargo.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\" > args\nexit 27\n", encoding="utf-8")
        cargo.chmod(0o755)
        with patch.dict(os.environ, PATH=str(self.root)):
            report, _ = self.report("--compile", expected_status=1)
        args = (self.root / "args").read_text().splitlines()
        self.assertEqual(args[:4], ["check", "--locked", "--target", "wasm32-unknown-unknown"])
        self.assertEqual(args[4::2], ["-p"] * len(args[5::2]))
        self.assertTrue({"kiana-ai", "kiana-agent-core", "kiana-session-core", "kiana-protocol"} <= set(args))
        self.assertFalse(report["compile"]["ok"])
        self.assertIn("exit 27", report["errors"][0])

    def test_portable_workspace_passes_in_strict_mode(self):
        output = self.run_guard("--strict-all")

        for crate in CORE_CRATES:
            self.assertIn(crate, output)

    def test_unguarded_libc_and_rusqlite_fail_the_default_gate(self):
        self.write_manifest("kiana-json", '[dependencies]\nlibc = "0.2"\n')
        self.write_manifest("kiana-telemetry", '[dependencies]\nrusqlite = "0.41"\n')

        _, rows = self.report(expected_status=1)

        for crate, dependency in zip(HARD_GATE_CRATES, ("libc", "rusqlite")):
            with self.subTest(crate=crate):
                self.assertTrue(rows[crate]["enforced"])
                self.assertEqual(rows[crate]["status"], "fail")
                self.assertEqual(
                    rows[crate]["blockers"], [{"dependency": dependency, "alias": dependency}]
                )

    def test_all_migration_crates_warn_by_default_and_fail_in_strict_mode(self):
        for crate in MIGRATION_CRATES:
            self.write_manifest(crate, '[dependencies]\nlibc = "0.2"\n')

        default_report, default_rows = self.report()
        strict_report, strict_rows = self.report("--strict-all", expected_status=1)

        self.assertFalse(default_report["strict_all"])
        self.assertTrue(strict_report["strict_all"])
        for crate in MIGRATION_CRATES:
            with self.subTest(crate=crate):
                self.assertFalse(default_rows[crate]["enforced"])
                self.assertEqual(default_rows[crate]["status"], "warning")
                self.assertTrue(strict_rows[crate]["enforced"])
                self.assertEqual(strict_rows[crate]["status"], "fail")
                self.assertEqual(strict_rows[crate]["blockers"], default_rows[crate]["blockers"])

    def test_native_target_dependencies_are_excluded(self):
        self.write_manifest(
            "kiana-json",
            "[target.'cfg(not(target_arch = \"wasm32\"))'.dependencies]\n"
            'libc = "0.2"\n'
            "[target.'cfg(unix)'.dependencies]\n"
            'nix = "0.30"\n'
            "[target.'cfg(windows)'.dependencies]\n"
            'rusqlite = "0.41"\n',
        )

        _, rows = self.report("--strict-all")

        self.assertEqual(rows["kiana-json"]["blockers"], [])

    def test_dev_and_build_dependencies_are_excluded(self):
        self.write_manifest(
            "kiana-telemetry",
            '[dev-dependencies]\nlibc = "0.2"\n'
            '[build-dependencies]\nrusqlite = "0.41"\n',
        )

        _, rows = self.report("--strict-all")

        self.assertEqual(rows["kiana-telemetry"]["blockers"], [])

    def test_json_reports_aliased_packages_and_manifest_paths(self):
        self.write_manifest(
            "kiana-ai",
            '[dependencies]\n'
            'native-db.workspace = true\n'
            '[dependencies.native-fs]\npackage = "notify"\nversion = "8"\n',
        )

        report, rows = self.report()

        self.assertEqual(report["errors"], [])
        self.assertEqual(rows["kiana-ai"]["manifest"], "crates/kiana-ai/Cargo.toml")
        self.assertCountEqual(
            rows["kiana-ai"]["blockers"],
            [
                {"dependency": "rusqlite", "alias": "native-db"},
                {"dependency": "notify", "alias": "native-fs"},
            ],
        )
        self.assertEqual(rows["kiana-json"]["status"], "pass")
        self.assertEqual(rows["kiana-json"]["blockers"], [])


if __name__ == "__main__":
    unittest.main()
