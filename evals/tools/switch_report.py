"""Reconcile an explicitly scheduled serial/switch calibration run and its model usage."""

import argparse
import json
from pathlib import Path

from eval_manifest import generate_plan, reconcile
from harbor_receipts import write_json
from paired_report import report as paired
from wiretap_proxy import analyze_trial_dir


def write_switch_report(run_dir: Path, task_id: str, wiretap_root: Path | None = None):
    schedule = json.loads((run_dir / "plan.json").read_text())
    pairs = [(item["product"], item["condition"]) for item in schedule["trials"]]
    products = sorted({p for p, _ in pairs})
    conditions = sorted({c for _, c in pairs})
    if len(set(pairs)) != len(pairs) or len(pairs) != len(products) * len(conditions):
        raise ValueError("expected a rectangular, unique switch schedule")
    plan = generate_plan({"run_id": run_dir.name, "products": products, "suites": [
        {"suite": schedule.get("suite", "work-switch-calibration"), "tasks": [task_id], "conditions": conditions, "repeats": 1}
    ]})
    records = []
    for trial in plan["trials"]:
        path = run_dir / trial["product"] / trial["condition"] / "receipt.json"
        if not path.is_file():
            continue
        data = json.loads(path.read_text())
        if (data["task"], data["product"], data["condition"], data["model"]) != (
            task_id, trial["product"], trial["condition"], schedule["model"]
        ):
            raise ValueError(f"receipt identity mismatch in {path}")
        status = data["status"]
        if status == "running":
            continue
        outcome = {"checkpoint_failed":"completed", "client_error":"product_error"}.get(status, status)
        reward = data.get("reward")
        if outcome == "completed" and (reward not in (0,1) or (reward == 1 and not (data.get("final") or {}).get("passed"))):
            raise ValueError(f"missing independent verifier verdict in {path}")
        record = {"trial_id":trial["trial_id"], "attempt":1, "status":outcome, "reward":reward,
                  "evidence":str(path), "cost_usd":None,
                  "elapsed_seconds":data["finished_at"] - data["started_at"]}
        tag = data["wiretap_tag"]
        if not tag or tag in (".","..") or Path(tag).name != tag:
            raise ValueError("invalid wiretap tag")
        if wiretap_root is not None and (wiretap_root / tag).is_dir():
            usage = analyze_trial_dir(wiretap_root / tag)
            record["usage"] = usage["totals"]
            record["usage_coverage"] = usage["usage_coverage"]
        records.append(record)
    result = reconcile(plan, records)
    write_json(run_dir / "execution_report.json",result)
    write_json(run_dir / "paired.json",paired(result))
    return result


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_dir",type=Path)
    parser.add_argument("task_id")
    parser.add_argument("--wiretap-root",type=Path)
    args=parser.parse_args()
    print(json.dumps(write_switch_report(args.run_dir,args.task_id,args.wiretap_root)["first"],indent=2))
