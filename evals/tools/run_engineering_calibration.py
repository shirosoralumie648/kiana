"""Run the public queue CLI contract against actual agents in isolated native images."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from eval_manifest import generate_plan, reconcile
from harbor_receipts import write_json
from harbor_snapshot import task_sha256
from wiretap_proxy import analyze_trial_dir


def run(args):
    from native_work import DockerTrial, MODEL_CATALOG, NativeProtocolError, gateway_profile

    suite = args.suite.resolve()
    task = json.loads((suite / "task.json").read_text())
    run_dir = args.output.resolve()
    run_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (run_dir / "runner.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        image = subprocess.check_output(
            ["docker", "image", "inspect", "--format", "{{.Id}}", args.image], text=True
        ).strip()
        plan = generate_plan({"run_id": run_dir.name, "products": args.products, "suites": [
            {"suite": "engineering-calibration", "tasks": [task["id"]],
             "conditions": [args.condition], "repeats": 1}
        ]})
        profile = gateway_profile(args.model)
        if profile is None:
            raise ValueError("model missing from eval catalog")
        if subprocess.check_output(["docker", "network", "inspect", "--format", "{{.Internal}}", args.network],
                                   text=True).strip() != "true":
            raise ValueError("expected an internal evaluation network")
        metadata = {"plan": plan, "model": args.model, "suite_sha256": task_sha256(suite),
                    "image_id": image, "timeout_seconds": args.timeout,
                    "network": args.network, "profile_sha256": hashlib.sha256(MODEL_CATALOG.read_bytes()).hexdigest(),
                    "effective_effort": profile["ultraEffort"] if args.reasoning_effort == "ultra" else args.reasoning_effort,
                    "reasoning_effort": args.reasoning_effort, "base_url": args.base_url}
        manifest = run_dir / "manifest.json"
        if manifest.exists() and json.loads(manifest.read_text()) != metadata:
            raise ValueError("run configuration changed; select a new output directory")
        write_json(manifest, metadata)
        records = []
        for item in plan["trials"]:
            trial_id = item["trial_id"]
            attempt_dir = run_dir / trial_id
            receipt = run_dir / f"{trial_id}.json"
            if receipt.exists():
                records.append(json.loads(receipt.read_text()))
                continue
            if attempt_dir.exists():
                raise RuntimeError(f"interrupted trial requires reconciliation: {trial_id}")
            tag = item["product"] + "__" + trial_id
            base = args.base_url.rstrip("/") + "/trial/" + tag
            started = time.monotonic()
            row = {"trial_id": trial_id, "attempt": 1, "cost_usd": None, "reward": None}
            try:
                trial = DockerTrial(suite / "workspace", attempt_dir, item["product"],
                                    args.model, image, base, timeout=args.timeout, network=args.network,
                                    reasoning_effort=args.reasoning_effort)
                trial.deadline = time.monotonic() + args.timeout
                try:
                    work = "A" if item["product"] == "kiana" and args.condition == "product-work" else None
                    turn = trial.client.turn(task["prompt"], work=work)
                    row["turn"] = turn
                    row["status"] = "completed"
                except subprocess.TimeoutExpired:
                    row["status"] = "agent_timeout"
                except NativeProtocolError:
                    row["status"] = "product_error"
                # Grade the delivered workspace even when the client stops early.
                trial.deadline = None
                result = trial.grade(suite)
                if type(result.get("passed")) is not bool or not result.get("checks"):
                    raise ValueError("missing independent verifier evidence")
                grade_path = attempt_dir / "external_grade.json"
                write_json(grade_path, result)
                row.update(reward=int(result["passed"]), evidence=str(grade_path))
            except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as exc:
                row.update(status="unclassified_error", error_type=type(exc).__name__)
                print(f"{item['product']}: {type(exc).__name__}; see private trial directory", flush=True)
            row["elapsed_seconds"] = time.monotonic() - started
            trace = args.wiretap_root / tag
            if trace.is_dir():
                usage_path = run_dir / f"{trial_id}.wiretap.json"
                write_json(usage_path, analyze_trial_dir(trace))
                row["wiretap_evidence"] = str(usage_path)
            write_json(receipt, row)
            records.append(row)
            write_json(run_dir / "report.json", reconcile(plan, records))
        report = reconcile(plan, records)
        write_json(run_dir / "report.json", report)
        print(json.dumps(report["first"], indent=2))
        return int(any(r["status"] != "completed" for r in records))


if __name__ == "__main__":
    if sys.argv[1:2] == ["handoff"]:
        # Closed, local fixture path. No container, gateway or credentials file.
        from handoff_trial import main as run_handoff
        os.umask(0o077)
        sys.argv.pop(1)
        raise SystemExit(run_handoff())
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, default=Path(__file__).resolve().parents[1] / "suites/engineering/durable-queue")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--wiretap-root", type=Path, required=True)
    parser.add_argument("--base-url", required=True, help="Container-visible wiretap host, before /trial or /v1")
    parser.add_argument("--model", required=True)
    parser.add_argument("--image", default="kiana-eval-native:20261201")
    parser.add_argument("--products", nargs="+", choices=("kiana","codex","claude-code"), default=["kiana","codex","claude-code"])
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--network", default="kiana-eval-actors")
    parser.add_argument("--reasoning-effort", default="low")
    parser.add_argument("--condition", choices=["product-work", "native-session"], default="product-work")
    parser.add_argument("--env-file", type=Path, help="gateway credential references")
    os.umask(0o077)
    args = parser.parse_args()
    if args.env_file:
        for line in args.env_file.read_text().splitlines():
            key, sep, value = line.partition("=")
            if sep and key.strip() in ("ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY"):
                os.environ.setdefault(key.strip(), value.strip())
    raise SystemExit(run(args))
