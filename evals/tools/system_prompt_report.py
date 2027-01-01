"""Recount #391's score criterion from one native schema-2 report, offline."""

from __future__ import annotations

import argparse
import json
import re
from collections import Counter
from datetime import datetime
from decimal import Decimal, InvalidOperation
from pathlib import Path

from system_prompt_native import paired_results
from wiretap_cost import MILLION

SUITE = Path(__file__).resolve().parents[1] / "suites/system-prompt/suite.json"
TARGETS = ("ask-only", "half-done", "red-test")
ARMS = ("A", "B")


def unique_object(items):
    data = dict(items)
    if len(data) != len(items):
        raise ValueError("duplicate field")
    return data


def canonical_tasks() -> dict[str, str]:
    suite = json.loads(SUITE.read_bytes())
    tasks = {item["id"]: item["category"] for item in suite["tasks"]}
    if (len(tasks) != 24 or len(suite["tasks"]) != 24 or not set(TARGETS) <= set(tasks.values())
            or Counter(tasks.values()) != Counter({name: 2 for name in suite["categories"]})):
        raise ValueError("unexpected suite")
    return tasks


def digest(value) -> bool:
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value) is not None


def amount(value) -> bool:
    return isinstance(value, str) and re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", value) is not None


def valid_limit(value) -> bool:
    # max_cost_usd preserves the original CLI spelling, including .05 and 5e-2.
    if value is None:
        return True
    if not isinstance(value, str):
        return False
    try:
        limit = Decimal(value)
    except InvalidOperation:
        return False
    return limit.is_finite() and limit >= 0


def valid_row(row: dict) -> bool:
    calls = row.get("model_calls")
    hashes = row.get("instructions_sha256")
    if (type(calls) is not int or calls <= 0 or not isinstance(hashes, list)
            or len(hashes) != calls or not all(map(digest, hashes))):
        return False
    numeric = ("changed_files", "elapsed_ms", "prompt_tokens", "completion_tokens", "total_tokens")
    return (
        all(type(row.get(key)) is int and row[key] >= 0 for key in numeric)
        and row["total_tokens"] == row["prompt_tokens"] + row["completion_tokens"]
        and row["prompt_tokens"] > 0 and row["completion_tokens"] > 0
        and amount(row.get("cost_usd")) and type(row.get("passed")) is bool
        and type(row.get("exit_code")) is int and row["exit_code"] == 0
        and all(row.get(key) is False for key in ("timed_out", "budget_exceeded", "usage_unknown"))
        and "invalid_reason" in row and row["invalid_reason"] is None
    )


def possible_cost(row, tariff):
    # Schema 2 only records total input. Unclassified input and cache writes use
    # the regular rate. Search whole tokens at the higher of the two input rates.
    low, high = sorted((tariff["input"], tariff["cacheRead"]))
    inputs = row["prompt_tokens"]
    output = Decimal(row["completion_tokens"]) * tariff["output"]
    reported = Decimal(row["cost_usd"])

    def charge(higher_tokens):
        return ((inputs - higher_tokens) * low + higher_tokens * high + output) / MILLION

    if reported < charge(0) or reported > charge(inputs):
        return False
    left, right = 0, inputs
    while left < right:
        middle = (left + right) // 2
        if charge(middle) < reported:
            left = middle + 1
        else:
            right = middle
    return charge(left) == reported


def collect(rows, tasks, repeats, tariff, errors):
    valid = {}
    invalid = set()
    seen = {}
    for number, row in enumerate(rows, 1):
        if (not isinstance(row, dict) or not isinstance(row.get("task"), str)
                or row["task"] not in tasks or row.get("arm") not in ARMS
                or type(row.get("repeat")) is not int or not 1 <= row["repeat"] <= repeats):
            invalid.add(number)
            continue
        key = row["task"], row["repeat"], row["arm"]
        if key in seen:
            invalid.update((number, seen[key]))
            valid.pop(key, None)
            continue
        seen[key] = number
        if row.get("category") != tasks[row["task"]] or not valid_row(row):
            invalid.add(number)
            continue
        if tariff is not None and not possible_cost(row, tariff):
            invalid.add(number)
            errors.add("trial_cost_mismatch")
            continue
        valid[key] = row
    return valid, sorted(invalid)


def totals(tasks, repeats, valid):
    categories = {}
    missing = []
    gaps = {}
    overall = {"paired": 0, "passed": {"A": 0, "B": 0}}
    for task, category in tasks.items():
        counts = categories.setdefault(category, {"paired": 0, "passed": {"A": 0, "B": 0}})
        rounds = {r for t, r, _ in valid if t == task}
        if not rounds:
            missing.append(task)
        # Describe gaps by counts and observed rounds. Never allocate from untrusted repeats.
        for arm in ARMS:
            observed = sorted(r for r in rounds if (task, r, arm) in valid)
            if len(observed) != repeats:
                gaps.setdefault(task, {})[arm] = {"missing": repeats - len(observed), "observed": observed}
        for r in rounds:
            if all((task, r, arm) in valid for arm in ARMS):
                for group in (counts, overall):
                    group["paired"] += 1
                    for arm in ARMS:
                        group["passed"][arm] += int(valid[task, r, arm]["passed"])
    for category, group in [*categories.items(), (None, overall)]:
        expected = repeats * (len(tasks) if category is None else 2)
        group["expected_pairs"] = expected
        group["baseline_perfect"] = (
            group["passed"]["A"] == expected if group["paired"] == expected else None
        )
    return categories, overall, missing, gaps


