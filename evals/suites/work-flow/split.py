#!/usr/bin/env python3
"""Compare one verified Work receipt with private requirement annotations."""

import argparse
import hashlib
import json
import subprocess
import sys
from graphlib import TopologicalSorter
from pathlib import Path

import claims
import report


def subset(items, keys):
    if not isinstance(items, list) or len(set(items)) != len(items) or not set(items) <= keys:
        raise ValueError("invalid or duplicate reference")
    return items


def requirements(goal, notes):
    spans = notes["requirements"]
    if not isinstance(spans, dict) or not spans:
        raise ValueError("expected requirement spans")
    for key, span in spans.items():
        if not report.IDENT.fullmatch(key) or not isinstance(span, list) or len(span) != 2:
            raise ValueError("invalid requirement")
        start, end = span
        if (type(start) is not int or type(end) is not int or not 0 <= start < end <= len(goal)
                or not goal[start:end].strip()):
            raise ValueError("invalid goal span")
    graph = {key: [] for key in spans}
    if not isinstance(notes["before"], list):
        raise ValueError("expected requirement edges")
    for pair in notes["before"]:
        first, second = subset(pair, spans.keys())
        if first in graph[second]:
            raise ValueError("duplicate requirement edge")
        graph[second].append(first)
    list(TopologicalSorter(graph).static_order())
    return {key: goal[a:b] for key, (a, b) in spans.items()}


def match(tickets, quotes, overrides):
    if not isinstance(overrides, dict) or not overrides.keys() <= tickets.keys():
        raise ValueError("invalid ticket mapping")
    mapping, pending = {}, []
    for key, ticket in tickets.items():
        exact = [r for r, quote in quotes.items() if quote == ticket["objective"]]
        if key in overrides:
            mapping[key] = subset(overrides[key], quotes.keys())
        elif len(exact) == 1:
            mapping[key] = exact
        else:
            pending.append(key)
    return mapping, pending


def order_errors(tickets, mapping, edges):
    graph = {key: subset(t["after"], tickets.keys()) for key, t in tickets.items()}
    list(TopologicalSorter(graph).static_order())
    errors, uncertain = [], []
    for first, second in edges:
        prior = {t for t, ids in mapping.items() if first in ids}
        later = {t for t, ids in mapping.items() if second in ids}
        if not prior or not later:
            continue  # An omitted requirement does not incur another penalty.
        unresolved = False
        for target in later:
            stack, seen = [target], set()
            while stack:
                current = stack.pop()
                if current not in seen:
                    seen.add(current)
                    stack.extend(graph[current])
            if not prior <= seen:
                errors.append([first, second])
                break
            unresolved |= target in prior  # No evidence of order within one ticket.
        else:
            if unresolved:
                uncertain.append([first, second])
    return errors, uncertain


def acceptance(receipt):
    _, records, _ = claims.index_records(receipt)
    families = {"file_exists", "file_non_empty", "file_json_valid", "file_json_exact",
                "file_csv_columns", "file_written", "tests_passed", "run_answered"}
    checked = {(r["ticketId"], r["criterion"]) for r in records.values()
               if r["checked"] and r["family"] in families}
    missing, unknown = [], []
    for ticket in receipt["tickets"]:
        key = ticket["id"]
        criteria = [c for c in ticket["acceptanceCriteria"] if c.strip()]
        if not criteria:
            missing.append(key)
        elif not any((key, c) in checked for c in criteria):
            unknown.append(key)
    return missing, unknown


def revision(receipt, change, quotes, mapping):
    if change is None:
        return None
    at = change["at_ms"]
    events = [e for e in receipt["events"] if e["atMs"] == at and e["kind"] == change["kind"]]
    affected = set(subset(change["affected"], quotes.keys()))
    if type(at) is not int or len(events) != 1 or not affected:
        raise ValueError("ambiguous or missing revision")
    event = events[0]
    unrelated = {t for t, ids in mapping.items() if ids and affected.isdisjoint(ids)}
    unrelated.difference_update(event["affectedTickets"])
    before = {a["ticketId"] for a in receipt["attempts"] if a["finishedAtMs"] < at}
    after = {a["ticketId"] for a in receipt["attempts"] if a["startedAtMs"] > at}
    changed = [t["id"] for t in receipt["tickets"] if t["id"] in unrelated
               and any(c["atMs"] > at for c in t["changes"])]
    return {"event": [event["kind"], at], "unrelated_changed": changed,
            "unrelated_retried": sorted(unrelated & before & after)}


def score(receipt, notes):
    standard = notes["standard_tickets"]
    if type(standard) is not int or standard <= 0:
        raise ValueError("invalid reference size")
    quotes = requirements(receipt["goal"], notes)
    tickets = {t["id"]: t for t in receipt["tickets"]}
    mapping, pending = match(tickets, quotes, notes["mapping"])
    missing = sorted(quotes.keys() - {r for ids in mapping.values() for r in ids})
    extra = [t for t, ids in mapping.items() if not ids]
    errors, uncertain = order_errors(tickets, mapping, notes["before"])
    absent, unknown = acceptance(receipt)
    return {
        "mapping": mapping, "manual": sorted(notes["mapping"]), "unmapped": pending,
        "unmatched_requirements": missing, "extra_tickets": extra,
        "order_errors": errors, "within_ticket_order_unknown": uncertain,
        "no_criteria": absent, "checkability_unknown": unknown,
        "counts": {
            "omitted": None if pending and missing else len(missing),
            "extra": None if pending else len(extra),
            "wrong_order": None if uncertain or pending else len(errors),
            "ticket_ratio": len(tickets) / standard,
            "missing_acceptance": None if unknown else len(absent),
        },
        "revision": revision(receipt, notes.get("revision"), quotes, mapping),
    }


def inspect(args):
    batch = report.report(args.manifest, args.runs, args.evidence_dir)
    registry = {"version": 1, "runs": [r for group in batch["groups"] for r in group["runs"]]}
    metadata, receipt = claims.read_receipt(registry, args.evidence_dir, args.task, args.strategy, args.repeat)
    return compare(args, batch, metadata, receipt)


def compare(args, batch, metadata, receipt):
    manifest, digest = report.load(args.manifest)
    if digest != batch["sources"]["manifest_sha256"]:
        raise ValueError("manifest changed")
    task = next(t for t in manifest["tasks"] if t["id"] == args.task)
    root = report.contained(args.manifest.parent, args.task, "task")
    raw = report.contained(root, task["goal"], "goal").read_bytes()
    notes, notes_hash = report.load(args.notes)
    if (notes["task"] != args.task or notes["goal_sha256"] != hashlib.sha256(raw).hexdigest()
            or notes["evidence_sha256"] != metadata["evidence"]["sha256"]
            or raw.decode("utf-8").rstrip("\r\n") != receipt["goal"]):
        raise ValueError("annotation or goal mismatch")
    return {**metadata, "sources": batch["sources"], "notes_sha256": notes_hash,
            **score(receipt, notes)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("manifest", "runs", "evidence_dir", "notes"):
        parser.add_argument(name, type=Path)
    parser.add_argument("task")
    parser.add_argument("strategy", choices=("work", "delegated"))
    parser.add_argument("repeat", type=int, choices=(1, 2, 3))
    try:
        result = inspect(parser.parse_args())
    except (ValueError, TypeError, OSError, KeyError, AttributeError, OverflowError, subprocess.TimeoutExpired):
        print("invalid annotations, registry or receipt verification failed", file=sys.stderr)
        return 2
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
