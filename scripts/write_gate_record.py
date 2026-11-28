#!/usr/bin/env python3
"""Write a Kiana gate record bound to the current Git commit/tree.

The record is evidence, not an authority: `certification.kind=local` never
certifies a PASS (the checker downgrades it to UNVERIFIED). Only a controlled
CI executor may write `kind=ci`, and even that is trustworthy only because the
repository requires the CI job / branch protection, not because of anything
inside the JSON.

Usage:
  python3 scripts/write_gate_record.py --gate G0 --status PASS \
    --command "cargo nextest run ..." --exit-code 0 \
    --passed 100 --failed 0 --evidence evidence/G0/run.log \
    --reviewer-json '{"id":"reviewer","context_id":"ctx-2","independent":true,"verdict":"PASS"}' \
    [--certification ci|local] [--notes "..."]

CI mode requires GITHUB_ACTIONS=true and populated GITHUB_WORKFLOW,
GITHUB_RUN_ID and GITHUB_REPOSITORY variables.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASE = ROOT / "docs" / "implementation" / "kiana-v1"
RECORDS = BASE / "gate-records"


def run(*args: str) -> str:
    completed = subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True
    )
    return completed.stdout.strip()


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--gate", required=True, choices=["G0", "G1", "G2", "G3", "G4"])
    parser.add_argument("--status", required=True, choices=["PASS", "FAIL", "UNVERIFIED"])
    parser.add_argument("--command", required=True)
    parser.add_argument("--exit-code", required=True, type=int)
    parser.add_argument("--passed", type=int, default=0)
    parser.add_argument("--failed", type=int, default=0)
    parser.add_argument("--skipped", type=int, default=0)
    parser.add_argument("--flaky", type=int, default=0)
    parser.add_argument("--duration-ms", type=int, default=0)
    parser.add_argument("--evidence", action="append", default=[])
    parser.add_argument("--reviewer-json", default="{}")
    parser.add_argument("--certification", choices=["local", "ci"], default="local")
    parser.add_argument("--notes", default="")
    parser.add_argument("--author-context-id", default="")
    args = parser.parse_args(argv)

    certification = {"kind": args.certification}
    if args.certification == "ci":
        ci_fields = {
            "workflow": "GITHUB_WORKFLOW",
            "run_id": "GITHUB_RUN_ID",
            "repository": "GITHUB_REPOSITORY",
        }
        certification.update(
            {field: os.environ.get(var, "") for field, var in ci_fields.items()}
        )
        missing = []
        if os.environ.get("GITHUB_ACTIONS") != "true":
            missing.append("GITHUB_ACTIONS=true")
        missing.extend(
            var for field, var in ci_fields.items() if not certification[field].strip()
        )
        if missing:
            print(f"ERROR: CI certification requires {', '.join(missing)}", file=sys.stderr)
            return 1
        certification["sha"] = os.environ.get("GITHUB_SHA", "")

    try:
        reviewer = json.loads(args.reviewer_json)
    except json.JSONDecodeError as error:
        print(f"ERROR: invalid --reviewer-json: {error}", file=sys.stderr)
        return 1
    if args.status == "PASS" and (
        not isinstance(reviewer, dict)
        or reviewer.get("independent") is not True
        or reviewer.get("verdict") != "PASS"
        or not reviewer.get("context_id")
        or reviewer["context_id"] == args.author_context_id
    ):
        print(
            "ERROR: PASS requires an independent reviewer with verdict PASS "
            "and a non-empty context_id distinct from the author context",
            file=sys.stderr,
        )
        return 1

    commit = run("rev-parse", "HEAD")
    tree = run("rev-parse", "HEAD^{tree}")
    branch = run("branch", "--show-current")
    try:
        rustc = subprocess.run(
            ["rustc", "--version"], capture_output=True, text=True, check=True
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        rustc = "unknown"
    try:
        nextest = subprocess.run(
            ["cargo", "nextest", "--version"], capture_output=True, text=True, check=True
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        nextest = "unknown"

    evidence = []
    for raw in args.evidence:
        path = (BASE / raw).resolve()
        if not path.is_file():
            print(f"ERROR: evidence file does not exist: {raw}", file=sys.stderr)
            return 1
        evidence.append({"path": raw, "sha256": sha256(path)})

    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    record = {
        "schema": "kiana.gate-record/v1",
        "gate": args.gate,
        "status": args.status,
        "commit": commit,
        "tree": tree,
        "branch": branch,
        "toolchain": {"rustc": rustc, "nextest": nextest},
        "environment": {
            "os": platform.system().lower(),
            "cpu": str(os.cpu_count() or 0),
            "cwd": str(ROOT),
        },
        "command": args.command,
        "exit_code": args.exit_code,
        "counts": {
            "passed": args.passed,
            "failed": args.failed,
            "skipped": args.skipped,
            "flaky": args.flaky,
        },
        "duration_ms": args.duration_ms,
        "evidence": evidence,
        "reviewer": reviewer,
        "certification": certification,
        "author_context_id": args.author_context_id,
        "notes": args.notes,
    }
    directory = RECORDS / args.gate
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{stamp}-{commit[:7]}.json"
    path.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(path.relative_to(ROOT))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
