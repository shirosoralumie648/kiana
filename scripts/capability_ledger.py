#!/usr/bin/env python3
"""Render or validate a capability ledger and record changes to accepted evidence.

A ledger source contains entries, an evidence registry keyed by evidence ID, and
an events array. An entry names evidence IDs. Entry evidence binds commit and
identity_digest to a successful executed E2E case (kind "entry", entry_id,
executed=true, exit_code=0). Gate evidence has kind "gate" and an embedded
v2 gate record. Render derives statuses from live Git and --identity-digest.
Append accepts JSON LedgerEvents and updates the aliases and event log together.
Keep generated ledger files outside the checkout when checking a clean HEAD.
"""

from __future__ import annotations

import argparse
import json
import os
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from tempfile import NamedTemporaryFile

from check_gate_records import GATES, SCHEMA_V2, current_git_state, hex_digest, nonempty_string, validate_v2

SCHEMA = "kiana.capability-ledger/v1"
STATUSES = {"Unverified", "EntryVerified", "GateCertified", "Stale"}
REFERENCE_FIELDS = {
    "spec": ("path", "section", "sha256"),
    "impls": ("path", "symbol", "digest"),
    "entries": ("kind", "id", "command"),
    "tests": ("crate", "test_name", "last_evidence"),
}


@dataclass
class CapabilityEntry:
    id: str
    title: str
    spec: list
    impls: list
    entries: list
    tests: list
    evidence: list[str]
    accepted: str | None = None
    status: str = "Unverified"
    expires_at: int | None = None
    history: list[str] = field(default_factory=list)


@dataclass(frozen=True)
class LedgerEvent:
    at_ms: int
    entry: str
    from_evidence: str | None
    to: str | None
    reason: str
    actor: str

    @classmethod
    def parse(cls, raw):
        if not isinstance(raw, dict) or raw.keys() != {"at_ms", "entry", "from", "to", "reason", "actor"}:
            raise ValueError("invalid LedgerEvent fields")
        event = cls(raw["at_ms"], raw["entry"], raw["from"], raw["to"], raw["reason"], raw["actor"])
        if type(event.at_ms) is not int or event.at_ms < 0 or not all(
            map(nonempty_string, (event.entry, event.reason, event.actor))
        ) or any(value is not None and not nonempty_string(value) for value in (event.from_evidence, event.to)):
            raise ValueError("invalid LedgerEvent values")
        if event.from_evidence == event.to:
            raise ValueError("event must change accepted evidence")
        return event


def is_current(item, commit, identity, now_ms):
    expiry = item.get("expires_at")
    return (item.get("commit") == commit and item.get("identity_digest") == identity
            and (expiry is None or expiry > now_ms))


def evidence_status(entry, item, head_commit, head_identity_digest, now_ms, head_tree, base, dirty):
    if not is_current(item, head_commit, head_identity_digest, now_ms):
        return "Stale"
    if item.get("kind") == "entry":
        if (item.get("executed") is True and type(item.get("exit_code")) is int and item["exit_code"] == 0
                and any(point["kind"].replace("_", "").casefold() == "e2ecase" and point["id"] == item.get("entry_id")
                        for point in entry.entries)):
            return "EntryVerified"
    if item.get("kind") == "gate" and head_tree:
        record = item.get("record")
        if isinstance(record, dict) and record.get("schema") == SCHEMA_V2 and record.get("gate") in GATES:
            problems, note = validate_v2(
                record["gate"], record, head_commit, head_tree, dirty,
                head_identity_digest, now_ms, base=base,
            )
            if not problems and not note and record["status"] == "PASS":
                return "GateCertified"
            if note and note.startswith(("STALE:", "EXPIRED:")):
                return "Stale"
    return "Unverified"


def derive_status(entry, head_commit, head_identity_digest, now_ms, *,
                  evidence=None, head_tree=None, base=None, dirty=False):
    """Derive status from registry entries, never from the saved status label."""
    registry = evidence or {}
    if dirty and (entry.accepted or entry.evidence or entry.history):
        return "Stale"
    if entry.expires_at is not None and entry.expires_at <= now_ms:
        return "Stale"
    if entry.accepted:
        item = registry.get(entry.accepted)
        if entry.accepted not in entry.evidence or item is None:
            return "Unverified"
        return evidence_status(entry, item, head_commit, head_identity_digest, now_ms, head_tree, base, dirty)
    outcomes = [
        evidence_status(entry, registry[evidence_id], head_commit, head_identity_digest,
                        now_ms, head_tree, base, dirty)
        for evidence_id in entry.evidence if evidence_id in registry
    ]
    if "EntryVerified" in outcomes:
        return "EntryVerified"
    if "Stale" in outcomes or entry.history:
        return "Stale"
    return "Unverified"


def validate_expiry(value):
    if value is not None and (type(value) is not int or value < 0):
        raise ValueError("expires_at must be Unix milliseconds")