def same_json(a, b):
    # Python considers True == 1; evidence types must agree too.
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def check_metadata(report, tasks, planned, errors):
    if (report.get("mode") != "real" or report.get("comparison") != "native"
            or report.get("suite") != "system-prompt" or not isinstance(report.get("model"), str)
            or not report["model"].strip() or report.get("system_flag", False) is not None
            or report.get("variant", False) is not None):
        errors.add("not_native_real")
    try:
        if datetime.fromisoformat(report.get("started_at")).tzinfo is None:
            errors.add("invalid_date")
    except (TypeError, ValueError):
        errors.add("invalid_date")
    tariff = report.get("tariff_usd_per_million")
    if not isinstance(tariff, dict) or not all(amount(tariff.get(k)) for k in ("input", "output", "cacheRead")):
        errors.add("invalid_tariff")
    declared = report.get("tasks")
    if (not isinstance(declared, list) or not all(isinstance(t, str) for t in declared)
            or sorted(declared) != sorted(tasks)):
        errors.add("task_manifest_mismatch")
    if (not amount(report.get("estimated_cost_usd")) or "max_cost_usd" not in report
            or not valid_limit(report["max_cost_usd"])):
        errors.add("invalid_budget")
    if (report.get("complete") is not True or report.get("usage_unknown") is not False
            or report.get("budget_stopped") is not False or len(report["trials"]) != planned
            or any(not same_json(report.get(k), v) for k, v in (
                ("planned_trials", planned), ("completed_trials", planned), ("skipped_trials", 0)))):
        errors.add("incomplete_run")


def check_summary(report, tasks, repeats, valid, errors):
    summary = report.get("summary")
    builds = []
    for arm in ARMS:
        group = summary.get(arm) if isinstance(summary, dict) else None
        if not isinstance(group, dict) or not digest(group.get("binary_sha256")):
            errors.add("missing_build")
            continue
        builds.append(group["binary_sha256"])
        rows = [row for row in valid.values() if row["arm"] == arm]
        passed = sum(row["passed"] for row in rows)
        expected = {"arm": arm, "trials": len(rows), "passed": passed,
                    "pass_rate": passed / len(rows) if rows else 0.0}
        for key in ("prompt_tokens", "completion_tokens", "total_tokens"):
            expected[key] = sum(row[key] for row in rows)
        cost = sum((Decimal(row["cost_usd"]) for row in rows), Decimal(0))
        if (any(not same_json(group.get(key), value) for key, value in expected.items())
                or not amount(group.get("cost_usd")) or Decimal(group["cost_usd"]) != cost):
            errors.add("summary_mismatch")
    if len(builds) == 2 and builds[0] == builds[1]:
        errors.add("same_build")
    if len(valid) != len(tasks) * repeats * 2 or "task_manifest_mismatch" in errors:
        return
    if all(row["instructions_sha256"][0] == valid[t, r, "B"]["instructions_sha256"][0]
           for (t, r, arm), row in valid.items() if arm == "A"):
        errors.add("identical_initial_instructions")
    expected = paired_results(
        [{"id": task, "category": tasks[task]} for task in report["tasks"]],
        repeats, list(valid.values()),
    )
    for key in ("pairs", "categories"):
        if not same_json(report.get(key), expected[key]):
            errors.add(key + "_mismatch")
    cost = sum((Decimal(row["cost_usd"]) for row in report["trials"]), Decimal(0))
    if "invalid_budget" not in errors and report["max_cost_usd"] is not None:
        if cost >= Decimal(report["max_cost_usd"]):
            errors.add("budget_reached")
    if not amount(report.get("total_cost_usd")) or Decimal(report["total_cost_usd"]) != cost:
        errors.add("cost_mismatch")


def assess(report):
    if (not isinstance(report, dict) or not same_json(report.get("schema"), 2)
            or not isinstance(report.get("trials"), list)):
        return {"status": "insufficient_evidence", "errors": ["expected_schema_2"]}
    tasks = canonical_tasks()
    errors = set()
    repeats = report.get("repeats")
    if type(repeats) is not int or repeats < 3:
        errors.add("insufficient_repeats")
        repeats = 3
    check_metadata(report, tasks, len(tasks) * repeats * 2, errors)
    tariff = None
    if "invalid_tariff" not in errors:
        tariff = {key: Decimal(report["tariff_usd_per_million"][key]) for key in ("input", "cacheRead", "output")}
    valid, invalid = collect(report["trials"], tasks, repeats, tariff, errors)
    categories, overall, missing, gaps = totals(tasks, repeats, valid)
    if invalid:
        errors.add("invalid_trials")
    if gaps:
        errors.add("missing_rounds")
    check_summary(report, tasks, repeats, valid, errors)
    eligible = not errors
    improved = [name for name in TARGETS if categories[name]["passed"]["B"] > categories[name]["passed"]["A"]]
    not_worse = overall["passed"]["B"] >= overall["passed"]["A"]
    status = "score_met" if not_worse and len(improved) == len(TARGETS) else "score_not_met"
    return {
        "scope": "391_single_report_score_only", "status": status if eligible else "insufficient_evidence",
        "errors": sorted(errors), "invalid_trial_numbers": invalid,
        "missing_tasks": missing, "missing_rounds": gaps,
        "categories": categories, "overall": overall,
        "overall_not_worse": not_worse if eligible else None,
        "improved_targets": improved if eligible else None,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    args = parser.parse_args(argv)
    try:
        result = assess(json.loads(args.report.read_bytes(), object_pairs_hook=unique_object))
    except (OSError, ValueError, RecursionError, ArithmeticError, KeyError, TypeError):
        result = {"status": "insufficient_evidence", "errors": ["unreadable_report_or_suite"]}
    print(json.dumps(result, indent=2))
    return {"score_met": 0, "score_not_met": 1, "insufficient_evidence": 2}[result["status"]]


if __name__ == "__main__":
    raise SystemExit(main())
