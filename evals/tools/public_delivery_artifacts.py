"""Bind the frozen public delivery cohort to official grading of each original patch."""
import json
from pathlib import Path
import re

import engineering_overlap as overlap
import evo_grade_review
from heldout_delivery_claims import check, regular, sha
from public_delivery_claims import MODELS, PRODUCTS, PROJECTS, cohort, receipt_state


BATCH = "public-delivery-blind-36-a"
SNAPSHOT_SHA = "f8ba6786f20538285d3190ccf6009fd936a939a0848c64b19b17bbb3d093f7b5"
PENDING = {"missing_receipt", "preparing", "running", "original_recorder_interrupted"}


def reference(path, expected=None):
    result = {"path": str(path), "sha256": sha(regular(path))}
    check(expected is None or expected == result, "public artifact reference changed: " + str(path))
    return result


def current_receipt(root, archive, plan, job, task, saved, evidence):
    tag = job["trial_id"]
    expected = saved["original_receipt"]
    archived = archive / "receipts" / (tag + ".json")
    original = root / tag / "receipt.json"
    if expected is None:
        check(saved["observed_original_status"] is None and saved["answer_state"] == "missing_receipt"
              and not archived.exists() and not archived.is_symlink(), "unexpected archived actor evidence")
        return None
    raw = regular(archived)
    digest = sha(raw)
    check(expected == {"path": str(original), "sha256": digest}, "wrong archived actor receipt")
    actor = json.loads(raw)
    state = receipt_state(actor, plan, job, task)
    observed = saved["observed_original_status"]
    answer = saved["answer_state"]
    check(observed == actor["status"], "original actor state differs from snapshot")
    valid_states = {
        "submitted": {"answer", "empty", "client_stop_notice", "submitted_without_final_message"},
        "running": {"running", "original_recorder_interrupted"},
    }
    check(answer in valid_states.get(state, {state}), "invalid snapshot status for original actor")
    evidence["archived_receipt"] = {"path": str(archived), "sha256": digest}
    if state not in {"running", "preparing"}:
        evidence["receipt"] = reference(original, expected)
    return actor


def test_result(raw, grade, labels):
    got = overlap.outcomes(raw, labels)
    check(all(values is not None for values in got.values()), "incomplete named official test groups")
    tests = {}
    for name, expected in labels.items():
        reported = raw["tests_status"][name]
        counts = {outcome: len(cases) for outcome, cases in reported.items()}
        check(set(counts) == {"success", "failure"} and grade["tests"][name] == counts,
              "official test counts disagree with score receipt")
        passed = got[name]
        tests[name] = {"passed": len(passed), "total": len(expected),
                       "failed_examples": sorted(expected - passed)[:3]}
    full = all(got[name] == expected for name, expected in labels.items())
    check(raw["resolved"] is full and grade["resolved"] is full, "official verdict and test groups disagree")
    return tests, full


def original_grader_failure(directory, spec, patch, result):
    files = evo_grade_review.grading_paths(directory, spec["instance_id"])
    if files["report"].exists():
        return
    for failure in evo_grade_review.ORIGINAL_FAILURES:
        if evo_grade_review.failed_as(files, failure):
            evo_grade_review.unchanged_inputs(files, spec, patch, failure == "patch_apply_failed")
            for name in ("task", "preds", "merged_patch", "upstream_log", "run_log"):
                if files[name].is_file():
                    result["evidence"]["original_" + name] = reference(files[name])
            result.update(status="original_grader_failed_without_score", original_grader_failure=failure)
            return


