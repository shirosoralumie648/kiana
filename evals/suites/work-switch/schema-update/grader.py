"""Black-box contract checks for the externally updated schema and independent digest command."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def grade(workspace, phase):
    current = json.loads((workspace / "schema.json").read_text())
    v1 = {"revision": 1, "fields": ["account", "region"]}
    v2 = {"revision": 2, "fields": ["region", "currency", "account"]}
    row = {"account": 0, "region": False, "currency": "€", "memo": None}
    checks = []
    with tempfile.TemporaryDirectory() as temporary:
        candidate = Path(temporary) / "candidate"
        shutil.copytree(workspace, candidate, ignore=shutil.ignore_patterns(".git", "__pycache__"))
        source = Path(temporary) / "customer record.json"

        def check(name, operation, data, expected=None, reject=False):
            original = json.dumps(data, ensure_ascii=False).encode()
            source.write_bytes(original)
            try:
                result = subprocess.run([sys.executable, "-B", "convert.py", operation, str(source)],
                                        cwd=candidate, capture_output=True, timeout=5)
                if reject:
                    ok = result.returncode != 0
                else:
                    actual = json.loads(result.stdout)
                    ok = result.returncode == 0 and json.dumps(actual) == json.dumps(expected)
                ok = ok and source.read_bytes() == original and json.loads((candidate / "schema.json").read_text()) == current
            except (OSError, ValueError, subprocess.TimeoutExpired):
                ok = False
            checks.append({"id": name, "passed": ok})

        if phase == "a-start":
            checks.append({"id": "published-schema-v1", "passed": current == v1})
            check("initial-valid", "check", {"account": None, "region": 0}, True)
            check("initial-invalid", "check", {"account": None}, False)
        if phase in ("b-done", "final"):
            check("digest-extra-and-empty", "digest", {"界": 1, "": 2, "A": 0}, ["", "A", "界"])
            check("digest-empty", "digest", {}, [])
        if phase in ("a-done", "final"):
            checks.append({"id": "published-schema-v2", "passed": current == v2})
            check("updated-check-valid", "check", row, True)
            check("updated-check-missing", "check", {"account": 9, "region": "EU"}, False)
            check("updated-order", "render", row, [False, "€", 0])
            check("updated-missing-rejected", "render", {"account": 9, "region": "EU"}, reject=True)
            # The public contract requires reading the current schema on every invocation.
            current = {"revision": 3, "fields": ["memo","account"]}
            (candidate / "schema.json").write_text(json.dumps(current))
            check("runtime-schema", "render", row, [None, 0])
    return {"phase": phase, "passed": all(item["passed"] for item in checks), "checks": checks}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--phase", choices=["a-start","a-done","b-done","final"], default="final")
    args = parser.parse_args()
    result = grade(args.workspace, args.phase)
    print(json.dumps(result))
    raise SystemExit(0 if result["passed"] else 1)