def parse_ledger(raw):
    if not isinstance(raw, dict) or raw.get("schema") != SCHEMA:
        raise ValueError(f"expected {SCHEMA}")
    if not isinstance(raw["entries"], list) or not isinstance(raw["events"], list):
        raise ValueError("entries and events must be arrays")
    evidence = raw["evidence"]
    if not isinstance(evidence, dict):
        raise ValueError("evidence must be an object keyed by evidence ID")
    for key, item in evidence.items():
        if not nonempty_string(key) or not isinstance(item, dict) or item.get("kind") not in ("entry", "gate"):
            raise ValueError("invalid evidence descriptor")
        if not hex_digest(item.get("commit"), 40) or not hex_digest(item.get("identity_digest")):
            raise ValueError(f"{key}: evidence must bind commit and identity_digest")
        validate_expiry(item.get("expires_at"))

    entries = {}
    for entry_raw in raw["entries"]:
        entry = CapabilityEntry(**entry_raw)
        if not nonempty_string(entry.id) or not nonempty_string(entry.title) or entry.id in entries:
            raise ValueError("entry ID and title must be nonempty and entry IDs must be unique")
        if entry.status not in STATUSES:
            raise ValueError(f"{entry.id}: invalid saved status")
        validate_expiry(entry.expires_at)
        for name, fields in REFERENCE_FIELDS.items():
            refs = getattr(entry, name)
            if not isinstance(refs, list) or any(
                not isinstance(ref, dict) or any(
                    field not in ref or (not nonempty_string(ref[field])
                        and not (field == "last_evidence" and ref[field] is None))
                    for field in fields
                ) for ref in refs
            ):
                raise ValueError(f"{entry.id}: invalid {name} references")
        for ids in (entry.evidence, entry.history):
            if not isinstance(ids, list) or any(not isinstance(key, str) or key not in evidence for key in ids):
                raise ValueError(f"{entry.id}: unknown evidence reference")
            if len(set(ids)) != len(ids):
                raise ValueError(f"{entry.id}: duplicate evidence reference")
        if entry.accepted is not None and (
            not nonempty_string(entry.accepted) or entry.accepted not in entry.evidence
        ):
            raise ValueError(f"{entry.id}: accepted must refer to active evidence")
        entries[entry.id] = entry

    aliases = dict.fromkeys(entries)
    last_at = -1
    for raw_event in raw["events"]:
        event = LedgerEvent.parse(raw_event)
        if (event.entry not in entries or event.at_ms < last_at
                or aliases[event.entry] != event.from_evidence):
            raise ValueError("event log contains an invalid transition or timestamp")
        entry = entries[event.entry]
        if event.to is not None and event.to not in entry.evidence + entry.history:
            raise ValueError("event references unknown entry evidence")
        aliases[event.entry] = event.to
        last_at = event.at_ms
    if any(entry.accepted != aliases[entry.id] for entry in entries.values()):
        raise ValueError("accepted aliases differ from replayed events")
    return entries, evidence, last_at


def atomic_json(path, value):
    payload = json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False, allow_nan=False) + "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            stream.write(payload)
            stream.close()
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def process(args):
    source = args.check or args.source
    raw = json.loads(source.read_text(encoding="utf-8")) if source else {
        "schema": SCHEMA, "entries": [], "evidence": {}, "events": [],
    }
    entries, evidence, last_at = parse_ledger(raw)
    if entries and args.identity_digest is None:
        raise ValueError("a nonempty ledger requires --identity-digest")
    head, tree, dirty = current_git_state()
    now = time.time_ns() // 1_000_000
    promoted_entries = set()
    for encoded_event in args.append_event or []:
        raw_event = json.loads(encoded_event)
        event = LedgerEvent.parse(raw_event)
        entry = entries.get(event.entry)
        if not entry or entry.accepted != event.from_evidence or not last_at <= event.at_ms <= now:
            raise ValueError("append event does not match current alias or timestamp")
        if event.to is not None and event.to not in entry.evidence:
            raise ValueError("cannot accept evidence outside the entry's active evidence")
        entry.accepted = event.to
        if event.to is not None:
            promoted_entries.add(entry.id)
        else:
            promoted_entries.discard(entry.id)
        raw["events"].append(raw_event)
        last_at = event.at_ms

    for entry in entries.values():
        status = derive_status(entry, head, args.identity_digest, now, evidence=evidence,
                               head_tree=tree, base=args.base, dirty=dirty)
        if entry.id in promoted_entries and status not in ("EntryVerified", "GateCertified"):
            raise ValueError(f"{entry.id}: {status} evidence cannot occupy accepted")
        if args.check and entry.status != status:
            raise ValueError(f"{entry.id}: stored status {entry.status} differs from {status}")
        entry.status = status
    raw["entries"] = [asdict(entries[key]) for key in sorted(entries)]
    if args.render or args.append_event:
        atomic_json(args.render or args.source, raw)
    print(f"OK: {len(entries)} ledger entries")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--render", type=Path, metavar="OUT_JSON")
    mode.add_argument("--check", type=Path, metavar="LEDGER_JSON")
    mode.add_argument("--append-event", action="append", metavar="EVENT_JSON")
    parser.add_argument("--source", type=Path, help="ledger source for render or ledger to update")
    parser.add_argument("--identity-digest", help="expected current stack identity SHA-256")
    parser.add_argument("--base", type=Path, help="base directory for embedded gate evidence paths")
    args = parser.parse_args(argv)
    if args.append_event is not None and args.source is None:
        parser.error("--append-event requires --source")
    if args.check and args.source:
        parser.error("--check already takes a ledger path")
    if args.identity_digest is not None and not hex_digest(args.identity_digest):
        parser.error("--identity-digest must be a SHA-256 hex digest")
    try:
        if args.append_event is None:
            process(args)
        else:
            lock = args.source.resolve().with_suffix(args.source.suffix + ".lock")
            lock.mkdir()
            try:
                process(args)
            finally:
                lock.rmdir()
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"ERROR: {error}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
