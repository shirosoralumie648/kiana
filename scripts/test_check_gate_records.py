"""Test gate record selection, certification, and writing in a temporary tree."""

import hashlib
import io
import json
import os
import tempfile
import unittest
from contextlib import ExitStack, redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

import check_gate_records as checker
import write_gate_record as writer


COMMIT = "a" * 40
TREE = "b" * 40
AUTHOR_CONTEXT = "github-actor:author@" + COMMIT
CI_ENV = {
    "GITHUB_ACTIONS": "true",
    "GITHUB_WORKFLOW": "gate-check",
    "GITHUB_RUN_ID": "123",
    "GITHUB_REPOSITORY": "example/kiana",
    "GITHUB_SHA": COMMIT,
}
REVIEWER = {
    "id": "github-actions-verify",
    "context_id": "github-actions:gate-check#123",
    "independent": True,
    "verdict": "PASS",
}


def write_json(path, payload):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload), encoding="utf-8")
    return path


def invoke(main, args):
    stdout = io.StringIO()
    stderr = io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = main(args)
    return code, stdout.getvalue(), stderr.getvalue()


class GateRecordTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        base = root / "docs" / "implementation" / "kiana-v1"
        self.records = base / "gate-records"
        self.graph_path = base / "gate-graph.json"
        self.graph = {
            "schema": "kiana.gate-graph/v1",
            "gates": {
                "G0": {"depends_on": []},
                "G1": {"depends_on": ["G0"]},
                "G2": {"depends_on": ["G1"]},
                "G3": {"depends_on": ["G2"]},
                "G4": {"depends_on": ["G3"]},
            },
        }
        write_json(self.graph_path, self.graph)
        claims = write_json(base / "gate-claims.json", {"schema": "kiana.gate-claims/v1"})
        paths = {"ROOT": root, "BASE": base, "RECORDS": self.records}
        stack.enter_context(patch.multiple(checker, GRAPH=self.graph_path, CLAIMS=claims, **paths))
        stack.enter_context(patch.multiple(writer, **paths))

        self.evidence = "evidence/CI/run.log"
        evidence_path = base / self.evidence
        evidence_path.parent.mkdir(parents=True)
        evidence_path.write_bytes(b"CI checks passed\n")
        self.evidence_hash = hashlib.sha256(evidence_path.read_bytes()).hexdigest()

    def record(self, gate="G0", **overrides):
        payload = {
            "schema": "kiana.gate-record/v1",
            "gate": gate,
            "status": "PASS",
            "commit": COMMIT,
            "tree": TREE,
            "command": "verify",
            "toolchain": {"rustc": "test version"},
            "environment": {"os": "test runner"},
            "exit_code": 0,
            "counts": {"failed": 0},
            "evidence": [{"path": self.evidence, "sha256": self.evidence_hash}],
            "reviewer": REVIEWER,
            "author_context_id": AUTHOR_CONTEXT,
            "certification": {
                "kind": "ci",
                "workflow": CI_ENV["GITHUB_WORKFLOW"],
                "run_id": CI_ENV["GITHUB_RUN_ID"],
                "repository": CI_ENV["GITHUB_REPOSITORY"],
            },
        }
        payload.update(overrides)
        return write_json(self.records / gate / "20261201T000000Z-aaaaaaa.json", payload)

    def check(self, *args, dirty=False):
        with patch.object(checker, "current_git_state", return_value=(COMMIT, TREE, dirty)):
            return invoke(checker.main, list(args))

    def write(self, env, reviewer=REVIEWER):
        args = [
            "--gate", "G0", "--status", "PASS", "--command", "verify",
            "--exit-code", "0", "--evidence", self.evidence, "--certification", "ci",
            "--author-context-id", AUTHOR_CONTEXT, "--reviewer-json", json.dumps(reviewer),
        ]
        git = {
            ("rev-parse", "HEAD"): COMMIT,
            ("rev-parse", "HEAD^{tree}"): TREE,
            ("branch", "--show-current"): "",
        }
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(writer, "run", side_effect=lambda *args: git[args]) as git_query,
            patch.object(writer.subprocess, "run", return_value=Mock(stdout="test toolchain\n")) as tool_query,
        ):
            code, stdout, stderr = invoke(writer.main, args)
        if code == 1:
            git_query.assert_not_called()
            tool_query.assert_not_called()
        return code, stdout, stderr

    def test_latest_record_uses_utc_time_across_formats(self):
        directory = self.records / "G0"
        write_json(directory / "2026-11-11T05-18-00Z-aaaaaaa.json", {})
        evening = write_json(directory / "20261111T215531Z-bbbbbbb.json", {})
        self.assertEqual(checker.latest_record("G0")[0], evening)
        december = write_json(directory / "2026-12-01T00-00-00Z-aaaaaaa.json", {})
        self.assertEqual(checker.latest_record("G0")[0], december)
        colon = write_json(directory / "2026-12-01T00:00:01Z-ccccccc.json", {})
        self.assertEqual(checker.latest_record("G0")[0], colon)

    def test_latest_record_falls_back_to_filename(self):
        directory = self.records / "G0"
        write_json(directory / "2026-02-30T00-00-00Z-aaaaaaa.json", {})
        undated = write_json(directory / "legacy.json", {})
        self.assertEqual(checker.latest_record("G0")[0], undated)
        dated = write_json(directory / "20260228T000000Z-bbbbbbb.json", {})
        self.assertEqual(checker.latest_record("G0")[0], dated)

    def test_require_certified_accepts_current_ci_pass(self):
        self.record()
        code, stdout, stderr = self.check("--require-certified", "G0")
        self.assertEqual(code, 0, stderr)
        self.assertIn("G0    PASS", stdout)

    def test_require_certified_reads_downloaded_ci_evidence(self):
        record = self.record()
        with tempfile.TemporaryDirectory() as directory:
            artifact = Path(directory)
            evidence = artifact / self.evidence
            evidence.parent.mkdir(parents=True)
            (checker.BASE / self.evidence).rename(evidence)
            downloaded_record = artifact / "gate-records" / "G0" / record.name
            downloaded_record.parent.mkdir(parents=True)
            record.rename(downloaded_record)
            code, stdout, stderr = self.check(
                "--require-certified", "G0", "--base", str(artifact),
                "--records-dir", str(artifact / "gate-records"),
            )
            self.assertEqual(code, 0, stderr)
            self.assertIn("G0    PASS", stdout)

    def test_require_certified_rejects_downgraded_pass(self):
        cases = [
            ("STALE", {"commit": "c" * 40}, False),
            ("STALE", {}, True),
            ("LOCAL", {"certification": {"kind": "local"}}, False),
        ]
        for note, record_fields, dirty in cases:
            with self.subTest(note=note, dirty=dirty):
                self.record(**record_fields)
                code, stdout, stderr = self.check("--require-certified", "G0", dirty=dirty)
                self.assertEqual(code, 1)
                self.assertIn(f"[{note}:", stdout)
                self.assertIn("G0: --require-certified requires PASS, found UNVERIFIED", stderr)
                self.assertEqual(self.check(dirty=dirty)[0], 0)

    def test_require_certified_rejects_unverified_and_fail(self):
        code, _, stderr = self.check("--require-certified", "G0")
        self.assertEqual(code, 1)
        self.assertIn("found UNVERIFIED", stderr)
        for status in ("UNVERIFIED", "FAIL"):
            with self.subTest(status=status):
                self.record(status=status)
                code, _, stderr = self.check("--require-certified", "G0")
                self.assertEqual(code, 1)
                self.assertIn(f"found {status}", stderr)

    def test_require_certified_rejects_blocked_g0_with_a_fixture_dependency(self):
        # G0 has no dependencies in the production graph.
        self.graph["gates"]["G0"]["depends_on"] = ["G1"]
        self.graph["gates"]["G1"]["depends_on"] = []
        write_json(self.graph_path, self.graph)
        self.record()
        code, _, stderr = self.check("--require-certified", "G0")
        self.assertEqual(code, 1)
        self.assertIn("G0: --require-certified requires PASS, found BLOCKED", stderr)

    def test_require_certified_checks_every_requested_gate(self):
        self.record(gate="G1")
        args = ("--require-certified", "G0", "--require-certified", "G1")
        code, _, stderr = self.check(*args)
        self.assertEqual(code, 1)
        self.assertIn("G0: --require-certified requires PASS, found UNVERIFIED", stderr)
        self.assertIn("G1: --require-certified requires PASS, found BLOCKED", stderr)
        self.record()
        self.assertEqual(self.check(*args)[0], 0)

    def test_require_certified_rejects_bad_evidence_and_missing_ci_fields(self):
        self.record(
            evidence=[{"path": self.evidence, "sha256": "0" * 64}],
            certification={"kind": "ci"},
        )
        code, _, stderr = self.check("--require-certified", "G0")
        self.assertEqual(code, 1)
        self.assertIn("evidence hash mismatch", stderr)
        self.assertIn("CI certification is missing repository, run_id, workflow", stderr)

    def test_fail_on_stale_checks_even_blocked_gates(self):
        self.record()
        self.record(gate="G2", tree="d" * 40)
        code, stdout, stderr = self.check("--require-certified", "G0", "--fail-on-stale")
        self.assertEqual(code, 1)
        self.assertIn("G2    BLOCKED", stdout)
        self.assertIn("G2: STALE:", stderr)
        self.assertEqual(self.check("--require-certified", "G0")[0], 0)

    def test_fail_on_stale_accepts_current_and_local_records(self):
        self.record()
        self.assertEqual(self.check("--fail-on-stale")[0], 0)
        self.record(certification={"kind": "local"})
        self.assertEqual(self.check("--fail-on-stale")[0], 0)

    def test_writer_rejects_invalid_ci_environment(self):
        for field in ("GITHUB_ACTIONS", "GITHUB_WORKFLOW", "GITHUB_RUN_ID", "GITHUB_REPOSITORY"):
            with self.subTest(missing=field):
                env = CI_ENV.copy()
                del env[field]
                code, _, stderr = self.write(env)
                self.assertEqual(code, 1)
                self.assertIn(field, stderr)
        for value in ("false", "True", ""):
            with self.subTest(actions=value):
                code, _, stderr = self.write({**CI_ENV, "GITHUB_ACTIONS": value})
                self.assertEqual(code, 1)
                self.assertIn("GITHUB_ACTIONS=true", stderr)
        self.assertFalse(self.records.exists())

    def test_writer_rejects_invalid_pass_reviewer(self):
        for reviewer in (
            None, [REVIEWER], {**REVIEWER, "independent": 1}, {**REVIEWER, "verdict": "FAIL"},
            {**REVIEWER, "context_id": ""}, {**REVIEWER, "context_id": AUTHOR_CONTEXT},
        ):
            with self.subTest(reviewer=reviewer):
                code, _, stderr = self.write(CI_ENV, reviewer)
                self.assertEqual(code, 1)
                self.assertIn("PASS requires an independent reviewer", stderr)
        self.assertFalse(self.records.exists())

    def test_writer_produces_certifiable_record_in_ci(self):
        code, stdout, stderr = self.write(CI_ENV)
        self.assertEqual(code, 0, stderr)
        path, record = checker.latest_record("G0")
        self.assertEqual(stdout.strip(), str(path.relative_to(writer.ROOT)))
        self.assertEqual(record["certification"], {
            "kind": "ci", "workflow": "gate-check", "run_id": "123",
            "repository": "example/kiana", "sha": COMMIT,
        })
        self.assertEqual(record["reviewer"], REVIEWER)
        self.assertEqual(record["evidence"], [{"path": self.evidence, "sha256": self.evidence_hash}])
        code, _, stderr = self.check("--require-certified", "G0", "--fail-on-stale")
        self.assertEqual(code, 0, stderr)


    def v2_record(self, gate="G0", **overrides):
        path = self.record(gate)
        payload = json.loads(path.read_text(encoding="utf-8"))
        payload.update(
            schema=checker.SCHEMA_V2, branch="feature", identity_digest="c" * 64,
            stack_inputs={
                "model": "test model", "prompt_digest": "d" * 64, "profile_digest": "e" * 64,
                "context_policy_version": 2, "tool_schema_digest": "f" * 64,
                "permission_mode": "read_only", "harness_version": "1.0",
            },
            scope="full_workspace", toolchain="test Rust", environment="test runner",
            counts=dict(passed=1, failed=0, skipped=0, flaky=0), duration_ms=50,
            invalidated_by=[], log_updates=[],
        )
        payload["evidence"][0]["kind"] = "command_output"
        payload.update(overrides)
        write_json(path, payload)
        return path, payload

    def test_v2_writer_and_standalone_checker(self):
        _, record = self.v2_record()
        out = self.records / "new.json"
        args = [
            "--schema-version", "2", "--gate", "G0", "--status", "PASS",
            "--command", "verify", "--exit-code", "0", "--certification", "ci",
            "--reviewer-json", json.dumps(REVIEWER), "--author-context-id", AUTHOR_CONTEXT,
            "--identity-digest", "c" * 64, "--scope", "full_workspace",
            "--stack-inputs-json", json.dumps(record["stack_inputs"]),
            "--evidence-json", json.dumps({"path": self.evidence, "kind": "junit",
                                          "recompute": {"command": "verify", "inputs": []}}),
            "--log-update-json", '{"reason":"created"}', "--out", str(out),
        ]
        with (
            patch.dict(os.environ, CI_ENV, clear=True),
            patch.object(writer, "run", side_effect=[COMMIT, TREE, "feature"] * 2),
            patch.object(writer.subprocess, "run", return_value=Mock(stdout="Rust test")),
        ):
            code, _, stderr = invoke(writer.main, args)
            self.assertEqual(code, 0, stderr)
            original = out.read_bytes()
            self.assertEqual(invoke(writer.main, args)[0], 1)
            self.assertEqual(out.read_bytes(), original)
        result = json.loads(original)
        self.assertEqual(result["schema"], checker.SCHEMA_V2)
        self.assertEqual(result["evidence"][0]["kind"], "junit")
        self.assertEqual(result["log_updates"], [{"reason": "created"}])
        self.assertEqual(self.check("--record", str(out), "--identity-digest", "c" * 64)[0], 0)

    def test_v2_stale_when_commit_tree_identity_or_cleanliness_disagrees(self):
        _, record = self.v2_record()
        for head in [
            ("d" * 40, TREE, False, "c" * 64),
            (COMMIT, "d" * 40, False, "c" * 64),
            (COMMIT, TREE, False, "d" * 64),
            (COMMIT, TREE, True, "c" * 64),
        ]:
            with self.subTest(head=head):
                problems, note = checker.validate_record("G0", record, *head, now_ms=200)
                self.assertEqual(problems, [])
                self.assertTrue(note.startswith("STALE:"), note)

    def test_v2_downgrades_pass_for_local_targeted_expired_and_invalidated(self):
        for gate, changes, expected in [
            ("G0", {"scope": "targeted"}, "BLOCKED"),
            ("G4", {"scope": "targeted"}, "BLOCKED"),
            ("G0", {"certification": {"kind": "local"}}, "UNVERIFIED"),
            ("G0", {"expires_at": 200}, "EXPIRED"),
            ("G0", {"invalidated_by": ["policy change"]}, "BLOCKED"),
        ]:
            with self.subTest(gate=gate, changes=changes):
                _, record = self.v2_record(gate, **changes)
                problems, note = checker.validate_record(gate, record, COMMIT, TREE, False, "c" * 64, 200)
                self.assertEqual(problems, [])
                self.assertEqual(checker.effective_status(record, note, problems), expected)

    def test_v2_requires_expected_identity(self):
        path, _ = self.v2_record()
        code, output, _ = self.check("--record", str(path))
        self.assertEqual(code, 2)
        self.assertIn("identity digest is required", output)

    def test_v2_rejects_tampered_evidence_and_same_context_reviewer(self):
        path, record = self.v2_record(reviewer={**REVIEWER, "context_id": AUTHOR_CONTEXT})
        (checker.BASE / self.evidence).write_text("tampered", encoding="utf-8")
        code, _, errors = self.check("--record", str(path), "--identity-digest", "c" * 64)
        self.assertEqual(code, 1)
        self.assertIn("hash mismatch", errors)
        self.assertIn("independent reviewer", errors)

    def test_v2_graph_dependencies_block_and_expired_status_is_visible(self):
        self.v2_record("G0", expires_at=0)
        self.v2_record("G1")
        code, stdout, _ = self.check("--identity-digest", "c" * 64, "--require-certified", "G1")
        self.assertEqual(code, 1)
        self.assertRegex(stdout, r"G0\s+EXPIRED")
        self.assertRegex(stdout, r"G1\s+BLOCKED")


if __name__ == "__main__":
    unittest.main()
