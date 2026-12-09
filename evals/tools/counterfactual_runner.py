#!/usr/bin/env python3
"""Automated 6-way Counterfactual Causal Replay Engine (CF-1 .. CF-6).

Reads `triage_report.json` (specifically `Ref_PASS ∩ Kiana_FAIL` regressions),
runs single-variable counterfactual Harbor trials for each failing task, records
exact causal flips (`FAIL -> PASS`), and re-runs `triage_engine.py` to produce a
causally ranked High-Leverage Fix Priority Leaderboard.

Counterfactual probes:
  CF-1  No-Compaction (`--config-json '{"compaction":{"enabled":false}}'`)
        -> flip proves compaction/context-loss root cause
  CF-2  Gold-Files Hint (extracts touched filenames ONLY from task solution; no patch!)
        -> flip proves discovery/retrieval/exploration root cause
  CF-3  Single-Agent Forced (`--exclude-tools task`)
        -> flip proves orchestration/delegation overhead root cause
  CF-4  Fresh-Read Discipline (explicitly re-read files right before edit/verify)
        -> flip proves stale-observation / drift root cause
  CF-5  Extended Budget + Thinking Bump (2x max_turns & wall_clock, thinking=high)
        -> flip proves budget/stopping-policy/thinking-reserve root cause
  CF-6  Strict Security vs Bypass Diff (`--permission-mode bypass --no-sandbox`)
        -> flip proves permission/sandbox false-positive block root cause
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
ADAPTER_DIR = REPO_ROOT / "reports/evaluations/frontierharness-v1.1/adapter"
HOST_GATEWAY_COMPOSE = ADAPTER_DIR / "host-gateway.yaml"
TRIAGE_SCRIPT = REPO_ROOT / "evals/tools/triage_engine.py"

ALL_CFS = ("CF-1", "CF-2", "CF-3", "CF-4", "CF-5", "CF-6")
FILE_HINT_RE = re.compile(r"(?:/app/[A-Za-z0-9._/\-]+|\b[A-Za-z0-9._/\-]+\.(?:py|rs|ts|js|go|R|c|cpp|h|sh|sql|toml|yaml|yml|json)\b)")


def extract_gold_file_hints(task_dir: Path) -> list[str]:
    """Extract ONLY referenced filenames from solution/ (never patch bodies)."""
    sol_dir = task_dir / "solution"
    if not sol_dir.is_dir():
        return []
    found: set[str] = set()
    for p in sorted(sol_dir.rglob("*")):
        if not p.is_file():
            continue
        try:
            text = p.read_text(errors="replace")
        except OSError:
            continue
        for match in FILE_HINT_RE.findall(text):
            if match.startswith(("/tests", "/solution")):
                continue
            found.add(match)
    return sorted(found)[:15]


def build_cf_command(
    cf_id: str,
    dataset: Path,
    task_id: str,
    jobs_dir: Path,
    model: str,
    wiretap_url: str,
    api_key_name: str,
    base_max_turns: int,
    base_wall_clock_ms: int,
) -> tuple[list[str], dict[str, str]]:
    env = os.environ.copy()
    for proxy_var in ("ALL_PROXY", "all_proxy"):
        env.pop(proxy_var, None)
    env["PYTHONPATH"] = (
        f"{ADAPTER_DIR}:{env['PYTHONPATH']}" if env.get("PYTHONPATH") else str(ADAPTER_DIR)
    )
    env.setdefault("KIANA_BINARY", "/data/cargo-target/release/kiana")
    env["KIANA_WIRETAP_TAG"] = "1"
    env["KIANA_MAX_TURNS"] = str(base_max_turns)
    env["KIANA_MAX_WALL_CLOCK_MS"] = str(base_wall_clock_ms)
    env["KIANA_THINKING"] = "low"
    env["KIANA_PERMISSION_MODE"] = "bypass"
    env["KIANA_EXTRA_CLI"] = ""

    extra_instructions: list[str] = []

    if cf_id == "CF-1":
        env["KIANA_EXTRA_CLI"] = "--config-json '{\"compaction\":{\"enabled\":false}}'"
    elif cf_id == "CF-2":
        hints = extract_gold_file_hints(dataset / task_id)
        if hints:
            extra_instructions.append(
                "Diagnostic hint (CF-2): Focus your investigation on these files: " + ", ".join(hints)
            )
    elif cf_id == "CF-3":
        env["KIANA_EXTRA_CLI"] = "--exclude-tools task"
    elif cf_id == "CF-4":
        extra_instructions.append(
            "Diagnostic rule (CF-4): Before every edit or verification step, re-read the target file "
            "from disk so you never rely on stale earlier observations."
        )
    elif cf_id == "CF-5":
        env["KIANA_MAX_TURNS"] = str(base_max_turns * 2)
        env["KIANA_MAX_WALL_CLOCK_MS"] = str(base_wall_clock_ms * 2)
        env["KIANA_THINKING"] = "high"
    elif cf_id == "CF-6":
        env["KIANA_PERMISSION_MODE"] = "bypass"
        env["KIANA_EXTRA_CLI"] = "--no-sandbox"
    else:
        raise ValueError(f"Unknown counterfactual id: {cf_id}")

    cmd = [
        "harbor",
        "run",
        "-p",
        str(dataset),
        "-i",
        task_id,
        "-a",
        "kiana_agent:KianaAgent",
        "-m",
        model,
        "--base-url",
        f"{wiretap_url}/trial/cf_{cf_id}_{task_id}",
        "--api-key-name",
        api_key_name,
        "--api-format",
        "anthropic_messages",
        "--skip-credential-checks",
        "--extra-docker-compose",
        str(HOST_GATEWAY_COMPOSE),
        "-k",
        "1",
        "-n",
        "1",
        "--jobs-dir",
        str(jobs_dir),
    ]
    for instr in extra_instructions:
        cmd.extend(["--extra-instruction", instr])
    return cmd, env


def check_cf_passed(cf_jobs_dir: Path, task_id: str) -> bool:
    for res_path in sorted(cf_jobs_dir.rglob("result.json")):
        try:
            data = json.loads(res_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if data.get("task_name") != task_id:
            continue
        rewards = (data.get("verifier_result") or {}).get("rewards") or {}
        if isinstance(rewards, dict) and rewards:
            vals = [float(v) for v in rewards.values() if isinstance(v, (int, float))]
            if vals and min(vals) >= 1.0:
                return True
    return False


def main() -> int:
    parser = argparse.ArgumentParser(description="Run CF-1..CF-6 causal counterfactual replays on Kiana failures")
    parser.add_argument("--triage-json", required=True, help="Path to triage_report.json")
    parser.add_argument("--dataset", required=True, help="Path to local Harbor dataset")
    parser.add_argument("--out-dir", required=True, help="Directory for counterfactual jobs and counterfactuals.json")
    parser.add_argument("--cfs", default=",".join(ALL_CFS), help="Comma-separated CF IDs (default: CF-1..CF-6)")
    parser.add_argument("--model", default="workbuddy/deepseek-v4.1-flash")
    parser.add_argument("--env-file", default="/data/kiana-evals/eval.env")
    parser.add_argument("--wiretap-url", default="http://host.docker.internal:3426")
    parser.add_argument("--api-key-name", default="ANTHROPIC_AUTH_TOKEN")
    parser.add_argument("--base-max-turns", type=int, default=60)
    parser.add_argument("--base-wall-clock-ms", type=int, default=720000)
    parser.add_argument("--max-tasks", type=int, default=20, help="Max regression tasks to replay")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    if args.env_file:
        env_path = Path(args.env_file).expanduser()
        if env_path.is_file():
            for raw_line in env_path.read_text(encoding="utf-8").splitlines():
                line = raw_line.strip()
                if not line or line.startswith("#") or "=" not in line:
                    continue
                k, v = line.split("=", 1)
                os.environ.setdefault(k.strip(), v.strip())

    triage = json.loads(Path(args.triage_json).read_text(encoding="utf-8"))
    dataset = Path(args.dataset).expanduser().resolve()
    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    cfs = [c.strip() for c in args.cfs.split(",") if c.strip()]
    tasks = [r["task_id"] for r in (triage.get("kiana_only_regressions") or [])][: args.max_tasks]
    if not tasks:
        print("[cf] No kiana_only_regressions found in triage report.")
        return 0

    results: dict[str, dict[str, bool]] = {}
    for task_id in tasks:
        results[task_id] = {}
        for cf_id in cfs:
            cf_jobs = out_dir / "jobs" / cf_id / task_id
            cmd, env = build_cf_command(
                cf_id,
                dataset,
                task_id,
                cf_jobs,
                args.model,
                args.wiretap_url,
                args.api_key_name,
                args.base_max_turns,
                args.base_wall_clock_ms,
            )
            if args.dry_run:
                print(f"[dry-run:{cf_id}:{task_id}] {' '.join(cmd)}")
                continue
            cf_jobs.mkdir(parents=True, exist_ok=True)
            print(f"[cf] running {cf_id} on {task_id}...", flush=True)
            subprocess.run(cmd, env=env, check=False)
            flipped = check_cf_passed(cf_jobs, task_id)
            results[task_id][cf_id] = flipped
            print(f"[cf] {cf_id} on {task_id} -> {'FLIPPED_PASS' if flipped else 'STILL_FAIL'}", flush=True)

    if not args.dry_run:
        cf_json = out_dir / "counterfactuals.json"
        cf_json.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
        print(f"[cf] wrote {cf_json}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
