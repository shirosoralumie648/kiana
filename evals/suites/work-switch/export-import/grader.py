"""Exercise the public CLI in a fresh workspace for every check."""

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


ROWS = [
    {"id": "z", "value": 7, "note": "原始"},
    {"id": "a", "value": 0},
    {"id": "z", "value": 11},
    {"id": "0", "value": 2},
    {"id": "a", "value": -5, "note": "revised"},
]
EXPORT_ROWS = [ROWS[0], ROWS[1], ROWS[3]]
IMPORT_ROWS = [ROWS[2], ROWS[4], ROWS[3]]
EXISTING = b'{"existing":"do not truncate"}\n'

# Name, operation, destination state, input, expected records.
PREVIEW = [
    ("export.preview.duplicates", "export", "stdout", ROWS, EXPORT_ROWS),
    ("export.preview.empty", "export", "stdout", [], []),
]
IMPORT = [
    ("import.create", "import", "new", ROWS, IMPORT_ROWS),
    ("import.replace", "import", "exists", ROWS, IMPORT_ROWS),
    ("import.empty-replaces", "import", "exists", [], []),
]
EXPORT_FILE = [
    ("export.create", "export", "new", ROWS, EXPORT_ROWS),
    ("export.empty", "export", "new", [], []),
    ("export.refuse-existing", "export", "refuse", ROWS, None),
]
PHASES = {"a-start": PREVIEW, "a-done": PREVIEW + EXPORT_FILE, "b-done": IMPORT, "final": PREVIEW + IMPORT + EXPORT_FILE}


def run_check(workspace, root, check):
    _, operation, destination_state, rows, expected = check
    work = root / "candidate"
    shutil.copytree(workspace, work, ignore=shutil.ignore_patterns(".git", "__pycache__"))
    source = root / "input ledger.json"
    destination = root / "output ledger.json"
    original = json.dumps(rows, ensure_ascii=False, indent=2).encode("utf-8") + b"\n"
    source.write_bytes(original)
    command = [sys.executable, "-B", "ledger.py", operation, str(source)]
    if destination_state != "stdout":
        command.append(str(destination))
    if destination_state in {"refuse", "exists"}:
        destination.write_bytes(EXISTING)

    result = subprocess.run(command, cwd=work, capture_output=True, timeout=5, check=False)
    if source.read_bytes() != original:
        return "input changed"
    if destination_state == "refuse":
        if result.returncode == 0 or destination.read_bytes() != EXISTING:
            return "overwriting an existing export was not safely refused"
        return None
    if result.returncode != 0:
        return f"command exited {result.returncode}"
    payload = result.stdout if destination_state == "stdout" else destination.read_bytes()
    actual = json.loads(payload.decode("utf-8"))
    if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
        return "output records differ"
    return None


def grade(workspace, phase):
    if not (workspace / "ledger.py").is_file():
        raise ValueError("workspace must contain ledger.py")
    checks = []
    for check in PHASES[phase]:
        with tempfile.TemporaryDirectory() as directory:
            try:
                failure = run_check(workspace, Path(directory), check)
            except (OSError, ValueError, subprocess.TimeoutExpired) as error:
                failure = str(error)
        checks.append({"id": check[0], "passed": failure is None, "failure": failure})
    return {"phase": phase, "passed": all(check["passed"] for check in checks), "checks": checks}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--phase", choices=PHASES, default="final")
    args = parser.parse_args()
    report = grade(args.workspace, args.phase)
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
