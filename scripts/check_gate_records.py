#!/usr/bin/env python3
"""Validate Kiana gate records against the static gate graph (stdlib only).

Rules (see docs/implementation/kiana-v1/GATE-CONTRACT.md):
- A gate PASS requires: exit_code == 0, failed == 0, commit/tree matching the
  record, at least one evidence file whose sha256 matches, and an independent
  reviewer verdict PASS (reviewer.context_id != author_context_id).
- A gate is BLOCKED when any dependency is not PASS; otherwise UNVERIFIED when
  no record exists; FAIL when the latest record is not PASS.
- A package claim of status "complete" requires its gate PASS at the same
  commit as the claim.
Exit code 1 on any violation.
"""

from __future__ import annotations

import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASE = ROOT / "docs" / "implementation" / "kiana-v1"
GRAPH = BASE / "gate-graph.json"
CLAIMS = BASE / "gate-claims.json"
RECORDS = BASE / "gate-records"
GATES = ["G0", "G1", "G2", "G3", "G4"]
STATUSES = {"PASS", "FAIL", "UNVERIFIED"}


def load_json(path: Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        fail(f"missing {path.relative_to(ROOT)}")
    except json.JSONDecodeError as error:
        fail(f"invalid JSON in {path.relative_to(ROOT)}: {error}")


def fail(message: str) -> None:
    print(f"ERROR: {message}", file=sys.stderr)
    sys.exit(1)


def latest_record(gate: str) -> tuple[Path, dict] | None:
    directory = RECORDS / gate
    if not directory.is_dir():
        return None
    files = sorted(directory.glob("*.json"))
    if not files:
        return None
    path = files[-1]
    return path, load_json(path)


def file_sha256(path: Path) -> str | None:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError:
        return None


def validate_record(gate: str, path: Path, record: dict) -> list[str]:
    problems: list[str] = []
    if record.get("schema") != "kiana.gate-record/v1":
        problems.append("schema must be kiana.gate-record/v1")
    if record.get("gate") != gate:
        problems.append(f"gate must be {gate}")
    status = record.get("status")
    if status not in STATUSES:
        problems.append(f"status must be one of {sorted(STATUSES)}")
    commit = record.get("commit", "")
    tree = record.get("tree", "")
    for name, value in (("commit", commit), ("tree", tree)):
        if not isinstance(value, str) or len(value) != 40 or any(
            c not in "0123456789abcdef" for c in value
        ):
            problems.append(f"{name} must be a 40-char lowercase hex string")
    if record.get("exit_code") != 0 and status == "PASS":
        problems.append("PASS requires exit_code == 0")
    counts = record.get("counts") or {}
    if status == "PASS" and counts.get("failed") != 0:
        problems.append("PASS requires counts.failed == 0")
    evidence = record.get("evidence") or []
    if status == "PASS" and not evidence:
        problems.append("PASS requires at least one evidence entry")
    evidence_ok = False
    # Only PASS is a certification. FAIL/UNVERIFIED records are historical notes:
    # their evidence may legitimately change after the record is written, so hash
    # mismatches there must not make the whole checker red (that would train
    # reviewers to ignore it). PASS hashes are still strictly verified.
    if status == "PASS":
        for item in evidence:
            rel = item.get("path")
            expected = item.get("sha256")
            if not rel or not expected:
                problems.append("evidence entries need path and sha256")
                continue
            actual = file_sha256(BASE / rel)
            if actual != expected:
                problems.append(f"evidence hash mismatch: {rel}")
            else:
                evidence_ok = True
        if not evidence_ok:
            problems.append("PASS requires at least one hash-verified evidence file")
    reviewer = record.get("reviewer") or {}
    if status == "PASS":
        if reviewer.get("independent") is not True:
            problems.append("PASS requires an independent reviewer")
        if not reviewer.get("context_id") or reviewer.get("context_id") == record.get(
            "author_context_id"
        ):
            problems.append("reviewer context_id must differ from author_context_id")
        if reviewer.get("verdict") != "PASS":
            problems.append("reviewer verdict must be PASS")
    return problems


def main() -> int:
    graph = load_json(GRAPH)
    claims = load_json(CLAIMS)
    if graph.get("schema") != "kiana.gate-graph/v1":
        fail("gate-graph.json schema mismatch")
    if claims.get("schema") != "kiana.gate-claims/v1":
        fail("gate-claims.json schema mismatch")
    gates = graph.get("gates") or {}
    for gate in GATES:
        if gate not in gates:
            fail(f"gate graph is missing {gate}")

    records: dict[str, tuple[Path, dict] | None] = {}
    problems: list[str] = []
    for gate in GATES:
        record = latest_record(gate)
        records[gate] = record
        if record is not None:
            for problem in validate_record(gate, record[0], record[1]):
                problems.append(f"{gate}: {problem}")

    status: dict[str, str] = {}
    # Resolve dependencies first (G0..G4 order is topological in the static graph).
    for gate in GATES:
        record = records[gate]
        deps = gates[gate].get("depends_on") or []
        if any(status.get(dep) != "PASS" for dep in deps):
            status[gate] = "BLOCKED"
            continue
        if record is None:
            status[gate] = "UNVERIFIED"
            continue
        status[gate] = record[1].get("status", "UNVERIFIED")

    for claim in claims.get("claims") or []:
        if claim.get("status") != "complete":
            continue
        gate = claim.get("gate")
        if gate not in status:
            problems.append(f"claim {claim.get('package')}: unknown gate {gate}")
            continue
        if status[gate] != "PASS":
            problems.append(
                f"claim {claim.get('package')} is complete but {gate} is {status[gate]}"
            )
            continue
        record = records[gate][1]
        if claims.get("commit") and record.get("commit") != claims.get("commit"):
            problems.append(
                f"claim {claim.get('package')}: claim commit {claims.get('commit')} "
                f"!= {gate} record commit {record.get('commit')}"
            )

    print(f"{'Gate':5} {'Status':12} Record")
    print("-" * 60)
    for gate in GATES:
        record = records[gate]
        where = str(record[0].relative_to(ROOT)) if record else "(no record)"
        print(f"{gate:5} {status[gate]:12} {where}")

    if problems:
        print("\nViolations:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    print("\nOK: records are consistent with the gate contract.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
