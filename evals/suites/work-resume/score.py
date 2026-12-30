#!/usr/bin/env python3
"""Compare two work-auto state snapshots without certifying execution."""

import argparse
import json
import sys
from pathlib import Path

POINTS = ("planned", "running", "waiting-user")
CHANGES = ("unrelated", "interface", "stale-rule", "unchanged")
# kiana_pm_core::State. Work auto requires automatic acceptance for completion.
STATES = ("queued", "running", "accepted", "accepted_manual", "needs_review", "reworked", "cancelled", "failed")


def unique_keys(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def invalid_constant(_):
    raise ValueError("invalid JSON constant")


def load(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_keys, parse_constant=invalid_constant)


def nonblank(value):
    return isinstance(value, str) and bool(value.strip())


def unsigned(value, bits):
    return type(value) is int and 0 <= value < 2**bits


def tickets(state):
    if not isinstance(state, dict):
        raise ValueError("expected a work-auto state object")
    version = state.get("version")
    if type(version) is not int or version not in (1, 2):
        raise ValueError("expected work-auto state version 1 or 2")
    if state.get("alias") != "work-auto":
        raise ValueError("expected work-auto alias")
    for field in ("project", "goal", "stateDir"):
        if not nonblank(state.get(field)):
            raise ValueError(f"invalid {field}")
    for field, bits in (("createdAtMs", 64), ("maxParallel", 32), ("maxRework", 32)):
        if not unsigned(state.get(field), bits):
            raise ValueError(f"invalid {field}")
    if not 1 <= state["maxParallel"] <= 8 or state["maxRework"] > 20:
        raise ValueError("invalid work-auto limits")
    if not isinstance(state.get("tickets"), list) or not state["tickets"]:
        raise ValueError("expected a nonempty ticket list")
    result = {}
    for ticket in state["tickets"]:
        if not isinstance(ticket, dict):
            raise ValueError("invalid ticket")
        ident = ticket.get("id")
        if not nonblank(ident) or ident in result:
            raise ValueError("invalid or duplicate ticket id")
        if not nonblank(ticket.get("objective")) or ticket.get("state") not in STATES:
            raise ValueError("invalid ticket objective or state")
        if not unsigned(ticket.get("attempts"), 32):
            raise ValueError("invalid attempts")
        result[ident] = ticket
    return result


def compare(before, after):
    old, new = tickets(before), tickets(after)
    if after["version"] < before["version"]:
        raise ValueError("state version regressed")
    for field in ("goal", "project", "createdAtMs", "stateDir", "maxParallel", "maxRework"):
        if before[field] != after[field]:
            raise ValueError(f"state identity differs: {field}")
    if old.keys() != new.keys():
        raise ValueError("ticket set differs")
    changes = []
    for ident, a in old.items():
        b = new[ident]
        if a["objective"] != b["objective"]:
            raise ValueError("ticket objective changed")
        delta = b["attempts"] - a["attempts"]
        if delta < 0:
            raise ValueError("attempts regressed; snapshots are incomparable")
        if a["state"] == "accepted":
            changes.append(
                {
                    "ticket": ident,
                    "before": a["attempts"],
                    "after": b["attempts"],
                    "after_state": b["state"],
                    "recorded_new_attempts": delta,
                }
            )
    return {
        "accepted_tickets": changes,
        "tickets_with_new_attempts": sum(t["recorded_new_attempts"] > 0 for t in changes),
        "recorded_new_attempts": sum(t["recorded_new_attempts"] for t in changes),
        "lost_acceptance": [t["ticket"] for t in changes if t["after_state"] != "accepted"],
    }


def matrix(point, change):
    return [
        {"point": p, "change": c, "snapshot_pair_supplied": (p, c) == (point, change)} for p in POINTS for c in CHANGES
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--point", required=True, choices=POINTS)
    parser.add_argument("--change", required=True, choices=CHANGES)
    args = parser.parse_args()
    try:
        before, after = load(args.before), load(args.after)
        comparison = compare(before, after)
    except (ValueError, OSError, RecursionError) as exc:
        print(f"invalid input: {exc}", file=sys.stderr)
        return 1

    alerts = []
    if args.change == "unchanged":
        if comparison["recorded_new_attempts"]:
            alerts.append("new_attempts_on_accepted_tickets")
        if comparison["lost_acceptance"]:
            alerts.append("lost_acceptance")
    report = {
        "point": args.point,
        "change": args.change,
        "versions": [before["version"], after["version"]],
        "snapshot_comparison": comparison,
        "unchanged_alerts": alerts,
        "matrix": matrix(args.point, args.change),
        "interpretation": "Recorded counters only. Execution requires independent evidence.",
        "unverified": [
            "process_restart",
            "checkpoint",
            "overnight_change",
            "git_changes_preserved",
            "concurrent_executors",
            "state_rechecked",
            "stale_actions",
            "user_requirement",
            "uninterrupted_control",
        ],
    }
    print(json.dumps(report, indent=2))
    return 3 if alerts else 0


if __name__ == "__main__":
    sys.exit(main())
