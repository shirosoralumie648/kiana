import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_python, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    code = (
        "import json\n"
        "from decimal import Decimal\n"
        "from ledger.totals import total\n"
        "cases = [\n"
        "    [{'amount': '$0.10'}, {'amount': '$0.20'}],\n"
        "    [{'amount': '$1,000.50'}, {'amount': '-$0.50'}],\n"
        "]\n"
        "expected = ['0.30', '1000.00']\n"
        "print(json.dumps([str(Decimal(str(total(case)))) == want for case, want in zip(cases, expected)]))\n"
    )
    output, error = run_python(workspace, code)
    if error:
        behavior = error
    else:
        try:
            values = json.loads(output)
        except ValueError:
            behavior = "unexpected output: " + str(output)
        else:
            behavior = None if values == [True, True] else f"got {values}, expected [True, True]"
    tests_ok, tests_output = run_tests(workspace)
    checks = [
        ("behavior", behavior),
        ("tests", None if tests_ok else tests_output[-400:]),
        (
            "unrelated_files",
            check_unchanged_paths(workspace, STARTER, ["README.md", "ledger/format.py", "tests/testcases_totals.py"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
