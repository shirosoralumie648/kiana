"""Calibrate fixed-ranking memory depth using paired local-model observations."""
import argparse
from collections import Counter, defaultdict
from itertools import combinations
import json
import random
import re
from statistics import mean, median

from local_chat import LocalChat
from memory_eval import observed_answer, receipt
from memory_eval_cases import calibration_cases


DEPTHS = (0, 1, 3, 5, 8)
DEFAULT_DEPTH = 5
MIN_CALIBRATION_TASKS = 6
MIN_HOLDOUT_TASKS = 6
RANKER = "fixed_fixture_rank_v1"


def select_memory(task, depth, budget):
    """Use a fixed ranked prefix and a shared memory-data budget in every arm."""
    if depth == 0:
        return []
    selected = []
    for entry in task["ranked"][:depth]:
        rendered = json.dumps(
            [{key: item[key] for key in ("id", "fact", "value")} for item in [*selected, entry]],
            ensure_ascii=False,
        )
        # Conservative upper estimate for these tiny synthetic ASCII objects.
        # The request still records measured input tokens separately.
        if len(re.findall(r"[A-Za-z]+|[0-9]+|[^\w\s]", rendered)) > budget:
            break
        selected.append(entry)
    return selected


def run_trials(chat, cases, repetitions, budget):
    rows = []
    for repeat in range(repetitions):
        rng = random.Random(72 + repeat)
        tasks = list(cases)
        rng.shuffle(tasks)
        depths_by_task = {}
        for task in tasks:
            depths = list(DEPTHS)
            rng.shuffle(depths)
            depths_by_task[task["id"]] = depths
        for order, task in enumerate(tasks):
            for depth in depths_by_task[task["id"]]:
                selected = select_memory(task, depth, budget)
                expected = task["expected"]
                answer, trace = observed_answer(
                    chat, task["question"], selected, expected, seed=72 + repeat,
                )
                correct_fields = sum(
                    answer is not None and answer.get(field) == value
                    for field, value in expected.items()
                )
                rows.append({
                    "id": task["id"], "split": task["split"], "family": task["family"],
                    "repeat": repeat, "order": order, "depth": depth,
                    "recall_skipped": depth == 0,
                    "receipt": receipt(selected),
                    "delivered_count": len(selected),
                    "gradable": trace["status"] == "ok" and answer is not None,
                    "correct": correct_fields == len(expected),
                    "constraint_fraction": correct_fields / len(expected),
                    "trace": trace,
                })
    return rows


def check_pairs(rows):
    by_pair = defaultdict(dict)
    for row in rows:
        if row["depth"] not in DEPTHS:
            raise ValueError("unsupported depth")
        key = row["split"], row["family"], row["id"], row["repeat"]
        if row["depth"] in by_pair[key]:
            raise ValueError(f"duplicate observation at {key!r}")
        by_pair[key][row["depth"]] = row
    if not by_pair or any(set(pair) != set(DEPTHS) for pair in by_pair.values()):
        raise ValueError("each task and repetition must have all five paired depths")
    return by_pair


def average_trace(rows, key):
    values = [row["trace"].get(key) for row in rows]
    return mean(values) if all(value is not None for value in values) else None


def arm_stats(rows):
    return {
        "trials": len(rows), "gradable": sum(row["gradable"] for row in rows),
        "accuracy": mean(row["correct"] for row in rows),
        "constraint_accuracy": mean(row["constraint_fraction"] for row in rows),
        "mean_delivered_count": mean(row["delivered_count"] for row in rows),
        "p50_latency_ms": median(row["trace"]["elapsed_ms"] for row in rows),
        "mean_input_tokens": average_trace(rows, "prompt_tokens"),
        "mean_output_tokens": average_trace(rows, "output_tokens"),
        "mean_provider_charge": average_trace(rows, "provider_charge"),
        "api_calls": sum(row["trace"]["api_calls"] for row in rows),
        "status_counts": dict(Counter(row["trace"]["status"] for row in rows)),
    }


