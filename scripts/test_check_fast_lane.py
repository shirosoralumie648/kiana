"""The fast lane must not discover the real build test; CI must run it explicitly."""

import ast
import fnmatch
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parent.parent
SUITE = "test_lane_compile.py"


class FastLaneWiring(unittest.TestCase):
    def test_build_suite_is_only_in_compile_tier(self):
        checks = json.loads((ROOT / "scripts/precheck.json").read_text(encoding="utf-8"))["checks"]
        suites = [item for item in checks if SUITE in item["run"]]
        self.assertEqual(len(suites), 1)
        self.assertEqual(suites[0]["tier"], "编译")
        for item in checks:
            if item["tier"] == "快" and "discover" in item["run"]:
                args = item["run"]
                pattern = args[args.index("-p") + 1] if "-p" in args else "test*.py"
                self.assertFalse(fnmatch.fnmatch(SUITE, pattern), item["name"])

    def test_gate_explicitly_runs_full_suite_and_cannot_skip_missing_cargo(self):
        workflow = (ROOT / ".github/workflows/gate-check.yml").read_text(encoding="utf-8")
        step = workflow.split("      - name: Test worktree build reuse with real builds\n", 1)[1]
        step = step.split("\n      - ", 1)[0]
        self.assertIn("run: python3 -B -m unittest discover -s scripts -p 'test_lane_compile.py' -v", step)
        self.assertNotIn("if:", step)
        self.assertNotIn("continue-on-error", step)
        tree = ast.parse((ROOT / "scripts" / SUITE).read_text(encoding="utf-8"))
        lane = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "Lane")
        self.assertEqual(lane.decorator_list, [])
