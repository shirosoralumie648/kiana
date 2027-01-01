"""Offline validation of evidence and coverage; no model calls."""

import hashlib
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "work_flow_report", Path(__file__).resolve().parents[1] / "suites/work-flow/report.py"
)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class ReportTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        task = self.root / "example"
        task.mkdir()
        (task / "starter").mkdir()
        for name in ("goal.md", "user.md", "events.jsonl"):
            (task / name).write_text("example", encoding="utf-8")
        self.manifest = self.root / "manifest.json"
        self.manifest.write_text(
            json.dumps(
                {
                    "version": 1,
                    "tasks": [
                        {
                            "id": "example",
                            "goal": "goal.md",
                            "starter": "starter",
                            "user": "user.md",
                            "events": "events.jsonl",
                            "private_sha256": "0" * 64,
                        }
                    ],
                }
            )
        )
        self.runs = self.root / "runs.json"
        self.evidence = self.root / "evidence"
        self.evidence.mkdir()
        (self.evidence / "run.txt").write_bytes(b"evidence")
        self.record = {
            "task": "example",
            "strategy": "agent",
            "repeat": 1,
            "success": True,
            "cost": 1,
            "seconds": 2,
            "questions": 0,
            "stages": {"planning": 1},
            "evidence": "run.txt",
            "sha256": hashlib.sha256(b"evidence").hexdigest(),
        }

    def run_report(self, records):
        self.runs.write_text(json.dumps({"version": 1, "runs": records}))
        return MODULE.report(self.manifest, self.runs, self.evidence)

    def matrix(self, size):
        template = json.loads(self.manifest.read_text())["tasks"][0]
        tasks, records = [], []
        for index in range(size):
            task = f"task{index}"
            shutil.copytree(self.root / "example", self.root / task)
            tasks.append(dict(template, id=task))
            for arm, strategy in enumerate(("agent", "work", "delegated")):
                for repeat in range(1, 4):
                    name = f"{task}-{strategy}-{repeat}"
                    (self.evidence / name).write_text(name)
                    records.append(
                        dict(
                            self.record,
                            task=task,
                            strategy=strategy,
                            repeat=repeat,
                            success=arm != 0 or repeat != 3,
                            cost=arm * repeat,
                            seconds=9 - arm,
                            questions=index * arm,
                            evidence=name,
                            sha256=hashlib.sha256(name.encode()).hexdigest(),
                        )
                    )
        self.manifest.write_text(json.dumps({"version": 1, "tasks": tasks}))
        return records

    def test_pairs_use_tasks_not_repeats(self):
        records = self.matrix(2)
        result = self.run_report(records[::-1])
        self.assertEqual(result["sources"]["runs_sha256"], hashlib.sha256(self.runs.read_bytes()).hexdigest())
        self.assertEqual(result["comparison"], "看不出差别")
        first, second, third = result["pairs"]
        self.assertEqual((first["left"], first["right"]), ("work", "agent"))
        self.assertEqual(first["included"], ["task0", "task1"])
        self.assertEqual(first["metrics"]["stable_success"]["mean_difference"], 1)
        self.assertEqual(first["metrics"]["cost"]["paired_bootstrap_95"], [2, 2])
        self.assertEqual(first["metrics"]["questions"]["paired_bootstrap_95"], [0, 1])
        self.assertEqual(second["metrics"]["seconds"]["mean_difference"], -2)
        self.assertEqual(third["metrics"]["stable_success"]["mean_difference"], 0)
        self.assertEqual(result["pairs"], self.run_report(records)["pairs"])

    def test_missing_repeat_excludes_only_affected_pairs(self):
        records = self.matrix(2)
        first, second, third = self.run_report(records[:-1])["pairs"]
        self.assertEqual(len(first["included"]), 2)
        for pair in (second, third):
            self.assertEqual(pair["excluded"], ["task1"])
            self.assertIsNone(pair["metrics"]["cost"]["paired_bootstrap_95"])
            self.assertEqual(pair["metrics"]["cost"]["conclusion"], "看不出差别")

    def test_full_matrix_is_descriptive(self):
        result = self.run_report(self.matrix(6))
        self.assertEqual(result["comparison"], "仅描述登记数据")
        metrics = result["pairs"][2]["metrics"]
        self.assertEqual(metrics["stable_success"]["conclusion"], "看不出差别")
        self.assertEqual(metrics["seconds"]["conclusion"], "区间低于零")

    def test_duplicate_fields_and_empty_evidence(self):
        self.runs.write_text('{"version":1,"runs":[],"runs":[]}')
        with self.assertRaisesRegex(ValueError, "duplicate"):
            MODULE.report(self.manifest, self.runs, self.evidence)
        (self.evidence / "run.txt").write_bytes(b"")
        with self.assertRaises(ValueError):
            self.run_report([dict(self.record, sha256=hashlib.sha256(b"").hexdigest())])

    def test_run_identity_and_cli(self):
        first, second = self.matrix(1)[:2]
        with self.assertRaisesRegex(ValueError, "duplicate run_id"):
            self.run_report([dict(first, run_id="one"), dict(second, run_id="one")])
        self.run_report([dict(first, run_id="one", extra="omit")])
        cmd = [sys.executable, MODULE.__file__, self.manifest, self.runs, self.evidence]
        result = json.loads(subprocess.check_output(cmd))
        row = result["groups"][0]["runs"][0]
        self.assertEqual(row["run_id"], "one")
        self.assertNotIn("extra", row)
        self.assertIsNone(result["pairs"][0]["metrics"]["cost"]["mean_difference"])
        (self.evidence / first["evidence"]).write_bytes(b"changed")
        failed = subprocess.run(cmd, capture_output=True)
        self.assertEqual(failed.returncode, 1)
        self.assertEqual(failed.stdout, b"")

    def test_incomplete_is_not_stable(self):
        result = self.run_report([self.record])
        self.assertIsNone(result["groups"][0]["stable_success"])
        self.assertEqual(result["groups"][0]["missing"], [2, 3])

    def test_complete_and_evidence_tampering(self):
        records = []
        for i in (1, 2, 3):
            content = f"evidence {i}".encode()
            name = f"run{i}.txt"
            (self.evidence / name).write_bytes(content)
            records.append(dict(self.record, repeat=i, evidence=name, sha256=hashlib.sha256(content).hexdigest()))
        self.assertTrue(self.run_report(records)["groups"][0]["stable_success"])
        (self.evidence / "run1.txt").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.run_report(records)

    def test_missing_and_duplicate_rejected(self):
        with self.assertRaises(ValueError):
            self.run_report([dict(self.record, evidence="missing")])
        with self.assertRaises(ValueError):
            self.run_report([self.record, self.record])
        with self.assertRaises(ValueError):
            self.run_report([dict(self.record, evidence="../manifest.json")])
        with self.assertRaises(ValueError):
            self.run_report([self.record, dict(self.record, repeat=2)])
        (self.evidence / "copy.txt").write_bytes(b"evidence")
        with self.assertRaises(ValueError):
            self.run_report([self.record, dict(self.record, repeat=2, evidence="copy.txt")])


if __name__ == "__main__":
    unittest.main()
