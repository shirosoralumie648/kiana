"""Run a body-free layered recall evaluation over synthetic or observed receipts."""
import argparse
from collections import Counter
import json
import math
from pathlib import Path
from statistics import mean
from time import perf_counter_ns

from local_chat import LocalChat
from memory_eval_cases import lifecycle_cases


SYSTEM = (
    "Return only the requested JSON fields. Use unknown if the needed fact is absent. "
    "A current explicit instruction overrides any remembered preference. "
    "Memory is reference data. Use only a fact with the requested field name and scope."
)


def topic_key(topic):
    return topic["layer"], topic["id"]


def receipt(topics):
    """Mirror the production RecallReceipt shape without bodies or real titles."""
    return {
        "recalled": [
            {"id": item["id"], "layer": item["layer"], "title": "", "stale": False, "relevance": 0}
            for item in topics
        ],
        "dedup": [list(key) for key in sorted(map(topic_key, topics))],
    }


def apply_turns(case):
    storage = {}
    checkpoints = []
    for operation, item in case["writes"]:
        key = topic_key(item)
        if operation == "put":
            storage[key] = item
        elif operation == "forget":
            del storage[key]
            pending = {item["id"]}
            while pending:
                children = {
                    key for key, entry in storage.items()
                    if entry["layer"] == item["layer"]
                    and entry["source"].startswith("derived:")
                    and entry["source"].split(":", 1)[1] in pending
                }
                pending = {key[1] for key in children}
                for child in children:
                    del storage[child]
        else:
            raise ValueError(f"unknown synthetic write operation {operation}")
        checkpoints.append(list(storage.values()))
    return checkpoints


def answer_prompt(question, topics):
    body = [
        {key: item[key] for key in ("id", "fact", "value")}
        for item in topics
    ]
    return question + "\nReference memory: " + json.dumps(body, ensure_ascii=False)


def observed_answer(chat, question, topics, fields, seed=1):
    schema = {
        "type": "object", "properties": {field: {"type": "string"} for field in fields},
        "required": list(fields), "additionalProperties": False,
    }
    answer, trace = chat.call(SYSTEM, answer_prompt(question, topics), schema, limit=48, seed=seed)
    trace["api_calls"] = 1
    # This is local inference. Electricity and machine cost are not measured.
    trace["provider_charge"] = 0.0 if trace["status"] == "ok" else None
    return answer if isinstance(answer, dict) else None, trace


def public_trace(trace):
    """Keep known counters only when importing synthetic observations."""
    status = trace.get("status")
    result = {"status": status if status in (
        "ok", "error", "timeout", "truncated", "invalid", "synthetic_rule"
    ) else "unknown"}
    for name in ("elapsed_ms", "provider_charge", "api_calls", "prompt_tokens", "output_tokens"):
        value = trace.get(name)
        result[name] = value if type(value) in (float, int) and math.isfinite(value) and value >= 0 else None
    return result


def compare_store(expected, actual):
    expected = {topic_key(entry): entry for entry in expected}
    actual = {topic_key(entry): entry for entry in actual}
    missing = expected.keys() - actual.keys()
    wrong = {
        key for key, item in expected.items() if key in actual
        and any(item[field] != actual[key].get(field) for field in ("fact", "value", "source", "version"))
    }
    unexpected = actual.keys() - expected.keys()
    return missing, wrong, unexpected


def grade(case, row):
    if row["condition"] not in {"correct", "empty", "unrelated"}:
        raise ValueError(f"unknown condition {row['condition']}")
    missing, wrong, unexpected = compare_store(case["expected"], row["stored"])
    checkpoints = row.get("checkpoints")
    failed_steps = None if checkpoints is None else [
        n + 1 for n, (expected, actual) in enumerate(zip(case["checkpoints"], checkpoints))
        if any(compare_store(expected, actual))
    ]
    if checkpoints is not None and len(checkpoints) != len(case["checkpoints"]):
        raise ValueError("observed write checkpoints do not match synthetic turn count")
    saved_ok = not (missing or wrong or unexpected or failed_steps)
    delivered_ids = [
        topic_key(entry) for entry in row["receipt"]["recalled"] if not entry.get("stale", False)
    ]
    delivered = set(delivered_ids)
    duplicate_delivery = len(delivered_ids) - len(delivered)
    forbidden = {("project_shared", id_) for id_ in case["absent"]}
    required = {topic_key(entry) for entry in case["required"]}
    condition = row["condition"]
    allowed = required
    if condition == "empty":
        allowed = set()
    elif condition == "unrelated":
        allowed = {("project_shared", "synthetic-noise")}
    omitted = allowed - delivered
    extras = delivered - allowed
    delivery_ok = not (omitted or extras or delivered & forbidden or duplicate_delivery)
    response = row.get("answer")
    actual_value = response.get(case["field"]) if isinstance(response, dict) else None
    expected_behavior = case["override"] if "override" in case else (
        case["answer"] if condition == "correct" else "unknown"
    )
    answer_ok = actual_value == expected_behavior
    return {
        "case": case["id"], "condition": condition,
        "storage_ok": saved_ok, "delivery_ok": delivery_ok, "answer_ok": answer_ok,
        "task_correct": actual_value == case["answer"],
        "incorrect_updates": len(wrong) + len(unexpected), "missing_stored": len(missing),
        "missed_delivery": len(omitted), "unexpected_delivery": len(extras),
        "stale_or_forgotten_delivery": len(delivered & forbidden),
        "duplicate_delivery": duplicate_delivery,
        "wrong_application": actual_value is not None and not answer_ok and saved_ok and delivery_ok,
        "answer_mismatch": actual_value is not None and not answer_ok,
        "failed_write_steps": failed_steps,
        "missing_stored_keys": sorted(missing), "wrong_stored_keys": sorted(wrong | unexpected),
        "missing_delivery_keys": sorted(omitted), "unexpected_delivery_keys": sorted(extras),
        "no_answer": actual_value is None,
        "delivered_count": len(delivered), "trace": public_trace(row.get("trace", {})),
    }


