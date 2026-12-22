"""Score fresh Kiana store observations. Only compiled-in synthetic fixtures can be sent."""
import argparse
import itertools
import json
import os
import subprocess
from statistics import mean

from local_chat import LocalChat
from memory_eval import SYSTEM, grade, summarize
from memory_eval_cases import lifecycle_cases


def observations(test_args, marker):
    result = subprocess.run(
        ["cargo", "test", "--offline", "--locked", "-p", "kiana-memory", *test_args,
         "--", "--nocapture"], check=True, text=True, stdout=subprocess.PIPE,
        env=dict(os.environ, KIANA_TEST_EXPORT_MEMORY_FIXTURES="1"),
    )
    rows = [json.loads(line.removeprefix(marker)) for line in result.stdout.splitlines()
            if line.startswith(marker)]
    if not rows:
        raise ValueError("the fixture test did not emit any observations")
    return rows


def complete(chat, question, context, fields):
    schema = {
        "type": "object", "properties": {field: {"type": "string"} for field in fields},
        "required": list(fields), "additionalProperties": False,
    }
    prompt = (context + "\n" if context else "") + question
    answer, trace = chat.call(SYSTEM, prompt, schema, limit=64, seed=1)
    trace.update(api_calls=1, provider_charge=0.0 if trace["status"] == "ok" else None)
    return answer, trace


def validate_pairs(rows, cases, conditions, key="condition"):
    expected = set(itertools.product(cases, conditions))
    actual = [(row["case"], row[key]) for row in rows]
    if set(actual) != expected or len(actual) != len(expected):
        raise ValueError("incomplete or duplicated experiment pairs")


def lifecycle(chat):
    rows = observations(["--test", "lifecycle_replay"], "KIANA_LIFECYCLE ")
    cases = {case["id"]: case for case in lifecycle_cases()}
    conditions = ["correct", "empty", "unrelated"]
    validate_pairs(rows, cases, conditions)
    graded = []
    for row in rows:
        case = cases[row["case"]]
        row["answer"], row["trace"] = complete(
            chat, case["question"], row.pop("synthetic_context"), [case["field"]])
        graded.append(grade(case, row))
    return {
        "model": chat.model, "mode": "kiana_disk_and_rendered_context",
        "overall": summarize(graded),
        "by_condition": {key: summarize([row for row in graded if row["condition"] == key])
                         for key in conditions},
        "observations": graded,
    }


def coverage_scores(rows):
    return {
        "cases": len(rows),
        **{stage + "_complete": sum(row[stage] == row["required"] for row in rows)
           for stage in ("pool", "selected", "delivered")},
        "answer_correct": sum(row["correct"] for row in rows),
        "omitted_constraints": sum(row["required"] - row["delivered"] for row in rows),
        "mean_recall_us": round(mean(row["elapsed_us"] for row in rows)),
        "mean_answer_ms": round(mean(row["trace"]["elapsed_ms"] for row in rows)),
        "calls": len(rows),
        "failures": sum(row["trace"]["status"] != "ok" for row in rows),
        **{key: sum(row["trace"][key] for row in rows)
           if all(row["trace"].get(key) is not None for row in rows) else None
           for key in ("prompt_tokens", "output_tokens", "provider_charge")},
    }


def coverage(chat):
    rows = observations(["--lib", "coverage_replay"], "KIANA_TEST_COVERAGE ")
    cases = {"deploy", "finance", "maintenance", "single", "ambiguous", "conflict"}
    modes = ("bm25", "coverage")
    stats = {}
    for budget in (120, 240):
        group = [row for row in rows if row["budget"] == budget]
        validate_pairs(group, cases, modes, "ranking")
        for row in group:
            question = ("Provide the exact values for " + row.pop("query")
                        + ". If sources conflict, use unknown.")
            expected = row.pop("expected")
            answer, row["trace"] = complete(chat, question, row.pop("synthetic_context"), expected)
            row["correct"] = answer == expected
        stats[budget] = {key: coverage_scores([row for row in group if row["ranking"] == key])
                         for key in modes}
    return {"model": chat.model, "mode": "kiana_rank_and_render",
            "by_budget": stats, "observations": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--local-model", action="store_true", required=True)
    parser.add_argument("--coverage", action="store_true")
    args = parser.parse_args()
    run = coverage if args.coverage else lifecycle
    print(json.dumps(run(LocalChat()), indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
