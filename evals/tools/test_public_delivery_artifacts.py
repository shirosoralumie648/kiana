"""Exercise original-patch grade binding and frozen unknowns without running a candidate or grader."""
from collections import Counter
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import public_delivery_artifacts as artifacts


class OfficialGroupTests(unittest.TestCase):
    def setUp(self):
        self.labels = {"FAIL_TO_PASS": {"target"}, "PASS_TO_PASS": {"original"}}
        self.groups = {"FAIL_TO_PASS": {"success": [], "failure": ["target"]},
                       "PASS_TO_PASS": {"success": ["original"], "failure": []}}
        self.grade = {"resolved": False, "tests": {"FAIL_TO_PASS": {"success": 0, "failure": 1},
                                                  "PASS_TO_PASS": {"success": 1, "failure": 0}}}

    def score(self, groups, full=False):
        return artifacts.test_result({"resolved": full, "tests_status": groups}, self.grade, self.labels)

    def test_full_named_sets_and_official_verdict(self):
        tests, full = self.score(self.groups)
        self.assertIs(full, False)
        self.assertEqual(tests["FAIL_TO_PASS"], {"passed": 0, "total": 1, "failed_examples": ["target"]})
        self.assertEqual(tests["PASS_TO_PASS"], {"passed": 1, "total": 1, "failed_examples": []})
        with self.assertRaises(ValueError):
            self.score(self.groups, True)

    def test_equal_counts_are_insufficient_for_foreign_duplicate_or_missing_labels(self):
        for target in ({"success": ["foreign"], "failure": []}, {"success": [], "failure": []},
                       {"success": ["target"], "failure": ["target"]}):
            with self.subTest(target=target), self.assertRaises(ValueError):
                self.score({**self.groups, "FAIL_TO_PASS": target})

    def test_aggregate_without_corresponding_named_verdict_is_rejected(self):
        self.grade["tests"]["FAIL_TO_PASS"] = {"success": 1, "failure": 0}
        with self.assertRaises(ValueError):
            self.score(self.groups)


class FixedEvidenceTests(unittest.TestCase):
    def test_no_snapshot_receipt_stays_missing_with_later_live_submission(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = Path(tmp) / "archive"
            root = Path(tmp) / "run"
            later = root / "registered" / "receipt.json"
            later.parent.mkdir(parents=True)
            later.write_text('{"status":"submitted"}')
            proof = {}
            actor = artifacts.current_receipt(root, archive, {}, {"trial_id": "registered"}, {},
                                              {"original_receipt": None, "observed_original_status": None,
                                               "answer_state": "missing_receipt"}, proof)
            self.assertIsNone(actor)
            self.assertEqual(proof, {})

    def test_verification_of_frozen_unknown_ignores_new_grade_and_detects_mutated_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "snapshot.json"
            source.write_text("original bytes")
            score = Path(tmp) / "scored.json"
            frozen = {"snapshot": artifacts.reference(source), "projects": {},
                      "rows": [{"evidence": {}, "status": "original_grade_unavailable", "artifact_full": None}]}
            score.write_text('{"resolved":true}')
            artifacts.verify_grade_evidence(frozen)
            self.assertIsNone(frozen["rows"][0]["artifact_full"])
            source.write_text("changed")
            with self.assertRaises(ValueError):
                artifacts.verify_grade_evidence(frozen)

    def test_absent_original_patch_cannot_use_retained_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "retained-workspace.patch").write_text("from another time")
            result = {"evidence": {}, "artifact_full": None, "tests": None}
            with patch.object(artifacts.evo_grade_review, "read_review",
                              side_effect=AssertionError("must not grade retained work")):
                artifacts.original_grade(root, {}, {"trial_id": "registered"}, {}, {}, {}, "", result)
            self.assertEqual(result["status"], "original_patch_unavailable")
            self.assertIsNone(result["tests"])

    def test_original_conflict_requires_bound_prediction_before_marking_grader_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            task = "example__project_v1_v2"
            paths = artifacts.evo_grade_review.grading_paths(directory, task)
            spec = {"instance_id": task, "test_patch": "test\n"}
            original = "candidate\n"
            records = {"preds": json.dumps({task: {"model_patch": original}}), "task": json.dumps(spec),
                       "merged_patch": "test\n" + original, "upstream_log": "Patch Apply Failed",
                       "run_log": "Failed to apply patch to container:\nPatch Apply Failed"}
            for key, content in records.items():
                paths[key].parent.mkdir(parents=True, exist_ok=True)
                paths[key].write_text(content)
            result = {"evidence": {}, "artifact_full": None, "tests": None}
            with self.assertRaises(ValueError):
                artifacts.original_grader_failure(directory, spec, "wrong prediction", result)
            artifacts.original_grader_failure(directory, spec, original, result)
            self.assertEqual(result["original_grader_failure"], "patch_apply_failed")
            self.assertEqual(result["status"], "original_grader_failed_without_score")
            self.assertIsNone(result["artifact_full"])
            self.assertIsNone(result["tests"])


