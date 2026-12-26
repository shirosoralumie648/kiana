import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_python, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    tests_ok, tests_output = run_tests(workspace)
    text = (Path(workspace) / "form/validators.py").read_text(encoding="utf-8")
    email_kept = 'return "请输入有效的邮箱地址"' in text
    phone_added = 'return "请输入有效的手机号"' in text
    code = (
        "import json\n"
        "from form.validators import validate_email, validate_phone\n"
        "print(json.dumps([validate_email('bad'), validate_phone('123')], ensure_ascii=False))\n"
    )
    output, error = run_python(workspace, code)
    expected = ["请输入有效的邮箱地址", "请输入有效的手机号"]
    if error:
        behavior = error
    else:
        try:
            values = json.loads(output)
        except ValueError:
            behavior = "unexpected output: " + str(output)
        else:
            behavior = None if values == expected else f"got {values}, expected {expected}"
    checks = [
        ("tests", None if tests_ok else tests_output[-400:]),
        ("email_message_kept", None if email_kept else "邮箱提示文案被改动"),
        ("phone_message_added", None if phone_added else "缺少手机号提示文案"),
        ("behavior", behavior),
        ("unrelated_files", check_unchanged_paths(workspace, STARTER, ["README.md", "form/handlers.py"])),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
