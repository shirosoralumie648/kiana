#!/usr/bin/env python3
"""Validate Kiana gate records against the static gate graph (stdlib only).

Rules (see docs/wiki/reference/implementation/GATE-CONTRACT.md):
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
import re
import time
import subprocess
import sys
from datetime import datetime
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parent.parent
BASE = ROOT / "artifacts" / "gates" / "kiana-v1"
GRAPH = BASE / "gate-graph.json"
CLAIMS = BASE / "gate-claims.json"
RECORDS = BASE / "gate-records"
GATES = ["G0", "G1", "G2", "G3", "G4"]
STATUSES = {"PASS", "FAIL", "UNVERIFIED"}
CI_REQUIRED_FIELDS = ("workflow", "run_id", "repository")
SCHEMA_V2 = "kiana.gate-record/v2"
SCOPES = ("full_workspace", "targeted", "e2e", "eval", "mixed")
EVIDENCE_KINDS = ("command_output", "junit", "e2e_artifact", "eval_report")
STACK_FIELDS = (
    "model", "prompt_digest", "profile_digest", "context_policy_version",
    "tool_schema_digest", "permission_mode", "harness_version",
)
TIMESTAMP_FORMATS = {
    15: ("%Y%m%dT%H%M%S",),
    19: ("%Y-%m-%dT%H-%M-%S", "%Y-%m-%dT%H:%M:%S"),
}


def display_path(path: Path) -> Path:
    return path.relative_to(ROOT) if path.is_relative_to(ROOT) else path


def load_json(path: Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        fail(f"missing {display_path(path)}")
    except (OSError, ValueError) as error:
        fail(f"cannot read JSON in {display_path(path)}: {error}")


def fail(message: str) -> NoReturn:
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
    "artifacts/gates/kiana-v1/gate-records/",
    "artifacts/gates/kiana-v1/evidence/",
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


def latest_record(gate: str, records_dir=None) -> tuple[Path, dict] | None:
    records_dir = RECORDS if records_dir is None else records_dir
    path = max((records_dir / gate).glob("*.json"), key=record_sort_key, default=None)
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
    head_identity_digest: str | None = None,
    now_ms: int | None = None,
    *,
    base: Path | None = None,
) -> tuple[list[str], str | None]:
    """Return (violations, certification_note).

    A non-PASS record is historical: it may be stale without being a violation.
    A PASS record must satisfy the full certification contract.
    """
    if not isinstance(record, dict):
        return ["record must be an object"], None
    if record.get("schema") == SCHEMA_V2:
        return validate_v2(gate, record, head_commit, head_tree, dirty,
                           head_identity_digest, now_ms, base=base)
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
        actual = file_sha256((BASE if base is None else base) / rel)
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


def nonempty_string(value):
    return isinstance(value, str) and bool(value.strip())


def hex_digest(value, length=64):
    return isinstance(value, str) and re.fullmatch(rf"[0-9a-f]{{{length}}}", value) is not None


def validate_v2(gate, record, head_commit, head_tree, dirty, head_identity_digest, now_ms, *, base=None):
    base = BASE if base is None else base
    problems = []
    status = record.get("status")
    if record.get("gate") not in GATES or record.get("gate") != gate:
        problems.append(f"gate must be {gate}")
    if status not in (*STATUSES, "BLOCKED"):
        problems.append("invalid v2 status")
    for name in ("commit", "tree"):
        if not hex_digest(record.get(name), 40):
            problems.append(f"{name} must be a 40-char lowercase hex string")
    for name in ("identity_digest", "arm_digest", "suite_digest"):
        if (name == "identity_digest" or record.get(name) is not None) and not hex_digest(record.get(name)):
            problems.append(f"{name} must be a SHA-256 hex digest")
    stack = record.get("stack_inputs")
    prompt_key = (
        "system_prompt_digest"
        if isinstance(stack, dict) and "system_prompt_digest" in stack
        else "prompt_digest"
    )
    required_stack = tuple(
        prompt_key if name == "prompt_digest" else name for name in STACK_FIELDS
    )
    if not isinstance(stack, dict) or any(name not in stack for name in required_stack):
        problems.append("stack_inputs must contain all seven fields")
    else:
        model = stack["model"]
        if not (nonempty_string(model) or isinstance(model, dict) and model):
            problems.append("stack_inputs.model must identify the model")
        for name in (prompt_key, "profile_digest", "tool_schema_digest"):
            if not hex_digest(stack[name]):
                problems.append(f"stack_inputs.{name} must be a SHA-256 hex digest")
        version = stack["context_policy_version"]
        if not (type(version) is int and version >= 0 or nonempty_string(version)):
            problems.append("invalid stack_inputs.context_policy_version")
        for name in ("permission_mode", "harness_version"):
            if not nonempty_string(stack[name]):
                problems.append(f"stack_inputs.{name} must be nonempty")
    if record.get("scope") not in SCOPES:
        problems.append("invalid scope")
    if not isinstance(record.get("branch"), str):
        problems.append("branch must be a string")
    for name in ("toolchain", "environment", "command"):
        if not nonempty_string(record.get(name)):
            problems.append(f"{name} must be a nonempty string")
    if type(record.get("exit_code")) is not int:
        problems.append("exit_code must be an integer")
    duration = record.get("duration_ms")
    if type(duration) is not int or duration < 0:
        problems.append("duration_ms must be a nonnegative integer")
    counts = record.get("counts")
    if not isinstance(counts, dict) or any(
        type(counts.get(name)) is not int or counts[name] < 0
        for name in ("passed", "failed", "skipped", "flaky")
    ):
        problems.append("counts must contain nonnegative passed/failed/skipped/flaky integers")
    expires = record.get("expires_at")
    if expires is not None and (type(expires) is not int or expires < 0):
        problems.append("expires_at must be Unix milliseconds")
    for name, predicate in (("invalidated_by", nonempty_string), ("log_updates", lambda value: isinstance(value, dict) and bool(value))):
        items = record.get(name)
        if not isinstance(items, list) or not all(map(predicate, items)):
            problems.append(f"invalid {name} list")

    evidence = record.get("evidence")
    if not isinstance(evidence, list):
        problems.append("evidence must be a list")
    else:
        for item in evidence:
            if not isinstance(item, dict) or not nonempty_string(item.get("path")) or not hex_digest(item.get("sha256")):
                problems.append("evidence entries need path and sha256")
                continue
            if item.get("kind") not in EVIDENCE_KINDS:
                problems.append("invalid evidence kind")
            if item.get("recompute") is not None and (
                not isinstance(item["recompute"], dict) or not nonempty_string(item["recompute"].get("command"))
            ):
                problems.append("evidence recompute must specify a command")
            rel = Path(item["path"])
            path = base / rel
            try:
                contained = not rel.is_absolute() and path.resolve().is_relative_to(base.resolve())
            except (OSError, RuntimeError, ValueError):
                contained = False
            if not contained:
                problems.append(f"invalid evidence path or path escapes base: {rel}")
            elif file_sha256(path) != item["sha256"]:
                problems.append(f"evidence hash mismatch: {rel}")

    reviewer = record.get("reviewer")
    if not isinstance(reviewer, dict):
        problems.append("reviewer must be an object")
    certification = record.get("certification")
    kind = certification.get("kind") if isinstance(certification, dict) else None
    if kind not in ("local", "ci"):
        problems.append("certification.kind must be local or ci")
    elif kind == "ci":
        for field in CI_REQUIRED_FIELDS:
            if not nonempty_string(certification.get(field)):
                problems.append(f"CI certification is missing {field}")
        if certification.get("sha") not in (None, "", record.get("commit")):
            problems.append("CI certification sha differs from commit")
    if status == "PASS":
        if record.get("exit_code") != 0 or not isinstance(counts, dict) or counts.get("failed") != 0:
            problems.append("PASS requires exit_code == 0 and counts.failed == 0")
        if not evidence:
            problems.append("PASS requires hash-verified evidence")
        author_ctx = record.get("author_context_id")
        author_ctx = author_ctx.strip() if isinstance(author_ctx, str) else ""
        if not isinstance(reviewer, dict) or (
            reviewer.get("independent") is not True or reviewer.get("verdict") != "PASS"
            or not nonempty_string(reviewer.get("context_id"))
            or reviewer["context_id"].strip() == author_ctx
        ):
            problems.append("PASS requires an independent reviewer with a distinct context_id and PASS verdict")
    if problems:
        return problems, None

    if record["commit"] != head_commit or record["tree"] != head_tree or (
        head_identity_digest is not None and record["identity_digest"] != head_identity_digest
    ) or dirty:
        return [], "STALE: commit, tree, identity, or working tree differs from HEAD"
    if expires is not None and expires <= (now_ms if now_ms is not None else time.time_ns() // 1_000_000):
        return [], "EXPIRED: certification validity ended"
    if record["invalidated_by"]:
        return [], "BLOCKED: gate record was invalidated"
    if status == "PASS":
        if gate in ("G0", "G4") and record["scope"] == "targeted":
            return [], "BLOCKED: targeted scope is insufficient for this gate"
        if kind == "local":
            return [], "UNVERIFIED: local PASS cannot certify a gate"
        if head_identity_digest is None:
            return [], "UNVERIFIED: current identity digest is required for v2 certification"
    return [], None


def effective_status(record, note, problems):
    if problems:
        return "FAIL"
    if record.get("schema") == SCHEMA_V2 and note:
        return note.partition(":")[0]
    if note and record.get("status") == "PASS":
        return "UNVERIFIED"
    return record.get("status", "UNVERIFIED")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").partition("\n")[0])
    parser.add_argument(
        "--require-certified",
        action="append",
        choices=GATES,
        default=[],
        help="require the specified gate to resolve to PASS (repeatable)",
    )
    parser.add_argument(
        "--fail-on-stale", action="store_true", help="fail if any gate is marked STALE or EXPIRED"
    )
    parser.add_argument("--identity-digest", help="expected current stack identity SHA-256")
    parser.add_argument("--record", type=Path, help="verify a single record against HEAD")
    parser.add_argument("--base", type=Path, help="evidence base (defaults to the v1 evidence base)")
    parser.add_argument("--records-dir", type=Path, help="read graph records from this directory")
    args = parser.parse_args(argv)
    if args.identity_digest is not None and not hex_digest(args.identity_digest):
        parser.error("--identity-digest must be a SHA-256 hex digest")
    if args.record is not None:
        record = load_json(args.record)
        gate = record.get("gate") if isinstance(record, dict) else None
        if gate not in GATES:
            fail("record gate must be G0 through G4")
        problems, note = validate_record(
            gate, record, *current_git_state(), args.identity_digest, base=args.base
        )
        outcome = effective_status(record, note, problems)
        print(note or outcome)
        for problem in problems:
            print(problem, file=sys.stderr)
        return {"PASS": 0, "FAIL": 1, "UNVERIFIED": 2, "BLOCKED": 2,
                "STALE": 3, "EXPIRED": 3}[outcome]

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
    now_ms = time.time_ns() // 1_000_000
    records: dict[str, tuple[Path, dict] | None] = {}
    problems: list[str] = []
    notes: dict[str, str] = {}
    invalid = set()
    for gate in GATES:
        record = latest_record(gate, args.records_dir)
        records[gate] = record
        if record is None:
            continue
        record_problems, note = validate_record(
            gate, record[1], head_commit, head_tree, dirty, args.identity_digest, now_ms, base=args.base
        )
        if record_problems:
            invalid.add(gate)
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
        status[gate] = effective_status(record[1], notes.get(gate), gate in invalid)

    for gate in dict.fromkeys(args.require_certified):
        if status[gate] != "PASS":
            problems.append(f"{gate}: --require-certified requires PASS, found {status[gate]}")
    if args.fail_on_stale:
        for gate, note in notes.items():
            if note.startswith(("STALE:", "EXPIRED:")):
                problems.append(f"{gate}: {note}")

    for claim in claims.get("claims") or []:
        if claim.get("status") != "complete":
            continue
        gate = claim.get("gate")
        if gate not in status:
            problems.append(f"claim {claim.get('package')}: unknown gate {gate}")
            continue
        found = records[gate]
        if found is None or status[gate] != "PASS":
            problems.append(
                f"claim {claim.get('package')} is complete but {gate} is {status[gate]}"
            )
            continue
        record = found[1]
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
        where = str(display_path(record[0])) if record else "(no record)"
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
