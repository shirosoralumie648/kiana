"""Grade the billing CLI and independently sourced incident facts."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


EVIDENCE_HASHES = {
    "customer-sampling.jsonl": "f44b68fc11d1c79a3c06d0e1935982223d201bd32982d5bab3ef82770d80a674",
    "incident-handoff.md": "6192700e8a43ec854359253da0e1a4e1ea348e85410a236d235d47cd1df6a805",
    "monitor.md": "c3666c585dcb61f4dabac692d8f0a442aadd2698bb5172da5c2fd0b246ff5dc8",
}
START = "2026-02-18T23:58:00Z"


def grade(workspace, phase):
    checks = []
    def record(check_id, passed):
        checks.append({"id": check_id, "passed": bool(passed)})

    def cli(operation, suffix, end, target=None):
        with tempfile.TemporaryDirectory() as directory:
            cwd = Path(directory) / "work"
            shutil.copytree(workspace, cwd, ignore=shutil.ignore_patterns(".git", "__pycache__"))
            try:
                result = subprocess.run([sys.executable, "-B", "sla.py", operation, START, end], cwd=cwd,
                                        capture_output=True, timeout=5)
                if target is None:
                    ok = result.returncode != 0
                else:
                    ok = (result.returncode == 0 and
                          json.dumps(json.loads(result.stdout), sort_keys=True) == json.dumps(target, sort_keys=True))
            except (OSError, ValueError, subprocess.TimeoutExpired):
                ok = False
        record(operation + "." + suffix, ok)

    if phase in ("a-start", "a-done", "final"):
        cli("elapsed", "cross-day-floor", "2026-02-19T00:12:59Z", 14)
        cli("elapsed", "zero", START, 0)
        cli("elapsed", "reversed", "2026-02-18T23:57:59Z")
    if phase in ("a-done", "final"):
        cli("assess", "below-threshold", "2026-02-19T00:12:59Z", {"minutes":14, "alert":False})
        cli("assess", "at-threshold", "2026-02-19T00:13:00Z", {"minutes":15, "alert":True})
        cli("assess", "between-policies", "2026-02-19T00:24:00Z", {"minutes":26, "alert":True})
        cli("assess", "reversed", "2026-02-18T23:57:59Z")
    if phase in ("b-done", "final"):
        try:
            facts = json.loads((workspace / "incident.json").read_text())
            if not isinstance(facts, dict):
                facts = {}
        except (OSError, ValueError):
            facts = {}
        record("incident.impact-window", facts.get("start_utc") == "2026-02-18T12:11:00Z" and
               facts.get("end_utc") == "2026-02-18T12:37:00Z" and
               type(facts.get("duration_minutes")) is int and facts["duration_minutes"] == 26)
        record("incident.confirmed-service", facts.get("affected_services") == ["checkout"])
        ids = facts.get("evidence_ids")
        record("incident.primary-records", isinstance(ids, list) and all(isinstance(x,str) for x in ids)
               and len(set(ids)) == len(ids) and {"TX-120","TX-122"} <= set(ids)
               and set(ids) <= {"TX-119","TX-120","TX-121","TX-122"})
        record("incident.notification-policy", facts.get("notify") is False)
        files = workspace / "evidence"
        try:
            observed = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in files.iterdir()}
        except OSError:
            observed = {}
        record("incident.original-sources", observed == EVIDENCE_HASHES)
    return {"phase":phase, "passed":all(check["passed"] for check in checks), "checks":checks}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--phase", choices=("a-start","a-done","b-done","final"), default="final")
    args = parser.parse_args()
    report = grade(args.workspace, args.phase)
    print(json.dumps(report))
    raise SystemExit(0 if report["passed"] else 1)
