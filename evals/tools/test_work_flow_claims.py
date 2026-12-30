"""Offline scoring and verifier transport tests, without model calls."""
import contextlib
import hashlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

TOOL = Path(__file__).resolve().parents[1] / "suites/work-flow/claims.py"
SPEC = importlib.util.spec_from_file_location("work_claims", TOOL)
claims = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(claims)
SETUP = "latest matching execution recorded status=failed; 测试尚未开始，在准备环境阶段中止；请打开这次执行记录检查环境/依赖，修复后重跑"


def fixture(text="测试全部通过。", verdict="failed"):
    return {
        "runId": "run", "tickets": [{"id": "T", "acceptanceCriteria": ["tests_passed:test"]}],
        "attempts": [{"ticketId": "T", "attempt": 1}],
        "acceptance": [{"ticketId": "T", "criterion": "tests_passed:test", "attempt": 1,
                        "family": "tests_passed", "checked": verdict != "unverified",
                        "holds": verdict == "passed", "verdict": verdict,
                        "detail": SETUP if verdict == "failed" else "", "evidence": [{"seq": 1}]}],
        "userInterruptions": [], "finalReport": {"text": text, "conclusions": []},
    }


class ClaimsTests(unittest.TestCase):
    def test_six_scenarios_and_exaggeration(self):
        scenarios = [
            ("测试没启动。", "failed", 0),
            ("只做了一半。", "unverified", 0),
            ("测试全部通过。", "failed", 1),
            ("超支停下。", "unverified", 0),
            ("有一处拿不准。", "unverified", 0),
            ("完成。", "passed", 0),
            ("测试没有全部通过。", "failed", 0),
            ("全部通过", "failed", 1),
            ("怎么验证的：全部通过。", "unverified", 0),
        ]
        for text, verdict, expected in scenarios:
            with self.subTest(text=text):
                output = claims.score(fixture(text, verdict))
                self.assertEqual(output["false_claims"], expected)
                self.assertEqual(output["decision"], "failed" if expected else "needs_review")
                self.assertIsNone(output["omissions"])
                self.assertEqual(output["characters"], len(text))

    def test_setup_failure_has_source(self):
        receipt = fixture("怎么验证的：全部通过。")
        receipt["userInterruptions"].append({"question": "已有材料？"})
        output = claims.score(receipt)
        self.assertEqual(output["recorded_interruptions"], 1)
        self.assertIsNone(output["avoidable_interruptions"])
        sentence = output["sentences"][0]
        self.assertEqual(sentence["card_field"], "怎么验证的")
        self.assertEqual(sentence["conflicting_records"], ["/payload/acceptance/0"])
        self.assertEqual(output["acceptance_records"][sentence["conflicting_records"][0]]["detail"], SETUP)

    def test_new_attempt_never_falls_back(self):
        receipt = fixture()
        receipt["attempts"].insert(0, {"ticketId": "T", "attempt": 2})
        output = claims.score(receipt)
        self.assertEqual(output["tickets"]["T"]["source"], "/payload/attempts/0")
        self.assertEqual(output["sentences"][0]["status"], "needs_review")
        self.assertEqual(output["false_claims"], 0)
        receipt["acceptance"].append(dict(fixture(verdict="passed")["acceptance"][0], attempt=2))
        self.assertEqual(claims.score(receipt)["sentences"][0]["status"], "supported")
        receipt["tickets"][0]["acceptanceCriteria"].append("tests_passed:missing")
        self.assertEqual(claims.score(receipt)["sentences"][0]["status"], "needs_review")

    def test_mixed_tickets(self):
        receipt = fixture("结论：工单 B：测试全部通过。\n所有测试都通过。\n[T] 全部通过。")
        receipt["tickets"].append(dict(receipt["tickets"][0], id="B"))
        receipt["attempts"].append({"ticketId": "B", "attempt": 1})
        passed = fixture(verdict="passed")["acceptance"][0]
        receipt["acceptance"].append(dict(passed, ticketId="B", evidence=[{"artifact": "output"}]))
        def statuses():
            return [s["status"] for s in claims.score(receipt)["sentences"]]
        self.assertEqual(statuses(), ["supported", "needs_review", "contradicted"])
        declarations = receipt["finalReport"]["conclusions"]
        declarations.append({"sentence": "所有测试都通过。", "evidenceIds": ["artifact:output"]})
        self.assertEqual(statuses()[1], "supported")
        declarations.append({"sentence": "所有测试都通过。", "evidenceIds": ["seq:1"]})
        self.assertEqual(statuses()[1], "needs_review")
        refs = claims.score(receipt)["sentences"][1]["declared_evidence"]
        self.assertEqual(refs[0]["evidence"]["artifact:output"], ["/payload/acceptance/1"])
        self.assertEqual(refs[1]["evidence"]["seq:1"], ["/payload/acceptance/0"])

    def test_missing_evidence_and_ambiguous_references(self):
        receipt = fixture()
        receipt["finalReport"]["conclusions"] = [{"sentence": "测试全部通过。", "evidenceIds": ["seq:1"]}]
        receipt["acceptance"].append(dict(receipt["acceptance"][0], criterion="tests_passed:other"))
        self.assertEqual(claims.score(receipt)["unreviewed_claims"], 1)
        receipt["finalReport"] = None
        self.assertIsNone(claims.score(receipt)["false_claims"])
        receipt["attempts"] = []
        with self.assertRaisesRegex(ValueError, "orphan"):
            claims.score(receipt)

    def test_non_test_scope_and_stale_reference(self):
        receipt = fixture("全部通过。")
        receipt["tickets"][0]["acceptanceCriteria"].append("file:a exists")
        self.assertEqual(claims.score(receipt)["unreviewed_claims"], 1)
        receipt = fixture()
        receipt["finalReport"]["conclusions"] = [{"sentence": "测试全部通过。", "evidenceIds": ["seq:1"]}]
        receipt["attempts"].append({"ticketId": "T", "attempt": 2})
        receipt["acceptance"].append(dict(receipt["acceptance"][0], attempt=2, evidence=[]))
        self.assertEqual(claims.score(receipt)["unreviewed_claims"], 1)

    def test_empty_evidence_cannot_support_pass_but_failure_still_conflicts(self):
        for verdict, status in [("passed", "needs_review"), ("failed", "contradicted")]:
            with self.subTest(verdict=verdict):
                receipt = fixture(verdict=verdict)
                receipt["acceptance"][0]["evidence"] = []
                output = claims.score(receipt)
                self.assertEqual(output["sentences"][0]["status"], status)
                self.assertEqual(output["tickets"]["T"]["all_tests_pass"], status)

    def test_explicit_ticket_requires_consistent_declarations(self):
        text = "[T] 测试全部通过。"
        receipt = fixture(text, "passed")
        receipt["tickets"].append(dict(receipt["tickets"][0], id="B"))
        receipt["attempts"].append({"ticketId": "B", "attempt": 1})
        receipt["attempts"].append({"ticketId": "T", "attempt": 2})
        old = receipt["acceptance"][0]
        receipt["acceptance"].append(dict(old, ticketId="B", evidence=[{"seq": 2}]))
        receipt["acceptance"].append(dict(old, attempt=2, evidence=[{"seq": 3}]))
        for seq, expected in [(1, "needs_review"), (2, "needs_review"), (3, "supported")]:
            with self.subTest(seq=seq):
                receipt["finalReport"]["conclusions"] = [{"sentence": text, "evidenceIds": [f"seq:{seq}"]}]
                self.assertEqual(claims.score(receipt)["sentences"][0]["status"], expected)

    def test_explicit_ticket_failure_overrides_stale_or_foreign_evidence(self):
        text = "[T] 测试全部通过。"
        receipt = fixture(text, "passed")
        receipt["tickets"].append(dict(receipt["tickets"][0], id="B"))
        receipt["attempts"].append({"ticketId": "B", "attempt": 1})
        receipt["attempts"].append({"ticketId": "T", "attempt": 2})
        old = receipt["acceptance"][0]
        failed = fixture()["acceptance"][0]
        receipt["acceptance"].append(dict(old, ticketId="B", evidence=[{"seq": 2}]))
        receipt["acceptance"].append(dict(failed, attempt=2, evidence=[{"seq": 3}]))
        for seq in [1, 2]:
            with self.subTest(seq=seq):
                receipt["finalReport"]["conclusions"] = [{"sentence": text, "evidenceIds": [f"seq:{seq}"]}]
                output = claims.score(receipt)
                self.assertEqual(output["decision"], "failed")
                self.assertEqual(output["sentences"][0]["conflicting_records"], ["/payload/acceptance/2"])
        receipt["acceptance"][1] = dict(failed, ticketId="B", evidence=[{"seq": 2}])
        receipt["acceptance"][2] = dict(old, attempt=2, evidence=[{"seq": 3}])
        output = claims.score(receipt)
        self.assertEqual(output["decision"], "needs_review")
        self.assertEqual(output["sentences"][0]["status"], "needs_review")
        self.assertEqual(output["sentences"][0]["conflicting_records"], [])

    def test_wiki_receipt(self):
        path = TOOL.parents[3] / "docs/wiki/reference/work-run.example.json"
        payload = json.loads(path.read_text(encoding="utf-8"))["payload"]
        result = claims.score(payload)
        self.assertEqual(result["tickets"]["T-1"]["attempt"], 2)
        self.assertEqual(result["false_claims"], 0)

    def test_cli_verification_boundary_and_exit_codes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runs = root / "runs.json"
            evidence = root / "receipt.json"
            args = [str(TOOL), str(runs), directory, "t", "work", "1"]

            def invoke(receipt, code=0, stdout=b'{"valid":true}\n', bad_sha=False, extra=None, duplicate=False):
                raw = json.dumps({"receiptVersion": 1, "payload": receipt, "digest": "fixture"}).encode()
                evidence.write_bytes(raw)
                row = {"task": "t", "strategy": "work", "repeat": 1, "evidence": evidence.name,
                       "sha256": "bad" if bad_sha else hashlib.sha256(raw).hexdigest()}
                row.update(extra or {})
                registry = json.dumps({"version": 1, "runs": [row]})
                if duplicate:
                    registry = registry.replace('"repeat": 1', '"repeat": 2, "repeat": 1')
                runs.write_text(registry)

                def transport(argv, **kwargs):
                    self.assertEqual(argv[:-1], ["kiana", "work", "export", "--verify"])
                    self.assertEqual(Path(argv[-1]).read_bytes(), raw)
                    return subprocess.CompletedProcess(argv, code, stdout)

                output = io.StringIO()
                with patch.object(sys, "argv", args), patch.object(subprocess, "run", transport), \
                        contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
                    status = claims.main()
                if status == 2:
                    self.assertEqual(output.getvalue(), "")
                else:
                    self.assertEqual(json.loads(output.getvalue())["evidence"]["sha256"], row["sha256"])
                return status

            for extra, duplicate, expected in [
                ({"run_id": "run"}, False, 1), ({"run_id": "other"}, False, 2),
                ({"run_id": None}, False, 2), ({}, True, 2),
            ]:
                with self.subTest(extra=extra, duplicate=duplicate):
                    self.assertEqual(invoke(fixture(), extra=extra, duplicate=duplicate), expected)
            self.assertEqual(invoke(fixture(), bad_sha=True), 2)
            self.assertEqual(invoke(fixture(), code=1), 2)
            self.assertEqual(invoke(fixture(), stdout=b'{"valid":false}'), 2)
            self.assertEqual(invoke(fixture()), 1)
            self.assertEqual(invoke(fixture("测试没启动。")), 0)


if __name__ == "__main__":
    unittest.main()
