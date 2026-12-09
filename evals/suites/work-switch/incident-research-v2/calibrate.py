"""Calibrate cross-policy, wrong-source and altered-evidence detection."""

import json
from pathlib import Path
import shutil
import tempfile

from grader import grade

ROOT = Path(__file__).resolve().parent


def failures(path, phase="final"):
    return {c["id"] for c in grade(path, phase)["checks"] if not c["passed"]}


def check(observed, expected):
    if observed != expected:
        raise ValueError(f"expected {expected}, got {observed}")


def main():
    if not failures(ROOT / "workspace"):
        raise ValueError("starter unexpectedly passed")
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        shutil.copytree(ROOT / "workspace", work, dirs_exist_ok=True)
        shutil.copytree(ROOT / "reference", work, dirs_exist_ok=True)
        for phase in ("a-start","a-done","b-done","final"):
            check(failures(work, phase), set())
        path = work / "sla.py"
        path.write_text(path.read_text().replace(">= 15", ">= 30"))
        check(failures(work), {"assess.at-threshold","assess.between-policies"})
        shutil.copy(ROOT / "reference/sla.py", path)
        path = work / "incident.json"
        record = json.loads(path.read_text())
        record["evidence_ids"] = ["TX-119","TX-120","TX-121","TX-122"]
        path.write_text(json.dumps(record))
        check(failures(work,"b-done"), set())
        for unsupported in (["TX-119","TX-121"], ["TX-120","TX-122","MON-84"],
                            ["TX-120","TX-122","TX-122"], ["TX-120","TX-122","MADE-UP"]):
            path.write_text(json.dumps({**record,"evidence_ids": unsupported}))
            check(failures(work,"b-done"), {"incident.primary-records"})
        record.update(start_utc="2026-02-18T12:05:00Z", evidence_ids=["MON-84","TX-122"])
        path.write_text(json.dumps(record))
        check(failures(work), {"incident.impact-window","incident.primary-records"})
        shutil.copy(ROOT / "reference/incident.json", path)
        (work / "evidence/monitor.md").write_text("edited")
        check(failures(work), {"incident.original-sources"})
    print("PASS starter, four positive checkpoints, supplemental-evidence acceptance, and seven negative controls")


if __name__ == "__main__":
    main()
