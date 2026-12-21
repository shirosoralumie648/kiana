"""Checks for the reviewed-unused ratchet and its command-line interface."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("report_unused.py")


class AllowlistCheck(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.write("Cargo.toml", '[workspace]\nmembers = ["crate"]\n')
        self.write("crate/Cargo.toml", '[package]\nname="example"\nversion="0.1.0"\n')
        self.write("crate/src/lib.rs", 'pub fn lone() {}\nimpl A { pub fn shared(&self) {} }\nimpl B { pub fn shared(&self) {} }\n')
        self.entries = [
            {"path": "crate/src/lib.rs", "name": "lone", "reason": "Published compatibility entry"},
            {"path": "crate/src/lib.rs", "name": "shared", "owner": "A", "reason": "A API"},
            {"path": "crate/src/lib.rs", "name": "shared", "owner": "B", "reason": "B API"},
        ]

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    def allow(self, entries):
        self.write("scripts/unused_allowlist.json", json.dumps({"version": 1, "entries": entries}))

    def run_check(self, *args):
        return subprocess.run([sys.executable, str(SCRIPT), "--root", str(self.root),
                               "--output", str(self.root / "report.json"), *args],
                              text=True, capture_output=True, check=False)

    def test_default_report_and_valid_check(self):
        self.assertEqual(self.run_check().returncode, 0)
        report = json.loads((self.root / "report.json").read_text())
        self.assertTrue(report["advisory"])
        self.assertEqual(len(report["candidates"]), 3)
        self.allow(self.entries)
        self.assertEqual(self.run_check("--check").returncode, 0)

    def test_rejects_new_stale_duplicate_and_ambiguous(self):
        cases = [
            (self.entries[:-1], "new candidate"),
            (self.entries + [{"path": "crate/src/lib.rs", "name": "gone", "reason": "old"}], "stale"),
            (self.entries + [self.entries[0]], "duplicate"),
            ([self.entries[0], {"path": "crate/src/lib.rs", "name": "shared", "reason": "vague"}], "ambiguous"),
            (self.entries + [{**self.entries[0], "owner": None}], "duplicate"),
        ]
        for entries, message in cases:
            with self.subTest(message=message):
                self.allow(entries)
                result = self.run_check("--check")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

    def test_rejects_invalid_fields_paths_and_missing_allowlist(self):
        self.assertNotEqual(self.run_check("--check").returncode, 0)
        for change in [{"reason": "  "}, {"path": "../crate/src/lib.rs"},
                       {"path": "crate/*/lib.rs"}, {"name": "*"},
                       {"owner": "A::*"}, {"extra": 1}]:
            with self.subTest(change=change):
                self.allow([{**self.entries[0], **change}, *self.entries[1:]])
                self.assertNotEqual(self.run_check("--check").returncode, 0)
        self.write("bad.json", '{"version":1,"entries":[],"entries":[]}')
        result = self.run_check("--check", "--allowlist", "bad.json")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("duplicate JSON key", result.stderr)

    def test_free_function_and_impl_same_name(self):
        self.write("crate/src/lib.rs", 'pub fn same() {}\nimpl A { pub fn same(&self) {} }\n')
        self.allow([
            {"path": "crate/src/lib.rs", "name": "same", "owner": None, "reason": "free API"},
            {"path": "crate/src/lib.rs", "name": "same", "owner": "A", "reason": "method API"},
        ])
        self.assertEqual(self.run_check("--check").returncode, 0)

    def test_owner_cannot_disambiguate_duplicate_impl(self):
        self.write("crate/src/lib.rs", 'impl A { pub fn same(&self) {} }\nimpl A { pub fn same(&self) {} }\n')
        self.allow([{"path": "crate/src/lib.rs", "name": "same", "owner": "A", "reason": "API"}])
        result = self.run_check("--check")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ambiguous", result.stderr)


if __name__ == "__main__":
    unittest.main()
