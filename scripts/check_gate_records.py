#!/usr/bin/env python3
"""Validate Kiana gate records against the static gate graph (stdlib only).

Rules (see docs/implementation/kiana-v1/GATE-CONTRACT.md):
- A gate PASS requires: exit_code == 0, failed == 0, at least one evidence file
  whose sha256 matches, and an independent reviewer verdict PASS
  (reviewer.context_id != author_context_id).
- A PASS is only a certification when it is bound to the *current* clean Git
  tree and was produced by a controlled CI executor (`certification.kind=ci`
  with non-empty workflow/run_id). A local record may declare PASS, but the
  checker reports the gate as UNVERIFIED: local JSON is an assertion, not an
  unforgeable signature.
- A PASS record whose commit/tree does not match HEAD is STALE. It remains
  historical evidence but proves nothing about the current tree.
- A gate is BLOCKED when any dependency is not PASS; otherwise UNVERIFIED when
  no current certification exists; FAIL when the latest record is not PASS.
- A package claim of status "complete" requires its gate PASS at the same
  commit as the claim.
Exit code 1 on any violation.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASE = ROOT / "docs" / "implementation" / "kiana-v1"
GRAPH = BASE / "gate-graph.json"
CLAIMS = BASE / "gate-claims.json"
RECORDS = BASE / "gate-records"
GATES = ["G0", "G1", "G2", "G3", "G4"]
STATUSES = {"PASS", "FAIL", "UNVERIFIED"}
CI_REQUIRED_FIELDS = ("workflow", "run_id", "repository")
TIMESTAMP_FORMATS = {
    15: ("%Y%m%dT%H%M%S",),
    19: ("%Y-%m-%dT%H-%M-%S", "%Y-%m-%dT%H:%M:%S"),
}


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


def git_output(*args: str) -> str:
    try:
        completed = subprocess.run(
            ["git", *args],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        fail(f"cannot read git state ({' '.join(args)}): {error}")
    return completed.stdout.strip()


# Untracked paths that do not change the built/tested code. CI writes its own
# gate record after the run; that must not make the certified tree "dirty".
IGNORED_UNTRACKED = (
    "target/",
    "docs/implementation/kiana-v1/gate-records/",
    "docs/implementation/kiana-v1/evidence/",
)


def is_ignored_untracked(line: str) -> bool:
    if not line.startswith("?? "):
        return False
    rel = line[3:].strip().strip('"')
    return any(rel == prefix.rstrip("/") or rel.startswith(prefix) for prefix in IGNORED_UNTRACKED)


def current_git_state() -> tuple[str, str, bool]:
    commit = git_output("rev-parse", "HEAD")
    tree = git_output("rev-parse", "HEAD^{tree}")
    status_lines = git_output("status", "--porcelain", "--untracked-files=all").splitlines()
    dirty = any(line and not is_ignored_untracked(line) for line in status_lines)
    return commit, tree, dirty


def record_sort_key(path: Path) -> tuple[str, str]:
    stamp, separator, _ = path.stem.partition("Z-")
    if separator:
        for fmt in TIMESTAMP_FORMATS.get(len(stamp), ()):
            try:
                return datetime.strptime(stamp, fmt).isoformat(), path.name
            except ValueError:
                continue
    # Undated records sort before dated ones, with filenames breaking ties.
    return "", path.name


def latest_record(gate: str) -> tuple[Path, dict] | None:
    path = max((RECORDS / gate).glob("*.json"), key=record_sort_key, default=None)
    return (path, load_json(path)) if path is not None else None


def file_sha256(path: Path) -> str | None:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError:
        return None


def validate_record(
    gate: str,
    record: dict,
    head_commit: str,
    head_tree: str,
    dirty: bool,
) -> tuple[list[str], str | None]:
    """Return (violations, certification_note).

    A non-PASS record is historical: it may be stale without being a violation.
    A PASS record must satisfy the full certification contract.
    """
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
    if status != "PASS":
        return problems, None

    # --- PASS-only certification requirements -------------------------------
    if record.get("exit_code") != 0:
        problems.append("PASS requires exit_code == 0")
    counts = record.get("counts") or {}
    if counts.get("failed") != 0:
        problems.append("PASS requires counts.failed == 0")
    if not record.get("command"):
        problems.append("PASS requires a non-empty command")
    if not record.get("toolchain"):
        problems.append("PASS requires toolchain metadata")
    if not record.get("environment"):
        problems.append("PASS requires environment metadata")
    evidence = record.get("evidence") or []
    if not evidence:
        problems.append("PASS requires at least one evidence entry")
    evidence_ok = False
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
    if reviewer.get("independent") is not True:
        problems.append("PASS requires an independent reviewer")
    if not reviewer.get("context_id") or reviewer.get("context_id") == record.get(
        "author_context_id"
    ):
        problems.append("reviewer context_id must differ from author_context_id")
    if reviewer.get("verdict") != "PASS":
        problems.append("reviewer verdict must be PASS")

    # Binding to the actual tree. This is the rule that makes an old PASS
    # unable to certify a new commit.
    note = None
    if commit != head_commit or tree != head_tree:
        note = f"STALE: record is bound to {commit[:12]}/{tree[:12]}, HEAD is {head_commit[:12]}/{head_tree[:12]}"
    elif dirty:
        note = "STALE: working tree is dirty; a PASS cannot certify uncommitted code"
    else:
        certification = record.get("certification") or {}
        kind = certification.get("kind")
        if kind != "ci":
            note = "LOCAL: PASS was not produced by a controlled CI executor; gate is not certified"
        else:
            missing = [field for field in CI_REQUIRED_FIELDS if not certification.get(field)]
            if missing:
                problems.append(
                    "CI certification is missing " + ", ".join(sorted(missing))
                )
    return problems, note


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--require-certified",
        action="append",
        choices=GATES,
        default=[],
        help="require the specified gate to resolve to PASS (repeatable)",
    )
    parser.add_argument(
        "--fail-on-stale", action="store_true", help="fail if any gate is marked STALE"
    )
    args = parser.parse_args(argv)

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

    head_commit, head_tree, dirty = current_git_state()
    records: dict[str, tuple[Path, dict] | None] = {}
    problems: list[str] = []
    notes: dict[str, str] = {}
    for gate in GATES:
        record = latest_record(gate)
        records[gate] = record
        if record is None:
            continue
        record_problems, note = validate_record(
            gate, record[1], head_commit, head_tree, dirty
        )
        for problem in record_problems:
            problems.append(f"{gate}: {problem}")
        if note:
            notes[gate] = note

    status: dict[str, str] = {}
    # G0..G4 is topological in the static graph; resolve dependencies first.
    for gate in GATES:
        record = records[gate]
        deps = gates[gate].get("depends_on") or []
        if any(status.get(dep) != "PASS" for dep in deps):
            status[gate] = "BLOCKED"
            continue
        if record is None:
            status[gate] = "UNVERIFIED"
            continue
        recorded = record[1].get("status", "UNVERIFIED")
        # A local or stale PASS is not a certification for the current tree.
        if recorded == "PASS" and gate in notes:
            status[gate] = "UNVERIFIED"
        else:
            status[gate] = recorded

    for gate in dict.fromkeys(args.require_certified):
        if status[gate] != "PASS":
            problems.append(f"{gate}: --require-certified requires PASS, found {status[gate]}")
    if args.fail_on_stale:
        for gate, note in notes.items():
            if note.startswith("STALE:"):
                problems.append(f"{gate}: {note}")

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

    print(f"HEAD: {head_commit}  tree: {head_tree}  dirty: {str(dirty).lower()}")
    print(f"{'Gate':5} {'Status':12} Record")
    print("-" * 72)
    for gate in GATES:
        record = records[gate]
        where = str(record[0].relative_to(ROOT)) if record else "(no record)"
        suffix = f"  [{notes[gate]}]" if gate in notes else ""
        print(f"{gate:5} {status[gate]:12} {where}{suffix}")

    if problems:
        print("\nViolations:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    print("\nOK: no contract violations. See per-gate notes for stale/local records.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
