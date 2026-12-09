"""Run a frozen, two-model SWE-EVO matrix with independent official grading per patch."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import itertools
import json
import os
from pathlib import Path
import subprocess
import sys

from run_candidate import MODEL_CATALOG, task_prompt
from harbor_receipts import write_json
from wiretap_proxy import analyze_trial_dir


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def official_result(directory, instance):
    files = list((directory / "logs").rglob("report.json"))
    if len(files) != 1:
        return None
    details = json.loads(files[0].read_text())[instance]
    if type(details.get("resolved")) is not bool:
        raise ValueError("official verdict missing")
    checks = {group: {status: len(tests) for status, tests in details["tests_status"][group].items()}
              for group in ("FAIL_TO_PASS", "PASS_TO_PASS")}
    return {"resolved": details["resolved"], "tests": checks, "report": str(files[0]), "sha256": sha(files[0])}


def run(args):
    here = Path(__file__).resolve().parent
    task = args.dataset / "actor" / args.instance
    public = json.loads((task / "task.json").read_text())
    manifest = json.loads((args.dataset / "manifest.json").read_text())
    expected = next(t for t in manifest["tasks"] if t["id"] == args.instance)
    if (expected["public_sha256"] != sha(task / "task.json") or
            expected["verifier_sha256"] != sha(args.dataset / "verifier" / args.instance / "task.json")):
        raise ValueError("task contents differ from the frozen manifest")
    controls = [official_result(directory, args.instance) for directory in (args.gold, args.noop)]
    if not all(controls) or not controls[0]["resolved"] or controls[1]["resolved"]:
        raise ValueError("reference and no-op must have opposite official verdicts")
    image = subprocess.check_output(["docker","image","inspect","--format","{{.Id}}",args.image], text=True).strip()
    profiles = json.loads(MODEL_CATALOG.read_text())
    products = ("kiana", "codex", "claude-code")
    jobs = []
    for repeat, (i, model) in itertools.product(range(1, args.repeats + 1), enumerate(profiles)):
        for j in range(3):
            product = products[(j + repeat - 1 + i) % 3]
            tag = f"{args.output.name}__{model.split('/')[-1]}__{product}__r{repeat}"
            jobs.append(dict(trial_id=tag, repeat=repeat, product=product, model=model))
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True, mode=0o700)
    plan = {"instance": args.instance, "stage": args.stage, "jobs": jobs, "timeout_seconds": args.timeout,
            "controls": controls, "image": image, "effort": args.reasoning_effort, "network": args.network,
            "public_sha256": expected["public_sha256"], "verifier_sha256": expected["verifier_sha256"],
            "prompt_sha256": hashlib.sha256(task_prompt(public["problem_statement"]).encode()).hexdigest(),
            "source_sha256": sha(task / "base.tar"), "revision": manifest["revision"], "gateway": args.base_url,
            "files": {f.name: sha(f) for f in [here / "run_candidate.py", here / "verify.py", MODEL_CATALOG,
                       here.parents[2] / "tools/native_work.py", Path(__file__)]}}
    if (out / "plan.json").exists() and json.loads((out / "plan.json").read_text()) != plan:
        raise ValueError("frozen run differs; select a new directory")
    write_json(out / "plan.json", plan)

    def trial(job):
        tag = job["trial_id"]
        private = out / tag
        grade = out / ("grade-" + tag)
        patch = private / "candidate.patch"
        row = {**job, "status": "pending", "resolved": None, "on_time_pass": None}
        if not patch.exists():
            if private.exists():
                raise RuntimeError(f"interrupted actor requires review: {tag}")
            subprocess.run([sys.executable, "-B", str(here / "run_candidate.py"), "--actor-input", str(task),
                            "--image", image, "--model", job["model"], "--product", job["product"], "--output", str(private),
                            "--base-url", args.base_url, "--network", args.network, "--env-file", str(args.env_file),
                            "--timeout", str(args.timeout), "--reasoning-effort", args.reasoning_effort], check=True)
        actor = json.loads((private / "receipt.json").read_text())
        result = official_result(grade, args.instance)
        if result is None:
            if grade.exists():
                raise RuntimeError(f"incomplete verifier requires review: {tag}")
            subprocess.run([str(args.verifier_python), "-B", str(here / "verify.py"), "--checkout", str(args.checkout),
                            "--dataset", str(args.dataset), "--instance", args.instance, "--patch", str(patch),
                            "--output", str(grade)], check=True)
            result = official_result(grade, args.instance)
        trace = args.wiretap_root / tag
        usage = analyze_trial_dir(trace) if trace.is_dir() else {}
        row.update(status=actor["status"], resolved=result["resolved"], grade=result,
                   on_time_pass=(actor["status"] == "submitted" and result["resolved"]), patch_sha256=sha(patch),
                   seconds=actor["agent_seconds"], usage=usage.get("totals"), coverage=usage.get("usage_coverage"))
        write_json(private / "scored.json", row)
        return row

    def safely(job):
        try:
            return trial(job)
        except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
            print(job["trial_id"], type(error).__name__, str(error), file=sys.stderr, flush=True)
            return {**job, "status": "infra_review", "error_type": type(error).__name__, "resolved": None, "on_time_pass": None}

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        rows = list(pool.map(safely, jobs))
    write_json(out / "report.json", {"planned": len(jobs), "scored": sum(r["resolved"] is not None for r in rows),
               "on_time_passes": sum(r["on_time_pass"] is True for r in rows), "rows": rows})
    return int(any(r["resolved"] is None for r in rows))


if __name__ == "__main__":
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("output", "dataset", "checkout", "env-file", "verifier-python", "gold", "noop", "wiretap-root"):
        p.add_argument("--" + key, type=Path, required=True)
    for key in ("image", "instance", "base-url", "network", "stage"):
        p.add_argument("--" + key, required=True)
    p.add_argument("--timeout", type=int, default=2700)
    p.add_argument("--workers", type=int, default=2)
    p.add_argument("--repeats", type=int, default=1)
    p.add_argument("--reasoning-effort", choices=("low", "high", "ultra"), default="high")
    args = p.parse_args()
    if args.repeats < 1 or args.timeout < 1 or args.workers < 1:
        p.error("positive repeat, timeout and worker counts required")
    args.output.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (args.output / "runner.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        raise SystemExit(run(args))
