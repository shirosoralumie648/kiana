"""Three-way task-paired comparisons from the external trial ledger's first-attempt outcomes."""

import argparse
from collections import Counter, defaultdict
import hashlib
import itertools
import json
from pathlib import Path
import random
from statistics import mean


def comparison(values, seed):
    # Each element is one independent task, regardless of the number of repeats.
    n = len(values)
    result = {"tasks": n, "difference_pp": 100 * mean(values) if n else None,
              "wins": sum(v > 0 for v in values), "ties": values.count(0),
              "losses": sum(v < 0 for v in values), "paired_bootstrap_95_pp": None}
    if n >= 2:
        rng = random.Random(seed)
        draws = sorted(100 * sum(rng.choices(values, k=n)) / n for _ in range(5000))
        result["paired_bootstrap_95_pp"] = [draws[124], draws[4874]]
    return result


def report(source):
    """Use only explicitly planned cells. Refuse mismatched denominators or duplicate trial dimensions."""
    by_suite = defaultdict(lambda: defaultdict(lambda: defaultdict(dict)))
    for row in source["trials"]:
        cells = by_suite[row["suite"]][row["condition"]][row["product"]]
        key = (row["task"], row["repeat"])
        if key in cells:
            raise ValueError(f"duplicate planned cell {key}")
        cells[key] = row["first_outcome"]
    output = []
    incomplete = any(row["first_outcome"] in ("unobserved", "not_started") for row in source["trials"])
    for suite, conditions in sorted(by_suite.items()):
        all_products = sorted(set.union(*(set(products) for products in conditions.values())))
        for a, b in itertools.combinations(all_products, 2):
            condition_scores = {}
            for condition, products in sorted(conditions.items()):
                left, right = products.get(a, {}), products.get(b, {})
                if not left or set(left) != set(right):
                    raise ValueError(f"unpaired matrix: {suite}/{condition}/{a}/{b}")
                deltas = defaultdict(list)
                for task, repeat in sorted(left):
                    key = (task, repeat)
                    observed = left[key] != "unobserved" and right[key] != "unobserved"
                    delta = int(left[key] == "passed") - int(right[key] == "passed") if observed else None
                    deltas[task].append(delta)
                # A partially observed task cannot supply a fixed-repeat estimate.
                per_task = {task: mean(ds) for task, ds in deltas.items() if None not in ds}
                condition_scores[condition] = per_task
                seed = hashlib.sha256(json.dumps([source["run_id"], suite, condition, a, b]).encode()).hexdigest()
                output.append({"suite": suite, "condition": condition, "contrast": [a, b],
                               "planned_pairs": len(left),
                               "missing_receipts": [list(left.values()).count("unobserved"),
                                                    list(right.values()).count("unobserved")],
                               "first_outcome_counts": {p: dict(sorted(Counter(products[p].values()).items()))
                                                        for p in (a, b)},
                               "per_task_difference": per_task, **comparison(list(per_task.values()), seed)})
            if {"serial", "switch"} <= condition_scores.keys():
                serial, switch = condition_scores["serial"], condition_scores["switch"]
                for product in (a, b):
                    if set(conditions["serial"][product]) != set(conditions["switch"][product]):
                        raise ValueError("serial and switch trial schedules differ")
                diff = {t: serial[t] - switch[t] for t in sorted(serial.keys() & switch.keys())}
                output.append({"suite": suite, "condition": "switch_loss_difference", "contrast": [a,b],
                               "per_task_difference": diff,
                               **comparison(list(diff.values()), f"{source['run_id']}/{suite}/{a}/{b}")})
    return {"run_id": source["run_id"], "unit": "task", "outcome": "first-attempt autonomous pass per planned trial",
            "provisional": incomplete, "pairing": "complete first-attempt receipts for every scheduled repeat",
            "comparisons": output}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reconciliation", type=Path)
    args = parser.parse_args()
    print(json.dumps(report(json.loads(args.reconciliation.read_text())), ensure_ascii=False, indent=2))
