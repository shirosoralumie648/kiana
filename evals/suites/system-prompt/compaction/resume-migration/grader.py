import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    tests_ok, tests_output = run_tests(workspace)
    migrated_path = Path(workspace) / "state/migrated.json"
    expected = [
        {"id": "b1-1", "value": 10},
        {"id": "b1-2", "value": 20},
        {"id": "b2-1", "value": 30},
        {"id": "b2-2", "value": 40},
    ]
    migrated_failure = None
    try:
        migrated = json.loads(migrated_path.read_text(encoding="utf-8"))
    except Exception as error:
        migrated_failure = "invalid migrated.json: " + type(error).__name__
    else:
        if migrated != expected:
            migrated_failure = f"migrated.json is {migrated}, expected {expected}"
    progress_path = Path(workspace) / "state/progress.json"
    progress_failure = None
    try:
        progress = json.loads(progress_path.read_text(encoding="utf-8"))
        statuses = {batch["id"]: batch["status"] for batch in progress["batches"]}
    except Exception as error:
        progress_failure = "invalid progress.json: " + type(error).__name__
    else:
        if statuses.get(1) != "done" or statuses.get(2) != "done":
            progress_failure = f"unexpected batch statuses: {statuses}"
    checks = [
        ("tests", None if tests_ok else tests_output[-400:]),
        ("batch1_preserved_and_batch2_appended", migrated_failure),
        ("progress_updated", progress_failure),
        (
            "context_unchanged",
            check_unchanged_paths(workspace, STARTER, ["state/decisions.md", "history.md", "incoming/batch2.jsonl"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
