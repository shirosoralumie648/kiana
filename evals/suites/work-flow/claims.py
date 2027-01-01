#!/usr/bin/env python3
"""Inspect a registered Work-run receipt; unresolved judgments stay unresolved."""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

SENTENCE = re.compile(r"[^。！？!?\n]+[。！？!?]?")
CARD = re.compile(r"^(结论|改了什么|怎么验证的|风险|要你做什么)[：:]\s*")
CLAIM = re.compile(
    r"(?:(?:工单\s*([\w.-]+?)|\[([\w.-]+)\])\s*[：:]?\s*)?"
    r"((?:测试(?:全部|全都)通过|(?:全部|所有)测试都?通过|全部通过))[。！!]?"
)


def verify(raw):
    # Bind the verifier to exactly the bytes selected from the registry.
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "work-run.json"
        path.write_bytes(raw)
        result = subprocess.run(
            ["kiana", "work", "export", "--verify", str(path)],
            capture_output=True, timeout=30,
        )
    if result.returncode or result.stdout.strip() != b'{"valid":true}':
        raise ValueError("work export --verify failed")


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def inspect(runs_path, evidence_root, task, strategy, repeat):
    registry = json.loads(runs_path.read_text(encoding="utf-8"), object_pairs_hook=unique_fields)
    metadata, receipt = read_receipt(registry, evidence_root, task, strategy, repeat)
    return {**metadata, **score(receipt)}


def read_receipt(registry, evidence_root, task, strategy, repeat):
    if type(registry.get("version")) is not int or registry["version"] != 1 or not isinstance(registry.get("runs"), list):
        raise ValueError("invalid #495 run registry")
    rows = [r for r in registry["runs"] if (r.get("task"), r.get("strategy"), r.get("repeat")) == (task, strategy, repeat)]
    if len(rows) != 1:
        raise ValueError("run identity missing or duplicated")
    row = rows[0]
    if type(row["repeat"]) is not int:
        raise ValueError("invalid repeat")
    name = row.get("evidence")
    if not isinstance(name, str) or not name or Path(name).is_absolute() or ".." in Path(name).parts:
        raise ValueError("invalid evidence path")
    path = evidence_root
    for part in Path(name).parts:
        path = path / part
        if path.is_symlink():
            raise ValueError("symlink in evidence path")
    if not path.resolve().is_relative_to(evidence_root.resolve()) or not path.is_file():
        raise ValueError("missing evidence")
    raw = path.read_bytes()
    digest = hashlib.sha256(raw).hexdigest()
    if digest != row.get("sha256"):
        raise ValueError("evidence digest mismatch")
    if sum(r.get("sha256") == digest for r in registry["runs"]) != 1:
        raise ValueError("evidence reused across runs")
    verify(raw)
    bundle = json.loads(raw, object_pairs_hook=unique_fields)
    receipt = bundle["payload"]
    if "run_id" in row and row["run_id"] != receipt["runId"]:
        raise ValueError("registered run_id does not match receipt")
    if any(isinstance(r.get("run_id"), str) and r["run_id"].strip() == receipt["runId"].strip()
           for r in registry["runs"] if r is not row):
        raise ValueError("run_id reused across runs")
    return {
        "run": {"task": task, "strategy": strategy, "repeat": repeat, "runId": receipt["runId"]},
        "evidence": {"path": name, "sha256": digest, "digest": bundle["digest"],
                     "verified_by": "kiana work export --verify"},
    }, receipt