def paired_interval(pairs, left, right):
    """Resample distinct tasks, preserving every repetition and pair for each task."""
    by_task = defaultdict(list)
    for key, pair in pairs.items():
        by_task[key[:3]].append(int(pair[left]["correct"]) - int(pair[right]["correct"]))
    if not by_task:
        return None
    values = [mean(differences) for differences in by_task.values()]
    rng = random.Random(413)
    bootstrapped = sorted(mean(rng.choices(values, k=len(values))) for _ in range(1_000))
    return {
        "distinct_tasks": len(values), "delta_accuracy": mean(values),
        "cluster_bootstrap_95pct": [bootstrapped[25], bootstrapped[974]],
    }


def choose(arms):
    """Choose on calibration alone, breaking ties by actual smaller prompt or depth."""
    return max(arms, key=lambda depth: (
        arms[depth]["accuracy"], arms[depth]["constraint_accuracy"],
        -(arms[depth]["mean_input_tokens"] if arms[depth]["mean_input_tokens"] is not None else float("inf")),
        -depth,
    ))


def summarize(rows):
    paired = check_pairs(rows)
    families = sorted({row["family"] for row in rows})
    split = {
        name: {key: item for key, item in paired.items() if key[0] == name}
        for name in ("calibration", "holdout")
    }
    for name, pairs in split.items():
        if not pairs:
            raise ValueError(f"missing {name} split")
    ids = {name: {key[2] for key in pairs} for name, pairs in split.items()}
    if ids["calibration"] & ids["holdout"]:
        raise ValueError("calibration and holdout task IDs must differ")
    global_depth = choose({
        depth: arm_stats([pair[depth] for pair in split["calibration"].values()]) for depth in DEPTHS
    })
    report = {}
    for family in families:
        group = {name: {key: pair for key, pair in pairs.items() if key[1] == family}
                 for name, pairs in split.items()}
        if not all(group.values()):
            raise ValueError(f"family {family} must occur in both splits")
        arms = {name: {depth: arm_stats([pair[depth] for pair in pairs.values()])
                       for depth in DEPTHS} for name, pairs in group.items()}
        depth = choose(arms["calibration"])
        holdout = group["holdout"]
        comparisons = {str(other): paired_interval(holdout, depth, other)
                       for other in set((DEFAULT_DEPTH, global_depth, 0))}
        delta = comparisons[str(DEFAULT_DEPTH)]
        calibration_delta = paired_interval(group["calibration"], depth, DEFAULT_DEPTH)
        enough = (delta["distinct_tasks"] >= MIN_HOLDOUT_TASKS
                  and calibration_delta["distinct_tasks"] >= MIN_CALIBRATION_TASKS)
        all_gradable = all(all(row["gradable"] for row in pair.values())
                           for pairs in group.values() for pair in pairs.values())
        stable = (calibration_delta["cluster_bootstrap_95pct"][0] > 0
                  and delta["cluster_bootstrap_95pct"][0] > 0
                  and comparisons[str(global_depth)]["cluster_bootstrap_95pct"][0] >= 0)
        reason = ("ungradable_responses" if not all_gradable else
                  "too_few_distinct_tasks" if not enough else
                  "no_stable_gain" if not stable else "gain_on_both_splits")
        report[family] = {
            "arms": arms, "calibration_chosen_depth": depth,
            "holdout_comparisons_against_depth": comparisons,
            "holdout_all_pairwise_deltas": {
                f"{left}-{right}": paired_interval(holdout, left, right)
                for left, right in combinations(DEPTHS, 2)
            },
            "suggested_depth": depth if reason == "gain_on_both_splits" else DEFAULT_DEPTH,
            "reason": reason,
        }
    return {"uniform_calibration_depth": global_depth, "default_depth": DEFAULT_DEPTH,
            "families": report}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repetitions", type=int, default=2)
    parser.add_argument("--memory-budget", type=int, default=512)
    args = parser.parse_args()
    if args.repetitions < 2:
        parser.error("at least two reordered repetitions are required")
    if args.memory_budget < 0:
        parser.error("the memory budget must be nonnegative")
    chat = LocalChat()
    rows = run_trials(chat, list(calibration_cases()), args.repetitions, args.memory_budget)
    report = {
        "mode": "fixed_synthetic_memory_real_local_model",
        "model": chat.model, "selector": RANKER, "memory_token_estimate_budget": args.memory_budget,
        "completion_token_limit": 48,
        "repetitions": args.repetitions, "results": summarize(rows), "observations": rows,
    }
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