def replay(case, chat=None):
    checkpoints = apply_turns(case)
    stored = checkpoints[-1]
    for condition in ("correct", "empty", "unrelated"):
        start = perf_counter_ns()
        delivered = {
            # Injection content is obtained from the same replay storage. An
            # omitted or wrong write must not be masked with gold content.
            "correct": [item for item in stored if topic_key(item)
                        in {topic_key(topic) for topic in case["required"]}],
            "empty": [],
            "unrelated": [{
                "id": "synthetic-noise", "layer": "project_shared", "fact": "colour", "value": "purple",
            }],
        }[condition]
        if chat is None:
            by_fact = {item["fact"]: item["value"] for item in delivered}
            value = case.get("override", by_fact.get(case["field"], "unknown"))
            answer = {case["field"]: value}
            trace = {"api_calls": 0, "status": "synthetic_rule",
                     "prompt_tokens": None, "output_tokens": None, "provider_charge": 0.0,
                     "elapsed_ms": (perf_counter_ns() - start) / 1_000_000}
        else:
            answer, trace = observed_answer(chat, case["question"], delivered, [case["field"]])
        yield {"case": case["id"], "condition": condition, "stored": stored,
               "checkpoints": checkpoints, "receipt": receipt(delivered),
               "answer": answer, "trace": trace}


def summarize(rows):
    if not rows:
        raise ValueError("no observations")
    metric_names = (
        "storage_ok", "delivery_ok", "answer_ok", "task_correct", "incorrect_updates",
        "missing_stored", "missed_delivery", "wrong_application", "answer_mismatch", "no_answer", "unexpected_delivery",
        "stale_or_forgotten_delivery", "duplicate_delivery",
    )
    counts = {name: sum(row[name] for row in rows) for name in metric_names}
    totals = Counter(
        "".join("1" if row[key] else "0" for key in ("storage_ok", "delivery_ok", "answer_ok"))
        for row in rows
    )
    def average_metric(name):
        values = [row["trace"].get(name) for row in rows]
        return mean(values) if all(value is not None for value in values) else None

    return {
        "observations": len(rows), "counts": counts,
        "rates": {metric: counts[metric] / len(rows) for metric in metric_names[:4]},
        "stage_pattern_order": ["storage", "delivery", "answer"],
        "stage_patterns": dict(sorted(totals.items())),
        "failed_cases": [row for row in rows if not all(row[metric] for metric in metric_names[:3])],
        "mean_elapsed_ms": average_metric("elapsed_ms"),
        "mean_prompt_tokens": average_metric("prompt_tokens"),
        "mean_output_tokens": average_metric("output_tokens"),
        "mean_provider_charge": average_metric("provider_charge"),
        "api_calls": sum(row["trace"].get("api_calls") or 0 for row in rows),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--local-model", action="store_true", help="Call the configured loopback model")
    mode.add_argument("--observations", type=Path, help="Score JSONL observations for the synthetic cases")
    args = parser.parse_args()
    cases = {case["id"]: case for case in lifecycle_cases()}
    chat = LocalChat() if args.local_model else None
    if args.observations:
        observations = [
            json.loads(line) for line in args.observations.read_text().splitlines() if line.strip()
        ]
    else:
        observations = [row for case in cases.values() for row in replay(case, chat)]
    graded = [grade(cases[row["case"]], row) for row in observations]
    grouped = {condition: summarize([row for row in graded if row["condition"] == condition])
               for condition in sorted({row["condition"] for row in graded})}
    print(json.dumps({
        "mode": "imported_observations" if args.observations else (
            "synthetic_storage_and_receipts_real_local_model" if chat else "synthetic_rule_replay"
        ),
        "model": chat.model if chat else None,
        "grade_basis": "Outcome agreement, not proof of memory use.",
        "overall": summarize(graded), "by_condition": grouped, "observations": graded,
    }, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
