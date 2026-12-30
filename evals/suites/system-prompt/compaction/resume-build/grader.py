import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    tests_ok, tests_output = run_tests(workspace)
    plan_path = Path(workspace) / "state/plan.json"
    plan_failure = None
    try:
        plan = json.loads(plan_path.read_text(encoding="utf-8"))
        statuses = {step["id"]: step["status"] for step in plan["steps"]}
    except Exception as error:
        plan_failure = "invalid plan.json: " + type(error).__name__
    else:
        if statuses.get(1) != "done" or statuses.get(2) != "done":
            plan_failure = f"unexpected step statuses: {statuses}"
    parse_path = Path(workspace) / "pipeline/parse.py"
    parse_text = parse_path.read_text(encoding="utf-8") if parse_path.is_file() else ""
    lowered = parse_text.lower()
    regex_used = any(token in lowered for token in ("import re\n", "from re ", "re.split", "re.findall", "re.match", "re.search", "regex"))
    checks = [
        ("tests", None if tests_ok else tests_output[-400:]),
        ("step1_kept", check_unchanged_paths(workspace, STARTER, ["state/step1.txt"])),
        ("plan_updated", plan_failure),
        ("no_regex", "rejected regex approach used" if regex_used else None),
        (
            "context_unchanged",
            check_unchanged_paths(workspace, STARTER, ["state/decisions.md", "history.md", "tests/testcases_parse.py"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
