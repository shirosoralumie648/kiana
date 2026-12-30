#!/usr/bin/env python3
"""Differential Harbor benchmark runner for Kiana vs Claude Code vs Codex.

Features:
  - Starts local `wiretap_proxy.py` automatically (replaces manual `socat`,
    satisfies loopback-only gateway auth, captures raw HTTP wiretap traces).
  - Runs Kiana, Claude Code, and Codex against the exact same Harbor dataset,
    model, k-attempts, and Docker images.
  - Checks available disk space before each batch.
  - Stores all jobs, wiretap traces, and triage reports under `/data/kiana-evals`.
  - Automatically runs wiretap analysis and `triage_engine.py` at completion.

Usage example (10-task smoke across Kiana + Claude Code + Codex):
  python3 evals/tools/run_differential_harbor.py \
    --dataset ~/.cache/harbor-eval/frontier-harness-eval-v1.1.0 \
    --run-id fh-smoke-10 \
    --agents kiana,claude-code,codex \
    --model workbuddy/deepseek-v4.1-flash \
    --limit 10 \
    --k 1 \
    --concurrency 2
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import time
import tomllib
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if __package__:
    from .eval_manifest import generate_plan, reconcile
    from .harbor_receipts import receipt_for, write_json
    from .harbor_snapshot import snapshot_inputs
else:
    from eval_manifest import generate_plan, reconcile
    from harbor_receipts import receipt_for, write_json
    from harbor_snapshot import snapshot_inputs

REPO_ROOT = Path(__file__).resolve().parents[2]
ADAPTER_DIR = REPO_ROOT / "evals/adapters/harbor"
HOST_GATEWAY_COMPOSE = ADAPTER_DIR / "host-gateway.yaml"
WIRETAP_SCRIPT = REPO_ROOT / "evals/tools/wiretap_proxy.py"
TRIAGE_SCRIPT = REPO_ROOT / "evals/tools/triage_engine.py"


def free_gib(path: Path) -> float:
    usage = shutil.disk_usage(path)
    return usage.free / (1024 ** 3)


def check_disk_guard(min_root_gib: float, min_data_gib: float, data_root: Path) -> None:
    root_free = free_gib(Path("/"))
    data_free = free_gib(data_root)
    print(f"[disk] / free={root_free:.1f} GiB | {data_root} free={data_free:.1f} GiB", flush=True)
    if root_free < min_root_gib:
        raise RuntimeError(
            f"Root filesystem free space ({root_free:.1f} GiB) below redline ({min_root_gib} GiB). "
            "Free disk space before continuing."
        )
    if data_free < min_data_gib:
        raise RuntimeError(
            f"Data filesystem free space ({data_free:.1f} GiB) below redline ({min_data_gib} GiB)."
        )


def wait_wiretap_ready(url: str, process: subprocess.Popen, timeout_sec: float = 10.0) -> None:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    deadline = time.monotonic() + timeout_sec
    last_err: Exception | None = None
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"Wiretap process exited before becoming ready at {url}")
        try:
            with opener.open(f"{url}/_wiretap/health", timeout=2) as resp:
                if resp.status == 200 and json.load(resp).get("pid") == process.pid:
                    return
                last_err = RuntimeError("port belongs to a different wiretap process")
                time.sleep(0.2)
        except Exception as exc:
            last_err = exc
            time.sleep(0.2)
    raise RuntimeError(f"Wiretap proxy did not become healthy at {url}: {last_err}")


def discover_task_names(dataset: Path, limit: int | None, tasks_arg: list[str]) -> list[str]:
    if tasks_arg:
        return tasks_arg
    names = sorted(
        p.name for p in dataset.iterdir() if p.is_dir() and (p / "task.toml").is_file()
    )
    if limit is not None:
        names = names[:limit]
    return names


def read_task_timeout(dataset: Path, task: str) -> int | float | None:
    """读取任务自带的 [agent] timeout_sec，task 档据此计算总时间上限。"""
    path = dataset / task / "task.toml"
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return None
    agent = data.get("agent")
    if not isinstance(agent, dict):
        return None
    value = agent.get("timeout_sec")
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    numeric = float(value)
    if not math.isfinite(numeric) or numeric <= 0:
        return None
    return int(numeric) if numeric.is_integer() else numeric


def read_task_mcp_servers(dataset: Path, task: str) -> list[dict[str, object]]:
    """读取任务自带的 MCP 服务器名单（只记名称和传输方式，不落 URL/凭据）。"""
    path = dataset / task / "task.toml"
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []
    merged: dict[str, dict[str, object]] = {}
    for section_name in ("environment", "agent"):
        section = data.get(section_name)
        if not isinstance(section, dict):
            continue
        servers = section.get("mcp_servers")
        if not isinstance(servers, list):
            continue
        for entry in servers:
            if not isinstance(entry, dict):
                continue
            name = entry.get("name")
            if not isinstance(name, str) or not name:
                continue
            transport = entry.get("transport")
            if isinstance(transport, str):
                transport = transport.strip().lower()
                if transport == "http":
                    transport = "streamable-http"
            elif isinstance(entry.get("command"), str) and entry.get("command"):
                transport = "stdio"
            else:
                # Harbor 的 MCPServerConfig 缺省 transport 是 legacy sse。
                transport = "sse"
            merged[name] = {"name": name, "transport": transport}
    return list(merged.values())


def _format_timeout(value: int | float) -> str:
    numeric = float(value)
    return str(int(numeric)) if numeric.is_integer() else format(numeric, "g")


def build_harbor_cmd(
    agent: str,
    dataset: Path,
    task_names: list[str],
    jobs_dir: Path,
    model: str,
    wiretap_container_url: str,
    k: int,
    concurrency: int,
    api_key_name: str,
    codex_api_key_name: str,
    codex_api_format: str,
    timeout_multiplier: float,
    reasoning_effort: str,
    max_turns: int,
    trial_id: str | None = None,
    eval_tier: str = "short",
    task_timeout_sec: int | float | None = None,
    max_cost_usd: float | None = None,
    wiretap_dir: Path | None = None,
    mcp_only_tools: bool = False,
) -> tuple[list[str], dict[str, str]]:
    env = os.environ.copy()
    for proxy_var in ("ALL_PROXY", "all_proxy"):
        env.pop(proxy_var, None)

    cmd = [
        "harbor",
        "run",
        "-p",
        str(dataset),
        "-m",
        model,
        "--skip-credential-checks",
        "--max-retries", "0",
        "--extra-docker-compose",
        str(HOST_GATEWAY_COMPOSE),
        "-k",
        str(k),
        "-n",
        str(concurrency),
        "--agent-timeout-multiplier",
        str(timeout_multiplier),
        "--jobs-dir",
        str(jobs_dir),
    ]
    for t in task_names:
        cmd.extend(["-i", t])

    tag = f"{agent}__{trial_id}" if trial_id else agent
    trial_url = f"{wiretap_container_url.rstrip('/')}/trial/{tag}"
    if agent == "kiana":
        env["PYTHONPATH"] = (
            f"{ADAPTER_DIR}:{env['PYTHONPATH']}" if env.get("PYTHONPATH") else str(ADAPTER_DIR)
        )
        env.setdefault("KIANA_BINARY", "/data/cargo-target/release/kiana")
        env.setdefault("KIANA_WIRETAP_TAG", "1")
        env["KIANA_THINKING"] = "off" if reasoning_effort == "none" else reasoning_effort
        env["KIANA_TIER"] = eval_tier
        if eval_tier == "task":
            if task_timeout_sec is None:
                raise ValueError(
                    f"task tier requires task.toml [agent] timeout_sec for {agent} "
                    f"on {task_names}"
                )
            env.pop("KIANA_MAX_TURNS", None)
            env["KIANA_TASK_TIMEOUT_SEC"] = _format_timeout(task_timeout_sec)
        else:
            env["KIANA_MAX_TURNS"] = str(max_turns)
            env.pop("KIANA_TASK_TIMEOUT_SEC", None)
        if max_cost_usd is not None:
            env["KIANA_MAX_COST_USD"] = str(max_cost_usd)
        if wiretap_dir is not None:
            env["KIANA_WIRETAP_DIR"] = str(wiretap_dir)
        if mcp_only_tools:
            env["KIANA_MCP_ONLY_TOOLS"] = "1"
        else:
            env.pop("KIANA_MCP_ONLY_TOOLS", None)
        cmd.extend(
            [
                "-a",
                "kiana_agent:KianaAgent",
                "--base-url",
                trial_url if trial_id else wiretap_container_url,
                "--api-key-name",
                api_key_name,
                "--api-format",
                "anthropic_messages",
            ]
        )
    elif agent == "claude-code":
        cmd.extend(
            [
                "-a",
                "claude-code",
                "--base-url",
                trial_url,
                "--api-key-name",
                api_key_name,
                "--api-format",
                "anthropic_messages",
                "--ak",
                "disable_web_search=true",
                "--ak",
                f"max_turns={max_turns}",
            ]
        )
        if reasoning_effort != "none":
            cmd.extend(["--ak", f"reasoning_effort={reasoning_effort}"])
    elif agent == "codex":
        cmd.extend(
            [
                "-a",
                "codex",
                "--base-url",
                f"{trial_url}/v1",
                "--api-key-name",
                codex_api_key_name,
                "--api-format",
                codex_api_format,
                "--ak",
                "disable_web_search=true",
                "--ak",
                f"reasoning_effort={reasoning_effort}",
            ]
        )
    else:
        raise ValueError(f"Unsupported agent: {agent} (expected kiana, claude-code, or codex)")
    return cmd, env


def main() -> int:
    parser = argparse.ArgumentParser(description="Differential Harbor runner (Kiana / Claude Code / Codex)")
    parser.add_argument("--dataset", required=True, help="Path to local Harbor dataset directory")
    parser.add_argument("--run-id", required=True, help="Run identifier under --data-root")
    parser.add_argument("--data-root", default="/data/kiana-evals", help="Persistent data root")
    parser.add_argument("--agents", default="kiana,claude-code,codex", help="Comma-separated agent list")
    parser.add_argument("--model", default="workbuddy/deepseek-v4.1-flash", help="Shared model ID across all agents")
    parser.add_argument("--env-file", default="/data/kiana-evals/eval.env", help="Optional .env file with API keys")
    parser.add_argument("--upstream-gateway", default="http://127.0.0.1:3425", help="Host upstream gateway URL")
    parser.add_argument("--wiretap-bind", default="172.17.0.1:3426", help="Wiretap bind host:port for Docker")
    parser.add_argument("--wiretap-container-url", default="http://host.docker.internal:3426")
    parser.add_argument("--api-key-name", default="ANTHROPIC_AUTH_TOKEN")
    parser.add_argument("--codex-api-key-name", default="OPENAI_API_KEY")
    parser.add_argument("--codex-api-format", default="openai_responses")
    parser.add_argument("--k", type=int, default=3, help="Trials per task (pass^k)")
    parser.add_argument("--concurrency", type=int, default=2, help="Harbor concurrent trials")
    parser.add_argument("--batch-size", type=int, default=4, help="Tasks per Harbor batch")
    parser.add_argument("--timeout-multiplier", type=float, default=1.5)
    parser.add_argument("--reasoning-effort", default="low", help="Model-supported reasoning level, or ultra for its highest configured level")
    parser.add_argument("--max-turns", type=int, default=60, help="Shared max turns budget for short tier")
    parser.add_argument(
        "--eval-tier",
        choices=("short", "task"),
        default="short",
        help="Kiana evaluation tier: short keeps fixed budgets; task uses the task's own timeout",
    )
    parser.add_argument(
        "--max-cost-usd",
        type=float,
        default=None,
        help="Optional Kiana cost budget in USD (--max-cost-usd); stop cleanly when reached",
    )
    parser.add_argument(
        "--mcp-only-tools",
        action="store_true",
        help="Kiana 带 MCP 时只保留 MCP 工具，关掉内建读写文件和 bash",
    )
    parser.add_argument("--limit", type=int, default=None, help="Optional max number of tasks")
    parser.add_argument("--task", action="append", default=[], help="Explicit task name (repeatable)")
    parser.add_argument("--prune-images-each-batch", action="store_true", help="Deprecated compatibility flag (no effect)")
    parser.add_argument("--min-root-gib", type=float, default=10.0)
    parser.add_argument("--min-data-gib", type=float, default=15.0)
    parser.add_argument("--dry-run", action="store_true", help="Print planned commands without executing Harbor")
    args = parser.parse_args()
    if args.prune_images_each_batch:
        print("[runner] --prune-images-each-batch is deprecated and has no effect.", file=sys.stderr)

    # Load eval.env into process environment without echoing secrets
    if args.env_file:
        env_path = Path(args.env_file).expanduser()
        if env_path.is_file():
            for raw_line in env_path.read_text(encoding="utf-8").splitlines():
                line = raw_line.strip()
                if not line or line.startswith("#") or "=" not in line:
                    continue
                k, v = line.split("=", 1)
                os.environ.setdefault(k.strip(), v.strip())

    dataset = Path(args.dataset).expanduser().resolve()
    data_root = Path(args.data_root).resolve()
    run_root = data_root / "runs" / args.run_id
    if args.run_id in (".", "..") or Path(args.run_id).name != args.run_id:
        parser.error("--run-id must be one directory name")
    if min(args.batch_size, args.concurrency, args.k) < 1:
        parser.error("--batch-size, --concurrency and --k must be positive")
    run_root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (run_root / ".lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error(f"run already active at {run_root}")
        return run_locked(args, parser, dataset, data_root, run_root, lock.fileno())


def run_locked(args, parser, dataset: Path, data_root: Path, run_root: Path, lock_fd: int) -> int:
    jobs_root = run_root / "jobs"
    wiretap_root = run_root / "wiretap"
    triage_root = run_root / "triage"
    for d in (jobs_root, wiretap_root, triage_root):
        d.mkdir(parents=True, exist_ok=True)

    agents = [a.strip() for a in args.agents.split(",") if a.strip()]
    if any(agent not in ("kiana", "codex", "claude-code") for agent in agents):
        parser.error("--agents accepts kiana, codex and claude-code")
    profile_bytes = (ADAPTER_DIR / "gateway_models.json").read_bytes()
    profiles = json.loads(profile_bytes)
    if args.model not in profiles:
        parser.error(f"unknown gateway model {args.model!r}; supported: {', '.join(profiles)}")
    profile = profiles[args.model]
    effective_effort = profile["ultraEffort"] if args.reasoning_effort == "ultra" else args.reasoning_effort
    if effective_effort not in profile["reasoningLevels"]:
        parser.error(f"unsupported reasoning effort {args.reasoning_effort!r} for {args.model}")
    if effective_effort == "none" and "claude-code" in agents:
        parser.error("the Harbor Claude Code adapter cannot set --effort none")
    if args.max_cost_usd is not None and (
        not math.isfinite(args.max_cost_usd) or args.max_cost_usd <= 0
    ):
        parser.error("--max-cost-usd must be a finite positive number")
    tasks = discover_task_names(dataset, args.limit, args.task)
    if not tasks:
        raise RuntimeError(f"No Harbor tasks discovered under {dataset}")
    task_timeouts = {task: read_task_timeout(dataset, task) for task in tasks}
    task_mcp_servers = {task: read_task_mcp_servers(dataset, task) for task in tasks}
    if args.eval_tier == "task" and "kiana" in agents:
        missing_timeouts = [task for task in tasks if task_timeouts[task] is None]
        if missing_timeouts:
            parser.error(
                "--eval-tier task requires [agent] timeout_sec in task.toml for: "
                + ", ".join(missing_timeouts)
            )

    trial_plan = generate_plan({
        "run_id": args.run_id,
        "products": agents,
        "suites": [{
            "suite": dataset.name, "tasks": tasks, "conditions": ["standard"], "repeats": args.k,
        }],
    })
    for trial in trial_plan["trials"]:
        trial["eval_tier"] = args.eval_tier
    plan_path = run_root / "trial_plan.json"
    # Reusing a preview ID for the real run is fine if its trial matrix matches.
    if plan_path.exists():
        if json.loads(plan_path.read_text(encoding="utf-8")) != trial_plan:
            parser.error(f"trial matrix differs from {plan_path}; use a new --run-id")
    else:
        write_json(plan_path, trial_plan)

    manifest = {
        "run_id": args.run_id,
        "dataset": str(dataset),
        "agents": agents,
        "model": args.model,
        "k": args.k,
        "concurrency": args.concurrency,
        "batch_size": args.batch_size,
        "trial_plan": plan_path.name,
        "task_count": len(tasks),
        "tasks": tasks,
        "protocol_version": 3,
        "gateway_models_sha256": hashlib.sha256(profile_bytes).hexdigest(),
        "reasoning_effort_requested": args.reasoning_effort,
        "reasoning_effort_effective": effective_effort,
        "reasoning_effort": effective_effort,
        "eval_tier": args.eval_tier,
        "max_cost_usd": args.max_cost_usd,
        "task_timeouts": task_timeouts,
        "task_mcp_servers": task_mcp_servers,
        "mcp_exposure": "direct",
        "mcp_only_tools": bool(args.mcp_only_tools),
        "max_turns": args.max_turns,
        "timeout_multiplier": args.timeout_multiplier,
        "codex_api_format": args.codex_api_format,
        "upstream_gateway": args.upstream_gateway,
        "kiana_binary": os.environ.get("KIANA_BINARY", "/data/cargo-target/release/kiana"),
    }
    manifest["snapshot"] = snapshot_inputs(dataset, tasks, ADAPTER_DIR,
                                          Path(manifest["kiana_binary"]) if "kiana" in agents else None)
    manifest_file = run_root / "run_manifest.json"
    if manifest_file.exists():
        previous = json.loads(manifest_file.read_text(encoding="utf-8"))
        previous.pop("started_at", None)
        if previous != manifest:
            parser.error("run configuration changed; use a new --run-id")
    else:
        write_json(manifest_file, {**manifest, "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())})

    trials = trial_plan["trials"]

    def job_directory(trial):
        return jobs_root / trial["product"] / trial["trial_id"]

    def command(trial):
        return build_harbor_cmd(
            trial["product"], dataset, [trial["task"]], job_directory(trial), args.model,
            args.wiretap_container_url, 1, 1, args.api_key_name, args.codex_api_key_name,
            args.codex_api_format, args.timeout_multiplier, effective_effort, args.max_turns,
            trial["trial_id"],
            eval_tier=args.eval_tier,
            task_timeout_sec=task_timeouts.get(trial["task"]),
            max_cost_usd=args.max_cost_usd,
            wiretap_dir=wiretap_root,
            mcp_only_tools=args.mcp_only_tools,
        )

    def report():
        records = []
        for trial in trials:
            job_dir = job_directory(trial)
            if not job_dir.exists():
                records.append(
                    dict(
                        trial_id=trial["trial_id"],
                        attempt=1,
                        status="not_started",
                        eval_tier=args.eval_tier,
                    )
                )
                continue
            receipt = receipt_for(trial, job_dir, dataset)
            if receipt is not None:
                receipt.setdefault("eval_tier", args.eval_tier)
                records.append(receipt)
        payload = reconcile(trial_plan, records)
        for row in payload["trials"]:
            if row["first_outcome"] == "unobserved":
                row["dispatch_evidence"] = str(job_directory(row))
        attempts = run_root / "attempts.jsonl"
        temporary = attempts.with_suffix(".tmp")
        temporary.write_text("".join(json.dumps(row) + "\n" for row in records), encoding="utf-8")
        temporary.replace(attempts)
        write_json(triage_root / "execution_report.json", payload)
        return records

    def launch(trial):
        job_dir = job_directory(trial)
        if job_dir.exists():
            return  # Every dispatch gets an exclusive directory before launching Harbor.
        cmd, env = command(trial)
        job_dir.mkdir(mode=0o700, parents=True, exist_ok=False)
        print(f"[runner] launching {trial['product']} {trial['task']} repeat {trial['repeat']}", flush=True)
        try:
            # An orphaned Harbor process retains the run lock until its job exits.
            subprocess.run(cmd, env=env, check=True, pass_fds=(lock_fd,))
        except subprocess.CalledProcessError as exc:
            write_json(job_dir / "harbor_exit.json", {"returncode": exc.returncode})
            raise
        except OSError as exc:
            write_json(job_dir / "harbor_exit.json", {"returncode": 1, "error": str(exc)})
            raise
        write_json(job_dir / "harbor_exit.json", {"returncode": 0})
        receipt = receipt_for(trial, job_dir, dataset)
        if receipt["status"] in ("infra_error", "unclassified_error") or (
            receipt["status"] == "completed" and receipt["reward"] is None
        ):
            raise RuntimeError(f"incomplete Harbor result under {job_dir}")

    if args.dry_run:
        for trial in trials:
            cmd, _ = command(trial)
            print(f"[dry-run:{trial['product']}] {' '.join(cmd)}")
        return 0

    report()  # Preserve the planned denominator even if a preflight step fails.
    check_disk_guard(args.min_root_gib, args.min_data_gib, data_root)

    # Launch transparent wiretap proxy
    wt_log = (run_root / "wiretap.log").open("ab")
    wt_proc = subprocess.Popen(
        [
            sys.executable,
            str(WIRETAP_SCRIPT),
            "serve",
            "--bind",
            args.wiretap_bind,
            "--upstream",
            args.upstream_gateway,
            "--out-dir",
            str(wiretap_root),
        ],
        stdout=wt_log,
        stderr=subprocess.STDOUT,
    )
    try:
        wait_wiretap_ready(f"http://{args.wiretap_bind}", wt_proc)
        print(f"[runner] wiretap ready on http://{args.wiretap_bind}", flush=True)

        # Compare every agent on the same batch before moving to the next one.
        for start in range(0, len(tasks), args.batch_size):
            batch = tasks[start : start + args.batch_size]
            batch_no = start // args.batch_size + 1
            print(f"\n=== Batch {batch_no}: {len(batch)} tasks ({batch[0]} .. {batch[-1]}) ===", flush=True)
            check_disk_guard(args.min_root_gib, args.min_data_gib, data_root)

            for agent in agents:
                pending = [trial for trial in trials if trial["task"] in batch and trial["product"] == agent
                           and not job_directory(trial).exists()]
                with ThreadPoolExecutor(max_workers=args.concurrency) as workers:
                    for offset in range(0, len(pending), args.concurrency):
                        # Dispatch at most one group before observing all errors.
                        list(workers.map(launch, pending[offset:offset + args.concurrency]))
                        report()

        # Flush any in-flight wiretap writes before analysis
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(f"http://{args.wiretap_bind}/_wiretap/flush", timeout=15) as resp:
            if resp.status != 200:
                raise RuntimeError("wiretap failed to flush captured requests")

        # Analyze every captured wiretap trial directory
        for tdir in sorted(wiretap_root.iterdir()):
            if tdir.is_dir() and any(tdir.glob("turn-*.meta.json")):
                subprocess.run(
                    [sys.executable, str(WIRETAP_SCRIPT), "analyze", "--trial-dir", str(tdir)],
                    stdout=subprocess.DEVNULL,
                    check=True,
                )

        # Run differential triage engine
        triage_cmd = [
            sys.executable,
            str(TRIAGE_SCRIPT),
            "--primary",
            "kiana" if "kiana" in agents else agents[0],
            "--k",
            str(args.k),
            "--wiretap-root",
            str(wiretap_root),
            "--out-dir",
            str(triage_root),
        ]
        for agent in agents:
            triage_cmd.extend(["--agent", f"{agent}={jobs_root / agent}"])
        subprocess.run(triage_cmd, check=True)
    except subprocess.CalledProcessError as exc:
        stage = Path(exc.cmd[1]).name if exc.cmd[0] == sys.executable else exc.cmd[0]
        print(f"[runner] {stage} exited {exc.returncode}. Partial artifacts under {run_root}", file=sys.stderr)
        return exc.returncode if exc.returncode > 0 else 128 - exc.returncode
    except (OSError, RuntimeError) as exc:
        print(f"[runner] {exc}. Partial artifacts under {run_root}", file=sys.stderr)
        return 1
    finally:
        wt_proc.terminate()
        try:
            wt_proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            wt_proc.kill()
            wt_proc.wait()
        wt_log.close()
        records = report()

    if len(records) != len(trials) or any(
        row["status"] in ("not_started", "infra_error", "unclassified_error") or row.get("harbor_exit") != 0
        or (row["status"] == "completed" and row["reward"] is None) for row in records
    ):
        print(f"[runner] unresolved trials. See {triage_root / 'execution_report.json'}", file=sys.stderr)
        return 1
    print(f"[runner] complete. Reports under {triage_root}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
