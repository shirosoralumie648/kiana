"""scripts/check_work_entry_matrix.py 的坏代码回归测试。"""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("check_work_entry_matrix.py")
PLAN = Path(__file__).with_name("check_work_entry_matrix.py").parents[1] / "docs/wiki/reference/work-command-matrix.md"


class WorkEntryMatrixTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.plan = self.root / "plan.md"
        self.plan.write_text(PLAN.read_text(encoding="utf-8"), encoding="utf-8")

    def write_json(self, name, value):
        path = self.root / name
        path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")
        return path

    def run_cli(self, *options):
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--plan", "wp15", *options],
            capture_output=True, check=False, encoding="utf-8",
        )

    def test_valid_governance_and_manifest_pass(self):
        result = self.run_cli("--governance", "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("12 D3A objects verified", result.stdout)
        manifest = self.write_json("manifest.json", {"schema_version": 3})
        result = self.run_cli("--manifest", str(manifest), "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("37 rows verified", result.stdout)

    def test_missing_governance_section_fails(self):
        original = self.plan.read_text(encoding="utf-8")
        without_criteria = "\n".join(
            line for line in original.splitlines() if "**通过判据** 12 项逐一有登记" not in line)
        self.plan.write_text(without_criteria + "\n", encoding="utf-8")
        result = self.run_cli("--governance", "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing WP15-AC35 governance registrations", result.stderr)

    def test_removed_matrix_row_and_bad_state_fail(self):
        manifest = self.write_json("manifest.json", {"schema_version": 3})
        original = self.plan.read_text(encoding="utf-8")
        without_row = "\n".join(
            line for line in original.splitlines() if not line.startswith("| M30-P01 |"))
        self.plan.write_text(without_row + "\n", encoding="utf-8")
        result = self.run_cli("--manifest", str(manifest), "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertIn("entry matrix IDs", result.stderr)
        self.assertIn("M30-P01", result.stderr)

        bad_state = original.replace("| S1 | 已接入 AC01/AC02 |", "| S1 | 坏状态 |", 1)
        self.assertNotEqual(bad_state, original)
        self.plan.write_text(bad_state, encoding="utf-8")
        result = self.run_cli("--manifest", str(manifest), "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertIn("unknown TUI state", result.stderr)

    def test_bad_manifest_version_and_json_fail(self):
        old = self.write_json("old.json", {"schema_version": 2})
        result = self.run_cli("--manifest", str(old), "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertIn("expected a v3 protocol manifest", result.stderr)

        malformed = self.write_json("malformed.json", "{bad json")
        result = self.run_cli("--manifest", str(malformed), "--plan-file", str(self.plan))
        self.assertEqual(result.returncode, 1)
        self.assertIn("WP15 entry matrix:", result.stderr)


if __name__ == "__main__":
    unittest.main()