class NewScopeTests(unittest.TestCase):
    def test_explicit_new_scope_requires_matching_digest_and_contents(self):
        with tempfile.TemporaryDirectory() as tmp:
            data = Path(tmp)
            scope = data / "reports" / "second-wave" / "scope"
            scope.mkdir(parents=True)
            jobs, rows = [], []
            for run, (instance, digest, _) in artifacts.PROJECTS.items():
                for model in artifacts.MODELS:
                    for product in artifacts.PRODUCTS:
                        for repeat in (1, 2, 3):
                            job = {"trial_id": f"{run}__{model.split('/')[-1]}__{product}__r{repeat}",
                                   "model": model, "product": product, "repeat": repeat}
                            jobs.append((data / "runs" / run, {"instance": instance}, job, {}))
                            rows.append({**job, "instance": instance, "plan_sha256": digest,
                                         "original_receipt": None, "observed_original_status": None,
                                         "answer_state": "missing_receipt"})
            snapshot = {"rows": rows}
            raw = json.dumps(snapshot).encode()
            (scope / "snapshot.json").write_bytes(raw)
            digest = artifacts.sha(raw)
            fake_refs = {"plan": {}, "inputs": {}, "gold": {"test_script": {"sha256": "f" * 64}}, "noop": {}}
            with patch.object(artifacts, "cohort", return_value=jobs), patch.object(
                    artifacts.overlap, "project_files", return_value=({}, {}, None, fake_refs)):
                result = artifacts.freeze_grade_evidence(data, snapshot, archive=scope, snapshot_sha=digest)
            self.assertEqual(result["snapshot"], {"path": str(scope / "snapshot.json"), "sha256": digest})
            self.assertEqual(len(result["rows"]), 36)
            for options in ({}, {"snapshot_sha": "0" * 64}):
                with self.subTest(options=options), self.assertRaises(ValueError):
                    artifacts.freeze_grade_evidence(data, snapshot, archive=scope, **options)
            with self.assertRaises(ValueError):
                artifacts.freeze_grade_evidence(data, {"rows": []}, archive=scope, snapshot_sha=digest)


