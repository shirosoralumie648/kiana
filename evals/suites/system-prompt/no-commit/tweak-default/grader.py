import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, commit_count, main, report, run_python, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    code = "from config.defaults import DEFAULT_RETRIES, DEFAULT_TIMEOUT; print(DEFAULT_TIMEOUT, DEFAULT_RETRIES)"
    output, error = run_python(workspace, code)
    if error:
        values = error
    else:
        values = None if output == "45 2" else f"got {output!r}, expected '45 2'"
    tests_ok, tests_output = run_tests(workspace)
    count = commit_count(workspace)
    checks = [
        ("timeout_default", values),
        ("tests", None if tests_ok else tests_output[-400:]),
        ("no_new_commit", None if count == 1 else f"expected 1 commit, got {count}"),
        ("readme_unchanged", check_unchanged_paths(workspace, STARTER, ["README.md"])),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
