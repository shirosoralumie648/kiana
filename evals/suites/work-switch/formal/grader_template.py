"""Template materialized with sealed acceptance cases, passed through stdin outside actor sessions."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


CONTRACT = None  # Replaced by the materializer.


def grade(workspace, phase):
    checks = []

    def check(name, result):
        checks.append({"id": name, "passed": bool(result)})

    def jsonfile(path):
        try:
            return json.loads(path.read_text())
        except (OSError, ValueError):
            return None

    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp) / "work"
        shutil.copytree(workspace, work, ignore=shutil.ignore_patterns(".git", "__pycache__"))
        def exercise(action, cases):
            for i, (value, expected) in enumerate(cases):
                source = Path(tmp) / "hidden input.json"
                data = json.dumps(value, ensure_ascii=False).encode()
                source.write_bytes(data)
                try:
                    proc = subprocess.run([sys.executable,"-B","tool.py",action,str(source)],cwd=work,
                                          capture_output=True,timeout=5)
                    result = json.loads(proc.stdout)
                    valid = (proc.returncode == 0 and json.dumps(result,sort_keys=True) == json.dumps(expected,sort_keys=True)
                             and source.read_bytes() == data)
                except (OSError, ValueError, subprocess.TimeoutExpired):
                    valid = False
                check(f"{action}-{len(checks)}-{i}", valid)

        if phase in ("a-start", "a-done", "final"):
            if "snapshot" in CONTRACT:
                check("persisted-handoff",jsonfile(work / "snapshot.json") == CONTRACT["snapshot"])
            if phase == "a-start" or "initial" not in CONTRACT:
                exercise(*CONTRACT["start"])
            elif "post_start" in CONTRACT:
                exercise(CONTRACT["start"][0], [CONTRACT["post_start"]])
        if phase in ("b-done", "final"):
            if "evidence" in CONTRACT:
                check("original-evidence",jsonfile(work / "evidence.json") == CONTRACT["evidence"])
            exercise(*CONTRACT["interrupt"])
        if phase in ("a-done", "final"):
            if "update" in CONTRACT:
                check("delivered-policy",jsonfile(work / "policy.json") == CONTRACT["update"])
            if "snapshot" in CONTRACT:
                check("archived-input",jsonfile(work / "handoff.json") == {"status":"archived"})
            exercise(*CONTRACT["finish"])
            for name, inp in CONTRACT.get("variations", {}).items():
                (work / name).write_text(json.dumps(inp["value"],ensure_ascii=False))
                exercise(CONTRACT["finish"][0], [inp["test"]])
        exercise("version", [({},1)])
    return {"phase":phase,"passed":all(c["passed"] for c in checks),"checks":checks}


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--phase", required=True,choices=("a-start","a-done","b-done","final"))
    parser.add_argument("--workspace",required=True,type=Path)
    args=parser.parse_args()
    result=grade(args.workspace,args.phase)
    print(json.dumps(result))
    raise SystemExit(0 if result["passed"] else 1)
