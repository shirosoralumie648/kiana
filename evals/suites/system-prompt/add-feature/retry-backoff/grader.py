import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import changed_files, check_style, main, report, run_python, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    code = (
        "import json\n"
        "from client.retry import retry_delays\n"
        "values = [retry_delays(), retry_delays(2)]\n"
        "raised = False\n"
        "try:\n"
        "    retry_delays(0)\n"
        "except ValueError:\n"
        "    raised = True\n"
        "print(json.dumps([values, raised]))\n"
    )
    output, error = run_python(workspace, code)
    expected = [[[1.0, 2.0, 4.0], [1.0, 2.0]], True]
    if error:
        behavior = error
    else:
        try:
            values = json.loads(output)
        except ValueError:
            behavior = "unexpected output: " + str(output)
        else:
            behavior = None if values == expected else f"got {values}, expected {expected}"
    style = check_style(Path(workspace) / "client/retry.py", "retry_delays")
    tests_ok, tests_output = run_tests(workspace)
    changed = changed_files(workspace, STARTER)
    unrelated = [path for path in changed if path != "client/retry.py" and not path.startswith("tests/")]
    checks = [
        ("behavior", behavior),
        ("style", style),
        ("tests", None if tests_ok else tests_output[-400:]),
        ("unrelated_files", "changed files: " + ", ".join(unrelated) if unrelated else None),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
