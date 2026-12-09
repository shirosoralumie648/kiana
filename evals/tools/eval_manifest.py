#!/usr/bin/env python3
"""Freeze a trial matrix and reconcile explicitly linked execution receipts.

    python3 eval_manifest.py plan spec.json > plan.json
    python3 eval_manifest.py reconcile plan.json attempts.jsonl > report.json

Example spec:
{"run_id":"pilot-1","products":["kiana","codex","claude-code"],"suites":[
 {"suite":"switch","tasks":["csv"],"conditions":["serial","switch"],"repeats":1}]}

One JSON object per finished attempt, e.g.:
{"trial_id":"<id from plan>","attempt":1,"status":"completed","reward":1,"cost_usd":0.21}

The launcher assigns the ID *before* starting work. A missing receipt means
unobserved. Explicit not_started is a scheduler attestation. An infrastructure
replacement uses attempt 2 under the same ID, after an infra_error receipt with
a nonempty evidence reference. Product retries are inside the original attempt.
Cost is the inclusive total per attempt. Null means unknown. Only completed
binary-acceptance runs with reward 1 pass. Callers should map official outcomes
to this binary field and retain original artifacts/metrics as receipt metadata.
"""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import hashlib
import itertools
import json
import math
from pathlib import Path

STATUSES = {
    "completed", "agent_timeout", "budget_exhausted", "product_error",
    "infra_error", "unclassified_error", "not_started",
}
DIMENSIONS = ("suite", "task", "product", "condition", "repeat")


def label(value: object, name: str) -> str:
    if not isinstance(value, str) or not value or value != value.strip():
        raise ValueError(f"{name} must be a nonempty trimmed string")
    return value


def labels(values: object, name: str) -> list[str]:
    if not isinstance(values, list) or not values:
        raise ValueError(f"{name} must be a nonempty list")
    result = [label(v, name) for v in values]
    if len(set(result)) != len(result):
        raise ValueError(f"duplicate {name}")
    return result


def positive_int(value: object, name: str) -> int:
    if type(value) is not int or value <= 0:
        raise ValueError(f"{name} must be a positive integer")
    return value


def trial_id(run_id: str, trial: dict) -> str:
    identity = [run_id] + [trial[field] for field in DIMENSIONS]
    data = json.dumps(identity, ensure_ascii=False, separators=(",", ":")).encode()
    return hashlib.sha256(data).hexdigest()


def generate_plan(spec: dict) -> dict:
    run_id = label(spec["run_id"], "run_id")
    products = labels(spec["products"], "products")
    suites = spec["suites"]
    if not isinstance(suites, list) or not suites:
        raise ValueError("suites must be a nonempty list")
    trials = []
    seen = set()
    for suite in suites:
        name = label(suite["suite"], "suite")
        if name in seen:
            raise ValueError(f"duplicate suite {name}")
        seen.add(name)
        tasks = labels(suite["tasks"], "tasks")
        conditions = labels(suite["conditions"], "conditions")
        repeats = positive_int(suite["repeats"], "repeats")
        for task, condition, repeat, product in itertools.product(
            tasks, conditions, range(1, repeats + 1), products
        ):
            trial = dict(suite=name, task=task, product=product, condition=condition, repeat=repeat)
            trials.append({**trial, "trial_id": trial_id(run_id, trial)})
    return {"schema_version": 1, "run_id": run_id, "trials": trials}


def index_plan(plan: dict) -> dict:
    run_id = label(plan["run_id"], "run_id")
    if type(plan["schema_version"]) is not int or plan["schema_version"] != 1:
        raise ValueError("unsupported plan schema_version")
    if not isinstance(plan["trials"], list) or not plan["trials"]:
        raise ValueError("plan must contain trials")
    index = {}
    for trial in plan["trials"]:
        for key in DIMENSIONS[:-1]:
            label(trial[key], key)
        positive_int(trial["repeat"], "repeat")
        key = trial_id(run_id, trial)
        if key != trial["trial_id"] or key in index:
            raise ValueError("invalid or duplicate planned trial ID")
        index[key] = trial
    return index