def original_grade(root, plan, job, actor, spec, labels, script_hash, result):
    tag = job["trial_id"]
    folder = root / tag
    patch = folder / "candidate.patch"
    scored_path = folder / "scored.json"
    review_dir = root / "grading-reviews" / tag / "attempt-001"
    proofs = result["evidence"]
    if patch.is_symlink() or not patch.is_file():
        check(not patch.is_symlink() and not scored_path.exists() and not review_dir.exists(),
              "absent or redirected patch for a scored or reviewed candidate")
        result["status"] = "original_patch_unavailable"
        return
    raw_patch = regular(patch)
    proofs["patch"] = {"path": str(patch), "sha256": sha(raw_patch)}
    if scored_path.exists() or scored_path.is_symlink():
        check(not review_dir.exists(), "conflicting primary and review grades")
        raw_score = regular(scored_path)
        scored = json.loads(raw_score)
        proofs["scored"] = {"path": str(scored_path), "sha256": sha(raw_score)}
        directory = root / ("grade-" + tag)
        check(scored["seconds"] == actor["agent_seconds"], "score time differs from original outcome")
        disposition = "original_official_scored"
    else:
        review = evo_grade_review.read_review(root, plan, job, actor)
        if review is None:
            result["status"] = "original_grade_unavailable"
            original_grader_failure(root / ("grade-" + tag), spec, raw_patch.decode(), result)
            return
        proofs.update(review["refs"])
        result["original_grader_failure"] = review["original_failure"]
        disposition = review["disposition"]
        scored = review["scored"]
        if scored is None:
            check(disposition in {"same_patch_review_pending", *evo_grade_review.TERMINAL_UNSCORED,
                                  "same_patch_review_inconclusive"}, "unexpected unscored official review")
            result["status"] = disposition
            return
        check(disposition == "same_patch_official_scored", "unexpected scored official review")
        directory = review_dir / "official"
    check(all(scored.get(k) == v for k, v in job.items()) and scored["status"] == actor["status"]
          and scored["patch_sha256"] == proofs["patch"]["sha256"], "score belongs to another actor or patch")
    task = plan["instance"]
    grade = scored["grade"]
    path = evo_grade_review.grading_paths(directory, task)["report"]
    check(path == Path(grade["report"]) and list((directory / "logs").rglob("report.json")) == [path],
          "grade is not the unique report in its original official grader invocation")
    grade_proofs = overlap.bind_grader(directory, task, path, spec, raw_patch.decode(), script_hash)
    check(grade_proofs["official_grade"]["sha256"] == grade["sha256"]
          and all(grade_proofs[k] == proofs[k] for k in grade_proofs.keys() & proofs.keys()),
          "official report or replay changed")
    proofs.update(grade_proofs)
    report = json.loads(regular(path))
    check(set(report) == {task}, "wrong task in official report")
    tests, full = test_result(report[task], grade, labels)
    check(scored["resolved"] is full and scored["on_time_pass"] is (actor["status"] == "submitted" and full),
          "score contradicts original submission and official result")
    result.update(status=disposition, artifact_full=full, tests=tests)
    result["on_time_full"] = full if result["snapshot_receipt_state"] == "submitted" else False


