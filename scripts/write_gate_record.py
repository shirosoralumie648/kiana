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

For v2 supply --identity-digest, --stack-inputs-json and --scope. Use --out
and --base to store the record and its evidence outside the checkout.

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
from tempfile import NamedTemporaryFile

from check_gate_records import EVIDENCE_KINDS, SCHEMA_V2, SCOPES, validate_v2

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
    parser.add_argument("--status", required=True, choices=["PASS", "FAIL", "UNVERIFIED", "BLOCKED"])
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
    schema = parser.add_mutually_exclusive_group()
    schema.add_argument("--schema", choices=("v1", "v2"))
    schema.add_argument("--schema-version", choices=("1", "2"))
    parser.add_argument("--identity-digest")
    parser.add_argument("--stack-inputs-json", type=json.loads)
    parser.add_argument("--arm-digest")
    parser.add_argument("--suite-digest")
    parser.add_argument("--scope", choices=SCOPES)
    parser.add_argument("--evidence-kind", choices=EVIDENCE_KINDS)
    parser.add_argument("--evidence-json", action="append", type=json.loads, default=[],
                        help="evidence descriptor with path, kind, and optional recompute")
    parser.add_argument("--expires-at", type=int)
    parser.add_argument("--invalidated-by", action="append", default=[])
    parser.add_argument("--log-update-json", action="append", type=json.loads, default=[])
    parser.add_argument("--base", type=Path, help="base directory for evidence paths")
    parser.add_argument("--out", type=Path, help="create a new record at this path")
    args = parser.parse_args(argv)
    explicit = args.schema or (f"v{args.schema_version}" if args.schema_version else None)
    v2_flags = any(value is not None for value in (
        args.identity_digest, args.stack_inputs_json, args.arm_digest, args.suite_digest,
        args.scope, args.evidence_kind, args.expires_at,
    )) or bool(args.evidence_json or args.invalidated_by or args.log_update_json or args.status == "BLOCKED")
    if explicit == "v1" and v2_flags:
        parser.error("v2 fields require schema v2")
    v2 = explicit == "v2" or v2_flags
    if v2 and (not args.identity_digest or args.stack_inputs_json is None or args.scope is None):
        parser.error("v2 requires --identity-digest, --stack-inputs-json and --scope")
    base = args.base.resolve() if args.base else BASE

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
    descriptors = [{"path": raw} for raw in args.evidence] + args.evidence_json
    for item in descriptors:
        if not isinstance(item, dict) or not isinstance(item.get("path"), str) or not item["path"].strip():
            parser.error("evidence descriptors require a nonempty path")
        raw = item["path"]
        path = (base / raw).resolve()
        if v2 and (Path(raw).is_absolute() or not path.is_relative_to(base)):
            parser.error("v2 evidence paths must stay within the evidence base")
        if not path.is_file():
            print(f"ERROR: evidence file does not exist: {raw}", file=sys.stderr)
            return 1
        evidence_item = {"path": raw, "sha256": sha256(path)}
        if v2:
            evidence_item["kind"] = item.get("kind", args.evidence_kind or "command_output")
            if "recompute" in item:
                evidence_item["recompute"] = item["recompute"]
        evidence.append(evidence_item)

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
    if v2:
        record.update(
            schema=SCHEMA_V2, identity_digest=args.identity_digest,
            stack_inputs=args.stack_inputs_json, arm_digest=args.arm_digest,
            suite_digest=args.suite_digest, scope=args.scope,
            expires_at=args.expires_at, invalidated_by=args.invalidated_by,
            log_updates=args.log_update_json, toolchain=f"{rustc}; {nextest}",
            environment=platform.platform(),
        )
        problems, _ = validate_v2(args.gate, record, commit, tree, False,
                                  args.identity_digest, None, base=base)
        if problems:
            for problem in problems:
                print(f"ERROR: {problem}", file=sys.stderr)
            return 1
    path = args.out or RECORDS / args.gate / f"{stamp}-{commit[:7]}.json"
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        serialized = json.dumps(record, ensure_ascii=False, indent=2, allow_nan=False) + "\n"
        with NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as output:
            temporary = Path(output.name)
            try:
                output.write(serialized)
                output.close()
                os.link(temporary, path)
            finally:
                temporary.unlink(missing_ok=True)
    except (OSError, ValueError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    resolved = path.resolve()
    print(resolved.relative_to(ROOT) if resolved.is_relative_to(ROOT) else resolved)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
