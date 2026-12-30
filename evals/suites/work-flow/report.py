#!/usr/bin/env python3
"""Validate externally collected Work evaluation records without executing them."""

import hashlib
import json
import math
import random
import re
import statistics
import sys
from itertools import combinations
from pathlib import Path

STRATEGIES = ("agent", "work", "delegated")
HEX = re.compile(r"[0-9a-f]{64}\Z")
IDENT = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_-]*\Z")


def fail(message):
    raise ValueError(message)


def contained(root, name, kind):
    if not isinstance(name, str) or not name or Path(name).is_absolute():
        fail(f"invalid {kind} path")
    parts = Path(name).parts
    if ".." in parts:
        fail(f"invalid {kind} path")
    path = root
    for part in parts:
        path = path / part
        if path.is_symlink():
            fail(f"symlink in {kind} path")
    if not path.exists() or not path.resolve().is_relative_to(root.resolve()):
        fail(f"missing or escaping {kind} path")
    return path


def number(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def unique_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            fail("duplicate JSON field")
        fields[key] = value
    return fields


def load(path):
    raw = path.read_bytes()
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
    if not isinstance(data, dict) or type(data.get("version")) is not int or data["version"] != 1:
        fail(f"unsupported format: {path}")
    return data, hashlib.sha256(raw).hexdigest()


MIN_TASKS = 6
DRAWS = 5000
SEED = 20261201
UNKNOWN = "看不出差别"


def metric_summary(differences, complete):
    interval = None
    conclusion = UNKNOWN
    if len(differences) >= 2:
        # Restart with the same seed to resample the same tasks for each metric.
        rng = random.Random(SEED)
        draws = [statistics.mean(rng.choices(differences, k=len(differences))) for _ in range(DRAWS)]
        cuts = statistics.quantiles(draws, n=200, method="inclusive")
        interval = [cuts[4], cuts[194]]
        if complete and interval[0] > 0:
            conclusion = "区间高于零"
        elif complete and interval[1] < 0:
            conclusion = "区间低于零"
    return {
        "mean_difference": statistics.mean(differences) if differences else None,
        "paired_bootstrap_95": interval,
        "conclusion": conclusion,
    }


def compare(ids, groups, left, right):
    included, excluded = [], []
    differences = {name: [] for name in ("stable_success", "cost", "seconds", "questions")}
    for task in sorted(ids):
        a, b = groups[task, left], groups[task, right]
        if a["missing"] or b["missing"]:
            excluded.append(task)
            continue
        included.append(task)
        differences["stable_success"].append(int(a["stable_success"]) - int(b["stable_success"]))
        for metric in ("cost", "seconds", "questions"):
            differences[metric].append(
                statistics.mean(x[metric] - y[metric] for x, y in zip(a["runs"], b["runs"], strict=True))
            )
    complete = len(included) >= MIN_TASKS and not excluded
    return {
        "left": left,
        "right": right,
        "included": included,
        "excluded": excluded,
        "metrics": {name: metric_summary(values, complete) for name, values in differences.items()},
    }


def report(manifest_path, runs_path, evidence_root):
    manifest, manifest_hash = load(manifest_path)
    runs, runs_hash = load(runs_path)
    tasks = manifest.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        fail("tasks must be a nonempty list")
    ids = set()
    for task in tasks:
        if (
            not isinstance(task, dict)
            or not isinstance(task.get("id"), str)
            or not IDENT.fullmatch(task["id"])
            or task["id"] in ids
        ):
            fail("invalid or duplicate task id")
        ids.add(task["id"])
        task_root = contained(manifest_path.parent, task["id"], "task")
        if not task_root.is_dir():
            fail("task must be a directory")
        for field in ("goal", "starter", "user", "events"):
            path = contained(task_root, task.get(field), field)
            if (field == "starter" and not path.is_dir()) or (field != "starter" and not path.is_file()):
                fail(f"invalid {field} type")
        if not isinstance(task.get("private_sha256"), str) or not HEX.fullmatch(task["private_sha256"]):
            fail("invalid private material hash")
    records = runs.get("runs")
    if not isinstance(records, list):
        fail("runs must be a list")
    seen = {}
    run_ids = set()
    evidence_files = set()
    evidence_hashes = set()
    for record in records:
        if not isinstance(record, dict):
            fail("invalid run")
        task, strategy, repeat = record.get("task"), record.get("strategy"), record.get("repeat")
        if (
            not isinstance(task, str)
            or task not in ids
            or strategy not in STRATEGIES
            or type(repeat) is not int
            or repeat not in (1, 2, 3)
        ):
            fail("invalid run identity")
        key = (task, strategy, repeat)
        if key in seen:
            fail("duplicate run")
        if "run_id" in record:
            run_id = record["run_id"]
            if not isinstance(run_id, str) or not run_id.strip() or run_id.strip() in run_ids:
                fail("invalid or duplicate run_id")
            run_ids.add(run_id.strip())
        if (
            type(record.get("success")) is not bool
            or not number(record.get("cost"))
            or not number(record.get("seconds"))
            or type(record.get("questions")) is not int
            or record["questions"] < 0
        ):
            fail("missing or invalid outcome")
        stages = record.get("stages")
        if (
            not isinstance(stages, dict)
            or not stages
            or any(not isinstance(k, str) or not k.strip() or not number(v) for k, v in stages.items())
        ):
            fail("missing or invalid stage scores")
        evidence = contained(evidence_root, record.get("evidence"), "evidence")
        digest = record.get("sha256")
        if (
            not evidence.is_file()
            or not evidence.stat().st_size
            or not isinstance(digest, str)
            or not HEX.fullmatch(digest)
            or hashlib.sha256(evidence.read_bytes()).hexdigest() != digest
        ):
            fail("missing or mismatched evidence")
        stat = evidence.stat()
        identity = (stat.st_dev, stat.st_ino)
        if identity in evidence_files or digest in evidence_hashes:
            fail("evidence reused across runs")
        evidence_files.add(identity)
        evidence_hashes.add(digest)
        seen[key] = {
            k: record[k]
            for k in (
                "task",
                "strategy",
                "repeat",
                "run_id",
                "success",
                "cost",
                "seconds",
                "questions",
                "stages",
                "evidence",
                "sha256",
            )
            if k in record
        }
    groups = {}
    for task in sorted(ids):
        for strategy in STRATEGIES:
            present = [seen[(task, strategy, i)] for i in (1, 2, 3) if (task, strategy, i) in seen]
            groups[task, strategy] = {
                "task": task,
                "strategy": strategy,
                "missing": [i for i in (1, 2, 3) if (task, strategy, i) not in seen],
                "stable_success": all(r["success"] for r in present) if len(present) == 3 else None,
                "runs": present,
            }
    complete = len(ids) >= MIN_TASKS and all(not g["missing"] for g in groups.values())
    return {
        "version": 1,
        "sources": {
            "manifest_sha256": manifest_hash,
            "runs_sha256": runs_hash,
            "private_sha256": {t["id"]: t["private_sha256"] for t in tasks},
        },
        "groups": list(groups.values()),
        "pairs": [compare(ids, groups, left, right) for right, left in combinations(STRATEGIES, 2)],
        "bootstrap": {"sampling_unit": "task", "draws": DRAWS, "seed": SEED},
        "comparison": "仅描述登记数据" if complete else UNKNOWN,
        "comparison_reason": "未验证实验条件或证据真实性" if complete else "不足六题或三种做法未全部跑满三次",
    }


def main():
    if len(sys.argv) != 4:
        print("usage: report.py MANIFEST.json RUNS.json EVIDENCE_DIR", file=sys.stderr)
        return 2
    try:
        result = report(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
        output = json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False)
    except (ValueError, OSError, TypeError, OverflowError) as exc:
        print(f"invalid input: {exc}", file=sys.stderr)
        return 1
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