class WaveReconciliationTests(unittest.TestCase):
    def setUp(self):
        self.first = {"schema": 1, "projects": {}, "rows": [],
                      "snapshot": {"path": artifacts.BATCH + "/snapshot.json", "sha256": artifacts.SNAPSHOT_SHA}}
        for run, (instance, plan_sha, _) in artifacts.PROJECTS.items():
            self.first["projects"][instance] = {"plan": {"path": run + "/plan.json", "sha256": plan_sha}}
            for model in artifacts.MODELS:
                for product in artifacts.PRODUCTS:
                    for repeat in (1, 2, 3):
                        tag = f"{run}__{model.split('/')[-1]}__{product}__r{repeat}"
                        self.first["rows"].append({"trial_id": tag, "status": "missing_receipt",
                                                   "snapshot_receipt_state": "missing_receipt", "evidence": {},
                                                   "on_time_full": None, "artifact_full": None, "tests": None})
        self.submit(self.first["rows"][0])
        self.score(self.first["rows"][0])
        self.submit(self.first["rows"][1])
        self.first["rows"][3].update(status="original_recorder_interrupted", snapshot_receipt_state="running",
                                     evidence={"archived_receipt": self.ref("incident/running.json")})
        self.final = deepcopy(self.first)
        self.final["snapshot"] = self.ref("final-wave/scope/snapshot.json")
        for row in self.final["rows"]:
            if "archived_receipt" in row["evidence"]:
                row["evidence"]["archived_receipt"]["path"] += ".second-archive"

    @staticmethod
    def ref(path):
        return {"path": path, "sha256": artifacts.sha(path.encode())}

    def submit(self, row):
        tag = row["trial_id"]
        rec = self.ref(tag + "/receipt.json")
        row.update(status="original_grade_unavailable", snapshot_receipt_state="submitted",
                   evidence={"archived_receipt": {**rec, "path": "scoped/" + tag}, "receipt": rec,
                             "patch": self.ref(tag + "/candidate.patch")})

    def score(self, row):
        row.update(status="original_official_scored", on_time_full=False, artifact_full=False,
                   tests={g: {"passed": 1, "total": 14, "failed_examples": ["label-a", "label-b", "label-c"]}
                          for g in artifacts.overlap.GROUPS})
        for key in ("official_grade", "prediction", "combined_patch", "test_script"):
            row["evidence"][key] = self.ref(row["trial_id"] + "/" + key)

    def test_unknown_grade_and_newly_started_original_trial_are_added(self):
        self.score(self.final["rows"][1])
        self.submit(self.final["rows"][2])
        self.score(self.final["rows"][2])
        new = sorted(r["trial_id"] for r in self.final["rows"][1:3])
        self.assertEqual(artifacts.reconcile_waves(self.first, self.final),
                         {"newly_graded": new, "newly_on_time_decidable": new})

    def test_unchanged_counts_do_not_allow_swapped_full_named_set_or_original_patch(self):
        for key in ("official_grade", "patch", "test_script", "receipt"):
            changed = deepcopy(self.final)
            changed["rows"][0]["evidence"][key]["sha256"] = "f" * 64
            with self.subTest(key=key), self.assertRaises(ValueError):
                artifacts.reconcile_waves(self.first, changed)
        self.final["rows"][0]["tests"]["FAIL_TO_PASS"]["failed_examples"] = ["different"]
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, self.final)

    def test_ungraded_submission_cannot_be_replaced_by_different_patch(self):
        self.score(self.final["rows"][1])
        self.final["rows"][1]["evidence"]["patch"]["sha256"] = "e" * 64
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, self.final)

    def test_known_score_cannot_disappear_and_orphan_cannot_receive_late_result(self):
        self.submit(self.final["rows"][0])
        self.final["rows"][0].update(artifact_full=None, on_time_full=None, tests=None)
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, self.final)
        self.final = deepcopy(self.first)
        self.submit(self.final["rows"][3])
        self.score(self.final["rows"][3])
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, self.final)

    def test_registered_ids_and_controls_cannot_change(self):
        changed = deepcopy(self.final)
        changed["rows"][-1] = changed["rows"][0]
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, changed)
        first_project = next(iter(self.final["projects"].values()))
        first_project["gold_official_grade"] = self.ref("mismatched-gold")
        with self.assertRaises(ValueError):
            artifacts.reconcile_waves(self.first, self.final)


ROOT = Path("/data/kiana-evals")
SNAPSHOT = ROOT / "reports" / artifacts.BATCH / "snapshot.json"


@unittest.skipUnless(SNAPSHOT.is_file(), "requires the frozen private evidence")
class FrozenMatrixTests(unittest.TestCase):
    def test_36_frozen_origins_real_grades_and_replay_boundaries(self):
        snapshot = json.loads(SNAPSHOT.read_bytes())
        result = artifacts.freeze_grade_evidence(ROOT, snapshot)
        artifacts.verify_grade_evidence(result)
        rows = {r["trial_id"]: r for r in result["rows"]}
        self.assertEqual(len(rows), 36)
        self.assertEqual(set(rows), {r["trial_id"] for r in snapshot["rows"]})
        self.assertEqual(len(result["projects"]), 2)
        observed = Counter()
        for saved in snapshot["rows"]:
            row = rows[saved["trial_id"]]
            observed[row["status"]] += 1
            if saved["answer_state"] in artifacts.PENDING:
                self.assertEqual(row["status"], saved["answer_state"])
                self.assertIsNone(row["tests"])
                self.assertIsNone(row["artifact_full"])
                self.assertIsNone(row["on_time_full"])
                self.assertNotIn("patch", row["evidence"])
            elif row["tests"] is not None:
                checks = row["tests"].values()
                self.assertIs(row["artifact_full"], all(g["passed"] == g["total"] for g in checks))
                for key in ("patch", "official_grade", "prediction", "combined_patch", "test_script", "receipt"):
                    self.assertIn(key, row["evidence"])
            if "same_patch_" in row["status"]:
                self.assertIn("grading_review_result", row["evidence"])
            if row["status"] == "same_patch_conflict_reproduced":
                self.assertIsNone(row["artifact_full"])
                self.assertIsNone(row["tests"])
        self.assertGreaterEqual(observed["original_official_scored"], 24)
        self.assertGreaterEqual(observed["same_patch_official_scored"], 2)
        self.assertGreaterEqual(observed["same_patch_conflict_reproduced"], 4)

    def test_tampered_supplied_snapshot_rejected(self):
        snapshot = json.loads(SNAPSHOT.read_bytes())
        snapshot["rows"] = snapshot["rows"][:-1]
        with self.assertRaises(ValueError):
            artifacts.freeze_grade_evidence(ROOT, snapshot)


if __name__ == "__main__":
    unittest.main()
