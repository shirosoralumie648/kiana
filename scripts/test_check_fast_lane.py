"""The fast lane must not discover the real build test; CI must run it explicitly."""

import ast
import fnmatch
import json
from pathlib import Path
import unittest
from unittest import mock

import precheck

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

    def test_priority_only_changes_submission_order(self):
        checks = json.loads((ROOT / "scripts/precheck.json").read_text(encoding="utf-8"))["checks"]
        env = next(item for item in checks if "scripts/check_settings_lists.py" in item["run"])
        suite = next(item for item in checks if "test_check_*.py" in item["run"])
        other = dict(name="其他", tier=precheck.FAST, run=["unused"])
        compile_item = dict(name="编译", tier=precheck.COMPILE, run=["unused"])
        picked = [(other, ["a"]), (env, ["b"]), (other, ["c"]), (suite, ["d"]), (compile_item, ["e"])]
        started, lines = [], []

        def run(item, files, root):
            started.extend(files)
            status = {"c": precheck.SKIPPED, "d": precheck.FAIL}.get(files[0], precheck.PASS)
            return dict(status=status, output="diagnostic", seconds=0)

        blobs = {path: path.upper() for path in "abcde"}
        with mock.patch.object(precheck.os, "cpu_count", return_value=1), \
                mock.patch.object(precheck, "checked_tree", return_value="tree"), \
                mock.patch.object(precheck, "worktree_blobs", return_value=blobs), \
                mock.patch.object(precheck, "run_one", side_effect=run), \
                mock.patch.object(precheck, "save_receipt") as save:
            results = precheck.execute(picked, ROOT, say=lines.append)
        self.assertEqual(started, list("bdac"))
        self.assertEqual([r["name"] for r in results], [item["name"] for item, _ in picked[:-1]])
        self.assertEqual([r["blobs"] for r in results], [{p: blobs[p]} for p in "abcd"])
        self.assertEqual([r["status"] for r in results], [precheck.PASS, precheck.PASS, precheck.SKIPPED, precheck.FAIL])
        self.assertTrue(all(r["tree"] == "tree" for r in results))
        self.assertEqual([line.strip()[0] for line in lines[:4]], ["✓", "✓", "–", "✗"])
        save.assert_called_once_with(results, ROOT)

    def test_summary_never_infers_a_tree_from_partial_or_mixed_receipts(self):
        private = "/private/path"
        bound = dict(tree="a" * 64, status=precheck.PASS, name=private, run=[private])
        skipped = dict(status=precheck.SKIPPED)
        for second in [skipped, dict(skipped, tree="b" * 64), dict(skipped, tree=private)]:
            self.assertEqual(precheck.fast_summary([bound, second], 1, private),
                             "快检回执 python3 scripts/precheck.py --fast scope=changes base=unknown "
                             "tree=unbound pass=1 fail=0 skipped=1 seconds=1")
        self.assertIn("tree=" + "a" * 64, precheck.fast_summary([bound], 1, "none"))

    def test_manual_fast_checks_resolve_a_missing_base_only_once(self):
        with mock.patch.object(precheck.devloop, "fork_point", return_value="") as fork, \
                mock.patch.object(precheck.devloop, "git", return_value=""):
            self.assertEqual(precheck.fast_scope(ROOT, [], None), ([], "none"))
            fork.assert_called_once_with(ROOT)

    def test_summary_stays_unbound_if_tree_changes_during_fast_checks(self):
        picked = [(dict(name="test", run=["test"], tier=precheck.FAST), [])]
        result = dict(status=precheck.SKIPPED, seconds=0, output="missing tool")
        with mock.patch.object(precheck, "checked_tree", side_effect=["a" * 40, "b" * 40]), \
                mock.patch.object(precheck, "run_one", return_value=result), \
                mock.patch.object(precheck, "save_receipt"):
            results = precheck.execute(picked, ROOT, say=lambda _: None)
        self.assertIn("tree=unbound pass=0 fail=0 skipped=1", precheck.fast_summary(results, 0, "none"))

    def test_manual_fast_summary_omits_a_moving_base(self):
        with mock.patch.object(precheck.devloop, "git", side_effect=["a" * 40, "b" * 40]), \
                mock.patch.object(precheck.devloop, "changed_files", return_value=["f"]) as changed:
            self.assertEqual(precheck.fast_scope(ROOT, [], "topic"), (["f"], "unknown"))
            changed.assert_called_once_with(ROOT, "topic")