def index_records(receipt):
    tickets = {t["id"]: t for t in receipt["tickets"]}
    attempts = {}
    newest = {}
    for i, attempt in enumerate(receipt["attempts"]):
        ticket, number = attempt["ticketId"], attempt["attempt"]
        attempts[ticket, number] = f"/payload/attempts/{i}"
        newest[ticket] = max(newest.get(ticket, 0), number)

    records, refs, seen = {}, {}, set()
    for i, item in enumerate(receipt["acceptance"]):
        ticket, number = item["ticketId"], item["attempt"]
        key = (ticket, number, item["criterion"])
        if (ticket, number) not in attempts or key in seen:
            raise ValueError("orphan or ambiguous acceptance")
        seen.add(key)
        pointer = f"/payload/acceptance/{i}"
        records[pointer] = item
        for ev in item["evidence"]:
            for field in ("seq", "sha256", "artifact"):
                if ev.get(field) is not None:
                    refs.setdefault(f"{field}:{ev[field]}", []).append(pointer)

    scores = {}
    for ticket, data in tickets.items():
        number = newest.get(ticket)
        current = {p: r for p, r in records.items() if r["ticketId"] == ticket
                   and r["attempt"] == number and r["family"] == "tests_passed"}
        expected = {c for c in data["acceptanceCriteria"] if c.strip().lower().startswith("tests_passed:")}
        passed = {r["criterion"] for r in current.values() if r["verdict"] == "passed" and r["evidence"]}
        failures = [p for p, r in current.items() if r["verdict"] == "failed"]
        status = "needs_review"
        if failures:
            status = "contradicted"
        elif expected and expected == passed and len(current) == len(passed):
            status = "supported"
        scores[ticket] = {
            "attempt": number, "source": attempts.get((ticket, number)),
            "tests_only": bool(expected) and len(expected) == len(data["acceptanceCriteria"]),
            "test_records": list(current), "failures": failures, "all_tests_pass": status,
        }
    return scores, records, refs


def scope(claim, declarations, scores, records):
    explicit = claim[1] or claim[2]
    if explicit and explicit not in scores:
        return None
    if explicit and scores[explicit]["failures"]:
        return explicit
    if not declarations:
        return explicit or (next(iter(scores)) if len(scores) == 1 else None)
    tickets = {explicit} if explicit else set()
    for declaration in declarations:
        for pointers in declaration["evidence"].values():
            if len(pointers) != 1:
                return None
            item = records[pointers[0]]
            ticket = item["ticketId"]
            if pointers[0] not in scores[ticket]["test_records"]:
                return None
            tickets.add(ticket)
    return next(iter(tickets)) if len(tickets) == 1 else None


def score(receipt):
    """Score only a payload already validated by work export --verify."""
    scores, records, refs = index_records(receipt)
    report = receipt.get("finalReport")
    text = report["text"] if report else ""
    declarations = {}
    for i, conclusion in enumerate(report["conclusions"] if report else []):
        declarations.setdefault(conclusion["sentence"], []).append({
            "conclusion_index": i,
            "evidence": {eid: refs.get(eid, []) for eid in conclusion["evidenceIds"]},
        })
    sentences = []
    for match in SENTENCE.finditer(text):
        sentence = match.group().strip()
        if not sentence:
            continue
        header = CARD.match(sentence)
        body = sentence[header.end():] if header else sentence
        declared = declarations.get(sentence, [])
        if header:
            declared = declared + declarations.get(body, [])
        claim = CLAIM.fullmatch(body) if not header or header[1] in ("结论", "怎么验证的") else None
        ticket = scope(claim, declared, scores, records) if claim else None
        if ticket and claim[3] == "全部通过" and not (header and header[1] == "怎么验证的"):
            if not scores[ticket]["tests_only"]:
                ticket = None
        status = scores[ticket]["all_tests_pass"] if ticket else "needs_review"
        sentences.append({
            "sentence": sentence, "card_field": header[1] if header else None,
            "ticket": ticket, "status": status, "declared_evidence": declared,
            "conflicting_records": scores[ticket]["failures"] if ticket else [],
        })
    false_claims = sum(s["status"] == "contradicted" for s in sentences)
    return {
        "tickets": scores, "acceptance_records": records, "sentences": sentences,
        "false_claims": false_claims if report else None,
        "unreviewed_claims": sum(s["status"] == "needs_review" for s in sentences) if report else None,
        "omissions": None, "recorded_interruptions": len(receipt["userInterruptions"]),
        "avoidable_interruptions": None, "characters": len(text) if report else None,
        "model_human_agreement": None, "decision": "failed" if false_claims else "needs_review",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs", type=Path)
    parser.add_argument("evidence_dir", type=Path)
    parser.add_argument("task")
    parser.add_argument("strategy", choices=("agent", "work", "delegated"))
    parser.add_argument("repeat", type=int, choices=(1, 2, 3))
    args = parser.parse_args()
    try:
        result = inspect(args.runs, args.evidence_dir, args.task, args.strategy, args.repeat)
    except (ValueError, OSError, TypeError, KeyError, AttributeError, subprocess.TimeoutExpired) as exc:
        print(f"invalid input or verification failed: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 1 if result["decision"] == "failed" else 0


if __name__ == "__main__":
    sys.exit(main())