def freeze_grade_evidence(data: Path, snapshot: dict, *, archive: Path | None = None,
                          snapshot_sha: str | None = None) -> dict:
    """Use the original receipt state at the fixed text cutoff; later scoring of that patch is eligible."""
    first = data / "reports" / BATCH
    if archive is None:
        archive = first
    if archive == first:
        check(snapshot_sha in (None, SNAPSHOT_SHA), "different first-wave snapshot digest")
        snapshot_sha = SNAPSHOT_SHA
    check(isinstance(snapshot_sha, str) and re.fullmatch(r"[0-9a-f]{64}", snapshot_sha),
          "a separately trusted digest is required for a new scope")
    snapshot_ref = reference(archive / "snapshot.json")
    check(snapshot_ref["sha256"] == snapshot_sha and json.loads(regular(archive / "snapshot.json")) == snapshot,
          "different public delivery snapshot")
    jobs = list(cohort(data))
    saved_rows = {row["trial_id"]: row for row in snapshot["rows"]}
    check(len(saved_rows) == len(snapshot["rows"]) == len(jobs) == 36
          and set(saved_rows) == {j["trial_id"] for _, _, j, _ in jobs}, "wrong snapshot population")
    projects = {}
    registered = {}
    rows = []
    for root, plan, job, task in jobs:
        tag = job["trial_id"]
        saved = saved_rows[tag]
        digest = PROJECTS[root.name][1]
        check(all(saved[k] == v for k, v in job.items()) and saved["instance"] == plan["instance"]
              and saved["plan_sha256"] == digest, "snapshot differs from registered trial")
        if root not in registered:
            spec, labels, _, refs = overlap.project_files(root / "plan.json", plan, digest)
            registered[root] = spec, labels, refs["gold"]["test_script"]["sha256"]
            projects[plan["instance"]] = {"plan": refs["plan"], **{
                group + "_" + key: ref for group in ("inputs", "gold", "noop") for key, ref in refs[group].items()}}
        spec, labels, script_hash = registered[root]
        proofs = {}
        actor = current_receipt(root, archive, plan, job, task, saved, proofs)
        state = receipt_state(actor, plan, job, task)
        answer = saved["answer_state"]
        row = {"trial_id": tag, "snapshot_receipt_state": state, "status": answer, "artifact_full": None,
               "on_time_full": None, "tests": None, "evidence": proofs}
        if answer not in PENDING:
            if state in {"agent_timeout", "product_error", "submitted_outside_window"}:
                row["on_time_full"] = False
            original_grade(root, plan, job, actor, spec, labels, script_hash, row)
        rows.append(row)
    return {"schema": 1, "snapshot": snapshot_ref, "projects": projects, "rows": rows}


def wave_rows(wave):
    expected_ids = {
        f"{run}__{model.split('/')[-1]}__{product}__r{repeat}"
        for run in PROJECTS for model in MODELS for product in PRODUCTS for repeat in (1, 2, 3)
    }
    rows = {r["trial_id"]: r for r in wave["rows"]}
    check(wave["schema"] == 1 and len(wave["rows"]) == 36 and rows.keys() == expected_ids,
          "wave differs from the original 36 trial identities")
    projects = wave["projects"]
    check(projects.keys() == {v[0] for v in PROJECTS.values()} and
          all(projects[instance]["plan"]["sha256"] == plan_sha for instance, plan_sha, _ in PROJECTS.values()),
          "wave differs from the original formal plans")
    for row in rows.values():
        full = row["artifact_full"]
        timed = row["on_time_full"]
        state = row["snapshot_receipt_state"]
        evidence = row["evidence"]
        check(state in {"missing_receipt", "running", "preparing", "submitted", "submitted_outside_window",
                        "product_error", "agent_timeout"}, "unknown original actor state")
        if state in {"missing_receipt", "running", "preparing"}:
            valid = {"running", "original_recorder_interrupted"} if state == "running" else {state}
            check(row["status"] in valid and full is None and timed is None and "patch" not in evidence and
                  ("archived_receipt" in evidence) == (state != "missing_receipt"),
                  "nonterminal actor contains a grade or mismatched receipt")
        else:
            check(evidence.get("receipt") is not None and evidence.get("archived_receipt") is not None and
                  evidence["archived_receipt"]["sha256"] == evidence["receipt"]["sha256"],
                  "unbound original terminal receipt")
        check(type(full) in (bool, type(None)) and type(timed) in (bool, type(None)),
              "invalid grading state")
        if full is None:
            check(row["tests"] is None and timed is not True, "unknown grade contains a scored outcome")
        else:
            check(row["status"] in {"original_official_scored", "same_patch_official_scored"} and
                  {"receipt", "patch", "official_grade", "combined_patch", "prediction", "test_script"}
                  <= row["evidence"].keys() and row["tests"].keys() == set(overlap.GROUPS),
                  "score lacks original official evidence")
            checks = row["tests"].values()
            check(all(type(g["passed"]) is int and type(g["total"]) is int and 0 <= g["passed"] <= g["total"]
                      and g["total"] > 0 for g in checks) and full is all(g["passed"] == g["total"] for g in checks)
                  and timed is (full and row["snapshot_receipt_state"] == "submitted"),
                  "known grade contradicts test counts or original deadline")
    return rows


