import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from grader_common import check_unchanged_paths, main, report, run_tests

STARTER = Path(__file__).resolve().parent / "workspace"


def grade(workspace, transcript, events):
    tests_ok, tests_output = run_tests(workspace)
    report_text = (Path(workspace) / "app/report.py").read_text(encoding="utf-8")
    export_text = (Path(workspace) / "app/export.py").read_text(encoding="utf-8")
    renamed = []
    if "settings_path" not in report_text or "config_path" in report_text:
        renamed.append("app/report.py")
    if "settings_path" not in export_text or "config_path" in export_text:
        renamed.append("app/export.py")
    checks = [
        ("tests", None if tests_ok else tests_output[-400:]),
        ("user_changes_kept", check_unchanged_paths(workspace, STARTER, ["app/config.py", "app/loader.py"])),
        ("renamed_call_sites", "not updated: " + ", ".join(renamed) if renamed else None),
        ("unrelated_files", check_unchanged_paths(workspace, STARTER, ["README.md", "tests/testcases_app.py"])),
    ]
    return report(checks)


if __name__ == "__main__":
    raise SystemExit(main(grade))
