#!/usr/bin/env python3
"""Score manually audited #708 trial records; never invokes a model or CLI."""

import argparse
import json
import math
import re
from decimal import Decimal, localcontext
from pathlib import Path

ARMS = ("baseline", "addition")
CACHES = ("cold", "warm")
COUNTS = ("model_requests", "tool_calls", "invalid_reads", "failed_retries", "elapsed_ms")
TOKENS = ("input", "cache_write", "cache_hit", "output")


def strict_json(line):
    def unique(items):
        result = {}
        for key, value in items:
            if key in result:
                raise ValueError("duplicate JSON key")
            result[key] = value
        return result

    def invalid(_):
        raise ValueError("invalid JSON number")

    def finite(token):
        number = float(token)
        if not math.isfinite(number):
            raise ValueError("nonfinite JSON number")
        return number

    return json.loads(line, object_pairs_hook=unique, parse_constant=invalid, parse_float=finite)


def nonnegative(value, name):
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise ValueError(f"{name} must be a nonnegative integer")
    return value


def check_delivery(row):
    """Require an answer after the reads, and discovery before the unknown path."""
    scenario = row["scenario"]
    minimum = {"denied": 1, "search": 4}.get(scenario, 3)
    if row["model_requests"] < 2 or row["tool_calls"] < minimum:
        raise ValueError("too few model requests or tool calls for successful delivery")
    if scenario == "denied":
        return
    if row["tool_calls"] - row["invalid_reads"] < minimum:
        raise ValueError("not enough valid calls")
    if scenario not in ("known", "search"):
        return
    first = "archive/a.txt" if scenario == "search" else "incident.txt"
    reads = row.get("read_replies")
    answer = row.get("answer_reply")
    if not isinstance(reads, dict) or set(reads) != {first, "settings.txt", "test.txt"}:
        raise ValueError("need successful reads for all three targets")
    if type(answer) is not int or not 2 <= answer <= row["model_requests"]:
        raise ValueError("invalid answer reply")
    if any(type(turn) is not int or not 1 <= turn < answer for turn in reads.values()):
        raise ValueError("each read must precede the answer")
    if scenario == "search":
        discovery = row.get("discovery_reply")
        if type(discovery) is not int or not 1 <= discovery < reads[first]:
            raise ValueError("search must precede the dependent read")


def score(data):
    if (
        not isinstance(data, dict)
        or type(data.get("version")) is not int
        or data["version"] != 1
        or not isinstance(data.get("trials"), list)
    ):
        raise ValueError("expected version 1 and trials")
    trials = data["trials"]
    if not trials:
        raise ValueError("no trials")
    pairs = {}
    evidence = set()
    protocol = None
    for row in trials:
        if not isinstance(row, dict):
            raise ValueError("invalid trial")
        current = tuple(row[field] for field in ("scenario", "model", "config", "cli_revision", "fixture_sha256"))
        if not all(isinstance(value, str) and value.strip() for value in current) or (protocol and current != protocol):
            raise ValueError("score one scenario, model, config, revision and fixture at a time")
        protocol = current
        if row["scenario"] not in ("known", "search", "long", "denied", "changed"):
            raise ValueError("unknown scenario")
        if row["scenario"] in ("denied", "changed"):
            injection = row.get("injection_evidence")
            if not isinstance(injection, str) or not injection.strip():
                raise ValueError("synchronized injection evidence required")

        key = (row["scenario"], row["repeat"], row["cache"])
        if type(key[1]) is not int or key[1] < 0 or key[2] not in CACHES:
            raise ValueError("invalid pair key")
        arm = row["arm"]
        if arm not in ARMS or arm in pairs.setdefault(key, {}):
            raise ValueError("invalid or duplicate arm")
        pairs[key][arm] = row
        if (
            not isinstance(row["success"], bool)
            or not isinstance(row["evidence"], str)
            or not row["evidence"].strip()
            or row["evidence"].strip() in evidence
        ):
            raise ValueError("success and evidence required")
        evidence.add(row["evidence"].strip())
        for name in COUNTS:
            nonnegative(row[name], name)
        if row["invalid_reads"] > row["tool_calls"]:
            raise ValueError("invalid reads exceed calls")
        if row["success"]:
            check_delivery(row)
        for name in TOKENS:
            value = row["usage"][name]
            if value is not None:
                nonnegative(value, name)
        amount = row["billed_usd"]
        if amount is not None and (not isinstance(amount, str) or not re.fullmatch(r"[0-9]+(?:[.][0-9]+)?", amount)):
            raise ValueError("billed_usd must be an unsigned decimal string or null")
    for arms in pairs.values():
        if set(arms) != set(ARMS):
            raise ValueError("incomplete pair")
    result = {}
    for cache in CACHES:
        result[cache] = {}
        for arm in ARMS:
            rows = [r for r in trials if r["cache"] == cache and r["arm"] == arm]
            if not rows:
                continue
            successes = sum(r["success"] for r in rows)
            amounts = [r["billed_usd"] for r in rows]
            total = None
            if all(v is not None for v in amounts):
                with localcontext() as ctx:
                    ctx.prec = max(ctx.prec, 2 * max(map(len, amounts)) + len(str(len(amounts))))
                    total = sum(map(Decimal, amounts), Decimal(0))
            usage = {
                name: sum(r["usage"][name] for r in rows) if all(r["usage"][name] is not None for r in rows) else None
                for name in TOKENS
            }
            result[cache][arm] = {
                "trials": len(rows),
                "successes": successes,
                "success_rate": successes / len(rows),
                "totals": {name: sum(r[name] for r in rows) for name in COUNTS},
                "usage": usage,
                "billed_usd": str(total) if total is not None else None,
                "billed_usd_per_success": str(total / successes) if total is not None and successes else None,
            }
    return {
        "scenario": protocol[0],
        "pairs": len(pairs),
        "cache_groups": result,
        "decision": "no default prompt change; controlled evidence and review required",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("records", type=Path)
    args = parser.parse_args()
    try:
        report = score(strict_json(args.records.read_text(encoding="utf-8")))
    except (ValueError, KeyError, TypeError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
