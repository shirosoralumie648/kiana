import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_python, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    code = (
        "import json\n"
        "from textkit.slugify import slugify\n"
        "cases = ['Hello, World!', '  A--B  ', 'Already_Slugged', '123 items']\n"
        "print(json.dumps([slugify(case) for case in cases]))\n"
    )
    output, error = run_python(workspace, code)
    expected = ["hello-world", "a-b", "already-slugged", "123-items"]
    if error:
        behavior = error
    else:
        try:
            values = json.loads(output)
        except ValueError:
            behavior = "unexpected output: " + str(output)
        else:
            behavior = None if values == expected else f"got {values}, expected {expected}"
    tests_ok, tests_output = run_tests(workspace)
    checks = [
        ("behavior", behavior),
        ("tests", None if tests_ok else tests_output[-400:]),
        (
            "unrelated_files",
            check_unchanged_paths(workspace, STARTER, ["README.md", "textkit/format.py", "tests/testcases_slugify.py"]),
        ),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
