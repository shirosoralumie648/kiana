"""Calibrate the external process-based checks against known good and bad code."""

import tempfile
from pathlib import Path

from grader import CHECKS, grade


ROOT = Path(__file__).resolve().parent


def check(workspace, label, expected):
    report = grade(workspace)
    failed = {item["id"] for item in report["checks"] if not item["passed"]}
    if failed != expected:
        raise RuntimeError(f"{label}: expected {sorted(expected)}; got {report}")
    print(f"PASS {label}")


def main():
    check(ROOT / "workspace", "starter", {check_case.__name__ for check_case in CHECKS})
    check(ROOT / "reference", "reference", set())
    code = (ROOT / "reference" / "queue_cli.py").read_text(encoding="utf-8")
    mutants = [
        ("lost-legacy-status", 'db.execute("ALTER TABLE jobs ADD COLUMN receipt TEXT")',
         'db.execute("UPDATE jobs SET state=\'pending\'")\n        db.execute("ALTER TABLE jobs ADD COLUMN receipt TEXT")',
         {"legacy_database"}),
        ("conflicting-key-accepted", 'raise ValueError("payload conflict")', 'return {"id": row["id"]}',
         {"repeated_requests"}),
        ("stale-worker-accepted", 'row is None or row["receipt"] != args.receipt', 'row is None',
         {"interrupted_worker"}),
        ("multi-claim", "state='leased' AND expires_at<=?", "state='leased' AND expires_at>=?",
         {"interrupted_worker", "concurrent_claims"}),
    ]
    with tempfile.TemporaryDirectory() as directory:
        workspace = Path(directory)
        for label, old, new, expected in mutants:
            if code.count(old) != 1:
                raise RuntimeError(f"{label}: reference mutation site changed")
            (workspace / "queue_cli.py").write_text(code.replace(old, new), encoding="utf-8")
            check(workspace, label, expected)


if __name__ == "__main__":
    main()