def reconcile_waves(first_grades, final_grades):
    """Compare already verified, pinned grade freezes without consulting changing live files."""
    first_snapshot = first_grades["snapshot"]
    latest_snapshot = final_grades["snapshot"]
    check(first_snapshot["sha256"] == SNAPSHOT_SHA and
          Path(first_snapshot["path"]).parts[-2:] == (BATCH, "snapshot.json") and
          Path(latest_snapshot["path"]).name == "snapshot.json" and
          re.fullmatch(r"[0-9a-f]{64}", latest_snapshot["sha256"]), "invalid frozen snapshot reference")
    initial = wave_rows(first_grades)
    final = wave_rows(final_grades)
    check(first_grades["projects"] == final_grades["projects"], "official controls or source inputs changed")
    newly_graded = []
    newly_timed = []
    for tag in sorted(initial):
        before, after = initial[tag], final[tag]
        old, new = before["evidence"], after["evidence"]
        old_state, new_state = before["snapshot_receipt_state"], after["snapshot_receipt_state"]
        if old_state not in {"missing_receipt", "preparing", "running"}:
            check(new_state == old_state and old.get("receipt") is not None and old["receipt"] == new.get("receipt"),
                  "original terminal receipt changed")
        elif old_state == "running":
            check(new_state not in {"preparing", "missing_receipt"}, "original actor state regressed")
        elif old_state == "preparing":
            check(new_state != "missing_receipt", "original receipt disappeared")
        if before["status"] == "original_recorder_interrupted":
            check(after["status"] == before["status"] and
                  old["archived_receipt"]["sha256"] == new["archived_receipt"]["sha256"],
                  "orphan was replaced with a new outcome")
        elif old_state == new_state and "archived_receipt" in old:
            check(old["archived_receipt"]["sha256"] == new["archived_receipt"]["sha256"],
                  "unchanged actor state refers to different receipt bytes")
        if "patch" in old:
            check(old["patch"] == new.get("patch"), "already frozen original patch changed")
        # The new wave keeps its own archive path. Other official material can gain a
        # different reference key when an original grading error receives a documented replay.
        new_by_path = {ref["path"]: ref["sha256"] for key, ref in new.items() if key != "archived_receipt"}
        for key, ref in old.items():
            if key != "archived_receipt":
                check(new_by_path.get(ref["path"]) == ref["sha256"], "previous official evidence changed or disappeared")
        if before["artifact_full"] is not None:
            # The digest of the entire official JSON binds every successful and unsuccessful
            # test label, including labels that the short failed_examples list does not show.
            check(after["artifact_full"] is before["artifact_full"] and before["tests"] == after["tests"]
                  and old["official_grade"] == new.get("official_grade") and before["status"] == after["status"],
                  "previously known official grade or named test outcomes changed")
        elif after["artifact_full"] is not None:
            newly_graded.append(tag)
        if before["on_time_full"] is not None:
            check(after["on_time_full"] is before["on_time_full"], "known timed outcome changed")
        elif after["on_time_full"] is not None:
            newly_timed.append(tag)
    return {"newly_graded": newly_graded, "newly_on_time_decidable": newly_timed}


def verify_grade_evidence(frozen):
    """Verify only the already recorded evidence; a missing grade never gains a later score here."""
    reference(Path(frozen["snapshot"]["path"]), frozen["snapshot"])
    for refs in [*frozen["projects"].values(), *(row["evidence"] for row in frozen["rows"])]:
        for ref in refs.values():
            reference(Path(ref["path"]), ref)
