"""Offline checks and aggregate evidence for comparisons of two CLI builds."""

from __future__ import annotations

import hashlib
import json
import os
from decimal import Decimal
from pathlib import Path

from wiretap_cost import decimal_text


def verify_binary(binary: Path, expected: str) -> None:
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("native CLI must be an executable file")
    with binary.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    if digest.hexdigest() != expected:
        raise ValueError("native CLI SHA-256 mismatch")


def resolve_builds(args) -> dict[str, Path]:
    inputs = (args.cli_a, args.cli_b, args.sha256_a, args.sha256_b)
    if all(value is None for value in inputs):
        return {}
    if not all(inputs):
        raise ValueError("provide --cli-a, --cli-b, --sha256-a and --sha256-b together")
    if args.fake or any(value is not None for value in (
        args.cli, args.snapshot, args.prompt_a, args.prompt_b, args.variant, args.system_flag,
    )):
        raise ValueError("native comparisons cannot use --fake, --cli or prompt overrides")
    if args.sha256_a == args.sha256_b:
        raise ValueError("native comparison requires two different builds")
    builds = {"A": Path(args.cli_a).resolve(), "B": Path(args.cli_b).resolve()}
    verify_binary(builds["A"], args.sha256_a)
    verify_binary(builds["B"], args.sha256_b)
    return builds


def request_digest(body: bytes, model: str) -> str | None:
    """Hash the ordered Chat Completions instruction messages, never their user data."""
    try:
        request = json.loads(body)
        if request.get("model") != model:
            return None
        instructions = [
            message for message in request["messages"]
            if message.get("role") in ("system", "developer") and message.get("content")
        ]
    except (ValueError, KeyError, AttributeError, TypeError):
        return None
    if not instructions:
        return None
    encoded = json.dumps(instructions, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def valid_grade(payload: object, exit_code: int) -> bool:
    if not isinstance(payload, dict) or not isinstance(payload.get("passed"), bool):
        return False
    checks = payload.get("checks")
    if not isinstance(checks, list) or not checks:
        return False
    ids = set()
    for check in checks:
        if not isinstance(check, dict) or not isinstance(check.get("passed"), bool):
            return False
        name = check.get("id")
        if not isinstance(name, str) or not name.strip() or name in ids:
            return False
        ids.add(name)
        failure = check.get("failure")
        if check["passed"]:
            if failure is not None:
                return False
        elif not isinstance(failure, str) or not failure.strip():
            return False
    passed = all(check["passed"] for check in checks)
    return payload["passed"] == passed and exit_code == (0 if passed else 1)


def invalid_reason(row: dict, records: list[dict], model: str, stdout: str) -> str | None:
    if row["timed_out"]:
        return "timeout"
    if row["budget_exceeded"]:
        return "budget"
    if "provider_error" in row["provider_errors"]:
        return "provider_error"
    if "incomplete_usage" in row["provider_errors"]:
        return "incomplete_usage"
    if "unverified_request_or_model" in row["provider_errors"]:
        return "unverified_request_or_model"
    if row["exit_code"] != 0:
        return "cli_exit"
    if row["grader_error"]:
        return "grader_error"
    if row["provider_errors"] or any(
        not 200 <= record["status"] < 300 or record["error"] for record in records
    ):
        return "provider_error"
    if not records or not stdout.strip():
        return "no_reply"
    if any(record["model"] != model or not record["instructions_sha256"] for record in records):
        return "unverified_request_or_model"
    if any(record["usage_status"] != "complete" for record in records):
        return "incomplete_usage"
    final = records[-1]
    if final["stop_reason"] != "stop" or not final["text_chars"] or final["tool_calls"]:
        return "incomplete_reply"
    return None


def native_row(row: dict, records: list[dict], model: str, stdout: str) -> dict:
    reason = invalid_reason(row, records, model, stdout)
    # Grader failures, file paths, command arguments and error details can quote user data.
    return {
        **{key: row[key] for key in (
            "task", "category", "arm", "repeat", "changed_files", "prompt_tokens",
            "completion_tokens", "total_tokens", "elapsed_ms", "cost_usd", "exit_code",
            "timed_out", "model_calls", "budget_exceeded",
        )},
        "passed": reason is None and row["passed"],
        "invalid_reason": reason,
        "usage_unknown": row["timed_out"] or bool(row["provider_errors"])
        or any(record["usage_status"] != "complete" for record in records),
        "instructions_sha256": [record["instructions_sha256"] for record in records],
    }


def paired_results(tasks: list[dict], repeats: int, rows: list[dict]) -> dict:
    index = {(row["task"], row["repeat"], row["arm"]): row for row in rows}
    categories = {}
    pairs = []
    for task in tasks:
        category = task["category"]
        stats = categories.setdefault(category, {
            "paired": 0, "incomplete": 0, "passed": {"A": 0, "B": 0},
            "cost_usd": {"A": "0", "B": "0"},
        })
        for repeat in range(1, repeats + 1):
            results = {}
            for arm in ("A", "B"):
                row = index.get((task["id"], repeat, arm))
                if row is None:
                    results[arm] = "skipped"
                    continue
                results[arm] = row["invalid_reason"] or ("pass" if row["passed"] else "fail")
                stats["cost_usd"][arm] = decimal_text(
                    Decimal(stats["cost_usd"][arm]) + Decimal(row["cost_usd"])
                )
            complete = all(result in ("pass", "fail") for result in results.values())
            if complete:
                stats["paired"] += 1
                for arm, result in results.items():
                    stats["passed"][arm] += int(result == "pass")
            else:
                stats["incomplete"] += 1
            pairs.append({"task": task["id"], "repeat": repeat, "category": category,
                          "complete": complete, **results})
    return {"pairs": pairs, "categories": categories,
            "complete": bool(pairs) and all(pair["complete"] for pair in pairs)}
