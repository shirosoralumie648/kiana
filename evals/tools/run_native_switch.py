#!/usr/bin/env python3
"""Paired serial and A→B→A trials with checkpoint-controlled fixture inputs."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import time

from native_work import DockerTrial, NativeProtocolError
from harbor_snapshot import task_sha256
from switch_report import write_switch_report

SUITE = Path(__file__).resolve().parents[1] / "suites/work-switch/export-import"
ORDERS = {"serial": ("a-start", "final", "b-done"), "switch": ("a-start", "b-done", "final")}
SENSITIVITY_SUITE = "work-switch-sensitivity-continue-v1"


def write_receipt(path, receipt):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n")
    tmp.replace(path)


def safe_path(root, relative, *, allow_missing=False):
    parts = relative.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError(f"expected plain relative event path, got {relative!r}")
    path = root
    for index, part in enumerate(parts):
        path = path / part
        try:
            mode = path.lstat().st_mode
        except FileNotFoundError:
            if allow_missing and index == len(parts) - 1:
                return path
            raise
        if not (stat.S_ISREG(mode) if index == len(parts)-1 else stat.S_ISDIR(mode)):
            raise ValueError(f"unexpected file type in event path: {relative}")
    return path


def freeze_updates(suite, task):
    return {
        phase["id"]: [(item["destination"], safe_path(suite, item["source"]).read_bytes())
                      for item in phase.get("updates", [])]
        for phase in task["phases"]
    }


def apply_updates(workspace, updates):
    # Called after the preceding actor container has exited. No candidate process
    # shares this trial's workspace at update time.
    evidence = []
    for name, content in updates:
        dest = safe_path(workspace, name, allow_missing=True)
        with tempfile.NamedTemporaryFile(dir=dest.parent, delete=False) as stream:
            temporary = Path(stream.name)
            try:
                stream.write(content)
                stream.flush()
                os.replace(temporary, dest)
            finally:
                temporary.unlink(missing_ok=True)
        evidence.append({"path": name, "sha256": hashlib.sha256(content).hexdigest()})
    return evidence


def run_condition(trial, task, condition, receipt_path, tag, *, suite=SUITE, updates=None,
                  checkpoint_policy="strict"):
    if checkpoint_policy not in ("strict", "continue"):
        raise ValueError("unknown checkpoint policy")
    continued = checkpoint_policy == "continue"
    product = trial.client.product
    phases = {phase["id"]: phase for phase in task["phases"]}
    receipt = {"task": task["id"], "product": product, "model": trial.client.model, "condition": condition,
               "wiretap_tag": tag, "image": trial.image, "started_at": time.time(), "status": "running",
               "interaction": "kiana-work-focus" if product == "kiana" else "native-per-task-session",
               "timeout_seconds": trial.timeout, "turns": [], "events": [], "reward": None}
    if continued:
        receipt.update(checkpoint_policy=checkpoint_policy, delivery_attempts=[])
    trial.deadline = time.monotonic() + trial.timeout
    write_receipt(receipt_path, receipt)
    try:
        for phase_name in ORDERS[condition]:
            phase = phases[phase_name]
            injected = apply_updates(trial.work, (updates or {}).get(phase_name, []))
            if injected:
                receipt["events"].append({"stage": phase_name, "updates": injected})
                write_receipt(receipt_path, receipt)
            if continued:
                delivery = {"event": phase_name, "work": phase["work"], "state": "attempted",
                            "attempted_at": time.time(),
                            "prompt_sha256": hashlib.sha256(phase["prompt"].encode("utf-8")).hexdigest()}
                receipt["delivery_attempts"].append(delivery)
                write_receipt(receipt_path, receipt)
            if product == "kiana":
                turn = trial.client.turn(phase["prompt"], work=phase["work"])
            else:
                turn = trial.client.turn(phase["prompt"], channel=phase["work"])
            row = {"event": phase_name, "work": phase["work"], **turn}
            receipt["turns"].append(row)
            if continued:
                delivery.update(state="acknowledged", acknowledged_at=time.time())
                write_receipt(receipt_path, receipt)
            checkpoint = "a-done" if phase_name == "final" else phase_name
            try:
                row["checkpoint"] = trial.grade(suite, checkpoint)
            except (OSError, ValueError, RuntimeError) as error:
                if not continued:
                    raise
                row["checkpoint_error"] = {"phase": checkpoint, "type": type(error).__name__, "error": str(error)}
            if not continued and not row["checkpoint"]["passed"]:
                receipt.update(status="checkpoint_failed", reward=0)
                break
            write_receipt(receipt_path, receipt)
        else:
            final = trial.grade(suite, "final")
            receipt.update(status="completed", final=final, reward=int(final["passed"]))
    except subprocess.TimeoutExpired:
        receipt.update(status="agent_timeout", error="container command timed out")
    except NativeProtocolError as error:
        receipt.update(status="client_error", error=str(error))
    except (OSError, ValueError, RuntimeError) as error:
        receipt.update(status="infra_error", error=str(error))
    receipt["finished_at"] = time.time()
    write_receipt(receipt_path, receipt)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, default=SUITE)
    parser.add_argument("--suite-label", default="work-switch-calibration")
    parser.add_argument("--checkpoint-policy", choices=("strict", "continue"), default="strict")
    parser.add_argument("--output", type=Path, required=True, help="fresh private run directory")
    parser.add_argument("--base-url", required=True, help="container gateway origin, without /v1 or /trial")
    parser.add_argument("--image", default="kiana-eval-native:20261201")
    parser.add_argument("--network", default="bridge")
    parser.add_argument("--model", default="workbuddy/deepseek-v4.1-flash")
    parser.add_argument("--reasoning-effort", default="low")
    parser.add_argument("--product", action="append", choices=("kiana", "codex", "claude-code"))
    parser.add_argument("--condition", action="append", choices=ORDERS)
    parser.add_argument("--env-file", type=Path)
    parser.add_argument("--wiretap-root", type=Path, help="optional root of usage records for the paired report")
    parser.add_argument("--concurrency", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=600)
    args = parser.parse_args()
    if (args.checkpoint_policy == "continue") != (args.suite_label == SENSITIVITY_SUITE):
        parser.error(f"the continue policy requires the separate suite label {SENSITIVITY_SUITE}")
    if args.env_file:
        for line in args.env_file.read_text().splitlines():
            key, sep, value = line.partition("=")
            if sep and key.strip() in ("OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN"):
                os.environ.setdefault(key.strip(), value.strip())
    suite = args.suite.resolve()
    task = json.loads((suite / "task.json").read_text())
    updates = freeze_updates(suite, task)
    matrix = [(p, c) for p in args.product or ("kiana", "claude-code", "codex")
              for c in args.condition or ORDERS]
    if len(set(matrix)) != len(matrix) or args.concurrency < 1 or args.timeout < 1:
        parser.error("requires unique product/condition pairs and positive limits")
    args.output.mkdir(parents=True, exist_ok=False, mode=0o700)
    image = subprocess.run(["docker", "image", "inspect", "-f", "{{.Id}}", args.image],
                           capture_output=True, text=True, check=True).stdout.strip()
    write_receipt(args.output / "plan.json", {"task": task["id"], "suite": args.suite_label, "suite_sha256": task_sha256(suite),
                  "model": args.model, "reasoning_effort": args.reasoning_effort, "image": image,
                  "timeout_seconds": args.timeout, "network": args.network,
                  **({"checkpoint_policy": "continue"} if args.checkpoint_policy == "continue" else {}),
                  "trials": [{"product": p, "condition": c} for p, c in matrix]})

    def run(pair):
        product, condition = pair
        tag = f"{args.output.name}__{product}__{condition}"
        if any(char not in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-" for char in tag):
            raise ValueError("run directory name must use letters, digits, dots, underscores or hyphens")
        path = args.output / product / condition
        trial = DockerTrial(suite / task["workspace"], path, product, args.model, image,
                            f"{args.base_url.rstrip('/')}/trial/{tag}", args.timeout, args.network,
                            reasoning_effort=args.reasoning_effort)
        result = run_condition(trial, task, condition, path / "receipt.json", tag, suite=suite, updates=updates,
                               checkpoint_policy=args.checkpoint_policy)
        print(product, condition, result["status"], result["reward"], flush=True)
        return result

    with ThreadPoolExecutor(max_workers=args.concurrency) as workers:
        results = list(workers.map(run, matrix))
    write_switch_report(args.output, task["id"], args.wiretap_root)
    return int(any(result["status"] not in ("completed", "checkpoint_failed") for result in results))


if __name__ == "__main__":
    raise SystemExit(main())
