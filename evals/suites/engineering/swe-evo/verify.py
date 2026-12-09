"""Stage one SWE-EVO candidate or control for the pinned upstream scoring program."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkout", type=Path, required=True)
    parser.add_argument("--dataset", type=Path, required=True)
    parser.add_argument("--instance", required=True)
    parser.add_argument("--output", type=Path, required=True)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--patch", type=Path)
    group.add_argument("--control", choices=["gold", "noop"])
    args = parser.parse_args()
    manifest = json.loads((args.dataset / "manifest.json").read_text())
    selected = next((row for row in manifest["tasks"] if row["id"] == args.instance), None)
    if selected is None:
        parser.error("unknown instance")
    checkout = args.checkout.resolve()
    revision = subprocess.check_output(["git", "-C", checkout, "rev-parse", "HEAD"], text=True).strip()
    if revision != manifest["revision"]:
        parser.error("verifier checkout revision differs from materialized dataset")
    row = json.loads((args.dataset / "verifier" / args.instance / "task.json").read_text())
    patch = args.patch.read_text() if args.patch else row["patch"] if args.control == "gold" else ""
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    task_dir = output / "output_final"
    task_dir.mkdir()
    (task_dir / f"{args.instance}.json").write_text(json.dumps(row))
    pred_dir = output / (args.control or "candidate-" + hashlib.sha256(os.fsencode(output)).hexdigest()[:16])
    pred_dir.mkdir()
    (pred_dir / "preds.json").write_text(json.dumps({args.instance: {"model_patch": patch}}))
    with (output / "upstream.log").open("w") as log:
        proc = subprocess.run(
            [sys.executable, str(checkout / "SWE-bench/evaluate_instance.py"), "--instance", args.instance,
             "--scaffold", "SWE-agent", "--max_workers", "1", "--trajectories_path", str(pred_dir)],
            cwd=output, stdout=log, stderr=subprocess.STDOUT,
        )
    matches = list((output / "logs").rglob("report.json"))
    if proc.returncode or len(matches) != 1:
        raise RuntimeError(f"upstream exited {proc.returncode}, {len(matches)} report(s); see {output / 'upstream.log'}")
    result = json.loads(matches[0].read_text())[args.instance]
    if type(result.get("resolved")) is not bool:
        raise RuntimeError("upstream report lacks a resolved verdict")
    print(json.dumps({"id": args.instance, "resolved": result["resolved"], "report": str(matches[0])}))
    if args.control and result["resolved"] != (args.control == "gold"):
        raise RuntimeError("control did not receive the expected verdict")


if __name__ == "__main__":
    os.umask(0o077)
    main()