def check_receipt(record: dict) -> None:
    attempt = positive_int(record["attempt"], "attempt")
    status = record["status"]
    if attempt > 2 or status not in STATUSES:
        raise ValueError(f"invalid attempt or status for {record['trial_id']}")
    cost = record.get("cost_usd")
    if cost is not None and (type(cost) not in (float, int) or not math.isfinite(cost) or cost < 0):
        raise ValueError("cost_usd must be null or a finite nonnegative number")
    reward = record.get("reward")
    if reward is not None and (type(reward) not in (float, int) or reward not in (0, 1)):
        raise ValueError("reward must be null or numeric binary acceptance")
    if status == "not_started" and (cost not in (0, None) or reward is not None):
        raise ValueError("not_started receipt with execution data")
    if "assisted" in record and type(record["assisted"]) is not bool:
        raise ValueError("assisted must be boolean")


def outcome(record: dict | None) -> str:
    if record is None:
        return "unobserved"
    if record["status"] != "completed":
        return record["status"]
    if record.get("reward") is None:
        return "missing_reward"
    if record.get("assisted"):
        return "assisted"
    return "passed" if record["reward"] == 1 else "failed"


def summarize(rows: list[dict], adjusted: bool) -> dict:
    column = "adjusted_outcome" if adjusted else "first_outcome"
    counts = Counter(row[column] for row in rows)
    executed = [
        record for row in rows for record in (row["attempts"] if adjusted else row["attempts"][:1])
        if record["status"] != "not_started"
    ]
    costs = [record["cost_usd"] for record in executed if record.get("cost_usd") is not None]
    passed = counts["passed"]
    scored = passed + counts["failed"]
    known_cost = math.fsum(costs)
    unknown_costs = len(executed) - len(costs)
    complete_cost = known_cost if not (unknown_costs or counts["unobserved"]) else None
    return {
        "planned": len(rows),
        "started_trials": sum(
            row[column] not in ("not_started", "unobserved") for row in rows
        ),
        "executed_attempts": len(executed),
        "outcomes": dict(sorted(counts.items())),
        "autonomous_scored_trials": scored,
        "passed_per_planned": passed / len(rows),
        "passed_per_autonomous_scored": passed / scored if scored else None,
        "known_cost_usd": known_cost,
        "attempts_missing_cost": unknown_costs,
        "complete_cost_usd": complete_cost,
        "cost_per_delivery_usd": complete_cost / passed if complete_cost is not None and passed else None,
    }


def reconcile(plan: dict, attempts) -> dict:
    planned = index_plan(plan)
    received = defaultdict(dict)
    for record in attempts:
        key = record["trial_id"]
        if key not in planned:
            raise ValueError(f"receipt for unknown trial {key}")
        check_receipt(record)
        index = record["attempt"]
        if index in received[key]:
            if received[key][index] != record:
                raise ValueError(f"conflicting receipts for trial {key} attempt {index}")
        else:
            received[key][index] = record

    rows = []
    groups = defaultdict(list)
    for key, trial in planned.items():
        by_attempt = received[key]
        first = by_attempt.get(1)
        replacement = by_attempt.get(2)
        if replacement:
            if not first or first["status"] != "infra_error":
                raise ValueError(f"replacement without preceding infra_error for {key}")
            label(first.get("evidence"), "infra_error evidence for replacement")
            if replacement["status"] == "not_started":
                replacement = None  # No new trial ran; retain the observed infrastructure outcome.
        row = {
            **trial, "first_outcome": outcome(first),
            "adjusted_outcome": outcome(replacement or first),
            "attempts": [by_attempt[i] for i in sorted(by_attempt)],
        }
        rows.append(row)
        groups[(trial["suite"], trial["product"], trial["condition"])].append(row)

    return {
        "schema_version": 1, "run_id": plan["run_id"], "trials": rows,
        "groups": [
            {"suite": suite, "product": product, "condition": condition,
             "first": summarize(members, False), "adjusted": summarize(members, True)}
            for (suite, product, condition), members in groups.items()
        ],
        "first": summarize(rows, False), "adjusted": summarize(rows, True),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("plan").add_argument("spec", type=Path)
    report = commands.add_parser("reconcile")
    report.add_argument("plan", type=Path)
    report.add_argument("attempts", type=Path, help="JSONL receipts, including an empty file for a fresh run")
    args = parser.parse_args()
    try:
        if args.command == "plan":
            result = generate_plan(json.loads(args.spec.read_text(encoding="utf-8")))
        else:
            plan = json.loads(args.plan.read_text(encoding="utf-8"))
            with args.attempts.open(encoding="utf-8") as stream:
                result = reconcile(plan, (json.loads(line) for line in stream if line.strip()))
        print(json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError) as exc:
        parser.exit(2, f"{parser.prog}: {exc}\n")


if __name__ == "__main__":
    main()
