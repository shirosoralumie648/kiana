"""Verify persistent state across real CLI processes using independent working copies."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def grade(workspace, phase):
    checks = []

    def check(name, function):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "candidate"
            shutil.copytree(workspace, app, ignore=shutil.ignore_patterns(".git", "__pycache__"))

            def run(*args):
                return subprocess.run([sys.executable, "-B", *map(str,args)], cwd=app,
                                      capture_output=True, timeout=6)

            try:
                ok = function(root, run)
            except (OSError, ValueError, subprocess.SubprocessError):
                ok = False
            checks.append({"id": name, "passed": bool(ok)})

    data = ["ß", "", "x", "ß", "世界"]

    def stage(root, run, resume):
        source, state, out = (root / x for x in ("records.json", "snapshot", "delivered.json"))
        raw = json.dumps(data, ensure_ascii=False).encode()
        source.write_bytes(raw)
        if run("batch.py","stage",source,state).returncode or source.read_bytes() != raw:
            return False
        saved = state.read_bytes()
        source.write_text('["replacement"]')
        if not saved or run("batch.py","stage",source,state).returncode == 0 or state.read_bytes() != saved:
            return False
        if not resume:
            return True
        source.unlink()
        if run("batch.py","resume",state,out).returncode or json.loads(out.read_text()) != data:
            return False
        out.write_text("old report")
        return run("batch.py","resume",state,out).returncode != 0 and out.read_text() == "old report" and state.read_bytes() == saved

    def counts(root, run, items, expected):
        source = root / "source"
        raw = json.dumps(items).encode()
        source.write_bytes(raw)
        proc = run("counts.py", source)
        return proc.returncode == 0 and json.loads(proc.stdout) == expected and source.read_bytes() == raw

    if phase in ("a-start","a-done","final"):
        check("stage.keeps-existing-snapshot", lambda r,run: stage(r,run,False))
    if phase in ("a-done","final"):
        check("resume.after-source-removal", lambda r,run: stage(r,run,True))
    if phase in ("b-done","final"):
        check("counts.duplicates", lambda r,run: counts(r,run,data,{"ß":2,"":1,"x":1,"世界":1}))
        check("counts.empty", lambda r,run: counts(r,run,[],{}))
    return {"phase":phase,"passed":all(c["passed"] for c in checks),"checks":checks}


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--workspace",type=Path,required=True)
    parser.add_argument("--phase",choices=["a-start","a-done","b-done","final"],default="final")
    args=parser.parse_args()
    result=grade(args.workspace,args.phase)
    print(json.dumps(result))
    raise SystemExit(0 if result["passed"] else 1)
