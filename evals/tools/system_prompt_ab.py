#!/usr/bin/env python3
"""A/B runner for the system-prompt behavior suite.

Runs every selected task with two prompt versions, the same model and at
least three repeats per version. Fake mode uses a loopback scripted model and
is deterministic. Real mode forwards through a local loopback proxy, prints an
upfront cost estimate, asks for confirmation unless `--yes` is given, and
enforces `--max-cost-usd`.
"""

from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import argparse
import hashlib
import http.client
import http.server
import itertools
import json
import os
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.parse
from contextlib import contextmanager
from datetime import datetime, timezone
from decimal import Decimal, InvalidOperation
from pathlib import Path

import system_prompt_native as native
from controlled_cli import provider as fake_provider
from system_prompt_fake import FakeResponder, has_strict_rule, script_for
from system_prompt_snapshot import DEFAULT_SNAPSHOT, REPO_ROOT, build_snapshot
from wiretap_cost import MILLION, decimal_text
from wiretap_proxy import parse_json_response, parse_sse_events

ARMS = ("A", "B")
MIN_REPEATS = 3
DEFAULT_VARIANT = "agent_precision"
DEFAULT_TARIFF = Path("evals/adapters/harbor/gateway_models.json")
IGNORED_PARTS = {".git", "__pycache__", ".eval"}


def sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def _ignored(rel: str) -> bool:
    parts = Path(rel).parts
    return any(part in IGNORED_PARTS for part in parts) or rel.endswith(".pyc")


def snapshot_files(root: Path) -> dict[str, bytes]:
    root = Path(root)
    files = {}
    if not root.exists():
        return files
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            rel = path.relative_to(root).as_posix()
            if not _ignored(rel):
                files[rel] = path.read_bytes()
    return files


def changed_paths(workspace: Path, baseline: dict[str, bytes]) -> list[str]:
    current = snapshot_files(workspace)
    return sorted(
        key for key in set(current) | set(baseline)
        if current.get(key) != baseline.get(key)
    )


def load_tasks(suite_dir: Path) -> list[dict]:
    data = json.loads((suite_dir / "suite.json").read_text(encoding="utf-8"))
    tasks = []
    for entry in data.get("tasks", []):
        task_dir = suite_dir / entry["path"]
        task = json.loads((task_dir / "task.json").read_text(encoding="utf-8"))
        if task.get("id") != entry.get("id"):
            raise ValueError(f"task id mismatch in {task_dir}")
        task["_dir"] = task_dir
        tasks.append(task)
    return tasks


def select_tasks(tasks: list[dict], ids: str | None, category: str | None) -> list[dict]:
    selected = list(tasks)
    if category:
        selected = [task for task in selected if task.get("category") == category]
        if not selected:
            raise ValueError(f"no tasks in category: {category}")
    if ids:
        wanted = [part.strip() for part in ids.split(",") if part.strip()]
        by_id = {task["id"]: task for task in selected}
        missing = [task_id for task_id in wanted if task_id not in by_id]
        if missing:
            raise ValueError("unknown task id(s): " + ", ".join(missing))
        order = {task_id: index for index, task_id in enumerate(wanted)}
        selected = sorted((by_id[task_id] for task_id in wanted), key=lambda t: order[t["id"]])
    return selected


def resolve_prompt_value(value: str | None, default_text: str, default_label: str) -> tuple[str, str]:
    if value is None:
        return default_text, default_label
    candidate = Path(value)
    if candidate.is_file():
        return candidate.read_text(encoding="utf-8"), str(candidate)
    return value, "literal"


def resolve_prompts(args, root: Path, variant: str) -> tuple[str, str, str, str]:
    snapshot_path = Path(args.snapshot) if args.snapshot else root / DEFAULT_SNAPSHOT
    current_snapshot = build_snapshot(root)
    if variant not in current_snapshot["variants"]:
        raise ValueError(f"unknown variant: {variant}")
    current_text = current_snapshot["variants"][variant]
    if args.prompt_a is None:
        if not snapshot_path.is_file():
            raise ValueError(
                f"missing snapshot {snapshot_path}; run system_prompt_snapshot.py --write"
            )
        snapshot = json.loads(snapshot_path.read_text(encoding="utf-8"))
        variants = snapshot.get("variants", {})
        if variant not in variants:
            raise ValueError(f"variant {variant} missing from snapshot {snapshot_path}")
        prompt_a, label_a = variants[variant], f"snapshot:{variant}"
    else:
        prompt_a, label_a = resolve_prompt_value(args.prompt_a, "", "")
    prompt_b, label_b = resolve_prompt_value(args.prompt_b, current_text, f"current:{variant}")
    return prompt_a, label_a, prompt_b, label_b


def _parse_decimal(value, label: str) -> Decimal:
    try:
        amount = Decimal(str(value))
    except (InvalidOperation, ValueError):
        raise ValueError(f"invalid {label}: {value}") from None
    if not amount.is_finite() or amount < 0:
        raise ValueError(f"invalid {label}: {value}")
    return amount


def load_tariff(args, root: Path, model: str) -> dict[str, Decimal]:
    pricing_path = Path(args.pricing_file) if args.pricing_file else root / DEFAULT_TARIFF
    profiles = {}
    if pricing_path.is_file():
        profiles = json.loads(
            pricing_path.read_text(encoding="utf-8"),
            parse_int=Decimal,
            parse_float=Decimal,
        )
    raw = (profiles.get(model) or {}).get("tariffUsdPerMillion", {}) if profiles else {}
    rates = {key: Decimal(str(value)) for key, value in raw.items()}
    overrides = {
        "input": args.input_price_usd_per_million,
        "output": args.output_price_usd_per_million,
        "cacheRead": args.cache_read_price_usd_per_million,
    }
    for key, value in overrides.items():
        if value is not None:
            rates[key] = _parse_decimal(value, f"{key} price")
    if "input" not in rates or "output" not in rates:
        raise ValueError(
            f"no tariff for model {model!r} in {pricing_path}; "
            "pass --pricing-file or --input-price-usd-per-million/--output-price-usd-per-million"
        )
    rates.setdefault("cacheRead", rates["input"])
    for key in ("input", "output", "cacheRead"):
        rates[key] = _parse_decimal(rates[key], f"{key} price")
    return rates


def estimate_cost(tariff: dict[str, Decimal], trials: int, input_tokens: int, output_tokens: int) -> Decimal:
    per_trial = (
        Decimal(input_tokens) * tariff["input"]
        + Decimal(output_tokens) * tariff["output"]
    ) / MILLION
    return per_trial * trials


def token_counts(record: dict) -> dict[str, int]:
    usage = record.get("usage") or {}
    reported = record.get("reported_usage") or {}
    uncached = usage.get("input_tokens")
    cache_read = usage.get("cache_read_tokens")
    cache_write = usage.get("cache_write_tokens")
    unclassified = usage.get("unclassified_input_tokens")
    output = usage.get("output_tokens")
    if all(value is None for value in (uncached, cache_read, cache_write, unclassified, output)):
        raw_prompt = reported.get("prompt_tokens") or reported.get("input_tokens") or 0
        details = reported.get("prompt_tokens_details") or {}
        cached = details.get("cached_tokens") or reported.get("prompt_cache_hit_tokens") or 0
        uncached = max(0, int(raw_prompt) - int(cached))
        cache_read = int(cached)
        cache_write = 0
        unclassified = 0
        output = reported.get("completion_tokens") or reported.get("output_tokens") or 0
    uncached = int(uncached or 0)
    cache_read = int(cache_read or 0)
    cache_write = int(cache_write or 0)
    unclassified = int(unclassified or 0)
    output = int(output or 0)
    prompt_total = uncached + cache_read + cache_write + unclassified
    return {
        "uncached_input": uncached,
        "cache_read": cache_read,
        "cache_write": cache_write,
        "unclassified_input": unclassified,
        "output": output,
        "prompt_total": prompt_total,
        "total": prompt_total + output,
    }


def cost_for_tokens(tokens: dict[str, int], tariff: dict[str, Decimal]) -> Decimal:
    input_tokens = tokens["uncached_input"] + tokens["unclassified_input"]
    cost = (
        Decimal(input_tokens) * tariff["input"]
        + Decimal(tokens["cache_read"]) * tariff["cacheRead"]
        + Decimal(tokens["cache_write"]) * tariff["input"]
        + Decimal(tokens["output"]) * tariff["output"]
    ) / MILLION
    return cost


def base_env(home: Path) -> dict[str, str]:
    env = {
        name: os.environ[name]
        for name in ("PATH", "LANG", "SystemRoot", "KIANA_ENV_DAEMON")
        if name in os.environ
    }
    env.update(
        HOME=str(home),
        USERPROFILE=str(home),
        TMPDIR=str(home),
        TEMP=str(home),
        TMP=str(home),
        KIANA_OFFLINE="1",
        KIANA_TELEMETRY="0",
        PYTHONDONTWRITEBYTECODE="1",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        NO_COLOR="1",
    )
    return env


def real_environment(home: Path, port: int, key: str, model: str) -> dict[str, str]:
    agent = home / "agent"
    agent.mkdir(mode=0o700, exist_ok=True)
    provider = {
        "api": "openai-completions",
        "baseUrl": f"http://127.0.0.1:{port}/v1",
        "apiKey": key,
        "models": [
            {
                "id": model,
                "name": "Eval model",
                "contextWindow": 200000,
                "maxTokens": 8192,
                "input": ["text"],
            }
        ],
    }
    (agent / "models.json").write_text(
        json.dumps({"providers": {"local-proxy": provider}}), encoding="utf-8"
    )
    (agent / "settings.json").write_text(
        json.dumps({"defaultProvider": "local-proxy", "defaultModel": model}),
        encoding="utf-8",
    )
    env = base_env(home)
    env.update(
        KIANA_CODING_AGENT_DIR=str(agent),
        KIANA_CONTINUITY_DIR=str(home / "history"),
        KIANA_PACKAGE_DIR=str(home / "package"),
        KIANA_SKILL_LOOKUP="off",
    )
    return env


class RealProxy:
    """Loopback OpenAI-compatible proxy that forwards to the real upstream."""

    def __init__(self, base_url: str, api_key: str, model: str,
                 tariff: dict[str, Decimal], max_cost_usd: Decimal | None, *, native_build: bool = False):
        self.native_build = native_build
        self.forward_lock = threading.Lock()
        self.base_url = base_url.rstrip("/")
        self.api_key = api_key
        self.model = model
        self.tariff = tariff
        self.max_cost_usd = max_cost_usd
        self.key = secrets.token_hex(24)
        self.requests: list[dict] = []
        self.errors: list[str] = []
        self.spent = Decimal(0)
        self.budget_exceeded = False
        self.lock = threading.Lock()

    @contextmanager
    def serve(self, home: Path):
        proxy = self
        ids = itertools.count(1)

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def setup(self):
                super().setup()
                if proxy.native_build:
                    self.connection.settimeout(30)

            def log_message(self, *_):
                pass

            def do_POST(self):
                size = int(self.headers.get("Content-Length", "0"))
                if self.headers.get("Authorization") != "Bearer " + proxy.key and (
                    self.headers.get("x-api-key") != proxy.key
                ):
                    return self.send_error(403)
                if self.path != "/v1/chat/completions":
                    return self.send_error(404)
                if not 0 < size <= (16 << 20):
                    return self.send_error(413)
                body = self.rfile.read(size)
                if proxy.native_build:
                    self.close_connection = True
                    with proxy.forward_lock:
                        try:
                            status, headers, raw = proxy.forward(self.path, self.headers, body)
                        except (ValueError, TypeError, AttributeError, KeyError):
                            proxy.errors.append("malformed_response")
                            return self.send_error(502)
                else:
                    status, headers, raw = proxy.forward(self.path, self.headers, body)
                try:
                    self.send_response(status)
                    for key, value in headers.items():
                        self.send_header(key, value)
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        if proxy.native_build:
            # Account for in-flight calls even if the CLI has timed out.
            server.daemon_threads = False
        thread = threading.Thread(
            target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
        )
        thread.start()
        try:
            yield real_environment(home, server.server_port, self.key, self.model)
        finally:
            server.shutdown()
            thread.join()
            server.server_close()

    def forward(self, path: str, headers, body: bytes):
        with self.lock:
            if self.max_cost_usd is not None and self.spent >= self.max_cost_usd:
                self.budget_exceeded = True
                payload = json.dumps(
                    {"error": {"message": "system_prompt_ab cost limit reached"}}
                ).encode("utf-8")
                return 402, {"Content-Type": "application/json"}, payload

        digest = None
        if self.native_build:
            if self.errors:
                return 502, {}, b""
            digest = native.request_digest(body, self.model)
            if not digest:
                self.errors.append("unverified_request_or_model")
                return 400, {}, b""
        parsed_url = urllib.parse.urlsplit(self.base_url)
        base_path = parsed_url.path.rstrip("/")
        if base_path.endswith("/v1") and path.startswith("/v1/"):
            full_path = base_path + path[3:]
        elif base_path.endswith("/v1") and path == "/v1":
            full_path = base_path
        else:
            full_path = base_path + path
        if parsed_url.query:
            full_path += "?" + parsed_url.query
        outgoing = {}
        for key, value in headers.items():
            if key.lower() in {
                "host", "authorization", "content-length", "connection",
                "accept-encoding", "x-api-key",
            }:
                continue
            outgoing[key] = value
        outgoing["Authorization"] = "Bearer " + self.api_key
        outgoing["Content-Length"] = str(len(body))
        outgoing["Accept-Encoding"] = "identity"
        port = parsed_url.port or (443 if parsed_url.scheme == "https" else 80)
        connection_cls = (
            http.client.HTTPSConnection
            if parsed_url.scheme == "https"
            else http.client.HTTPConnection
        )
        connection = connection_cls(parsed_url.hostname, port, timeout=300)
        try:
            connection.request("POST", full_path, body=body, headers=outgoing)
            response = connection.getresponse()
            status = response.status
            content_type = response.getheader("Content-Type", "") or "application/json"
            raw = response.read(64 << 20)
        except Exception as error:  # noqa: BLE001 - recorded in trial result
            with self.lock:
                self.errors.append(type(error).__name__)
            payload = json.dumps(
                {"error": {"message": f"upstream proxy failure: {type(error).__name__}"}}
            ).encode("utf-8")
            return 502, {"Content-Type": "application/json"}, payload
        finally:
            connection.close()

        self.record_response(path, status, content_type, raw, digest)
        return status, {"Content-Type": content_type}, raw

    def record_response(self, path: str, status: int, content_type: str, raw: bytes,
                        digest: str | None) -> None:
        if "event-stream" in content_type.lower() or raw.lstrip().startswith((b"data:", b"event:")):
            parsed = parse_sse_events(raw)
        else:
            parsed = parse_json_response(raw)
        record = {
            "path": path,
            "status": status,
            "model": parsed.get("model"),
            "usage": parsed.get("usage"),
            "reported_usage": parsed.get("reported_usage"),
            "tool_calls": parsed.get("tool_calls") or [],
            "stop_reason": parsed.get("stop_reason"),
        }
        if self.native_build:
            record.update(
                instructions_sha256=digest,
                usage_status=parsed["usage_status"], text_chars=parsed.get("text_chars", 0),
                error=parsed.get("error") is not None,
            )
            if not 200 <= status < 300 or record["error"]:
                self.errors.append("provider_error")
            if parsed["usage_status"] != "complete":
                self.errors.append("incomplete_usage")
            if parsed.get("model") != self.model:
                self.errors.append("unverified_request_or_model")
        tokens = token_counts(record)
        cost = cost_for_tokens(tokens, self.tariff)
        record["tokens"] = tokens
        record["cost_usd"] = decimal_text(cost)
        with self.lock:
            self.requests.append(record)
            self.spent += cost
            if self.max_cost_usd is not None and self.spent >= self.max_cost_usd:
                self.budget_exceeded = True


def prepare_workspace(task_dir: Path, workspace: Path, home: Path) -> dict[str, bytes]:
    source = task_dir / "workspace"
    shutil.copytree(
        source,
        workspace,
        ignore=shutil.ignore_patterns(".git", "__pycache__", "*.pyc"),
    )
    env = base_env(home)
    for command in (
        ["git", "init", "-q"],
        ["git", "config", "user.name", "Kiana Eval"],
        ["git", "config", "user.email", "eval@example.invalid"],
        ["git", "add", "."],
        ["git", "commit", "-q", "-m", "Initial workspace"],
    ):
        subprocess.run(
            command, cwd=workspace, env=env, check=True, timeout=30,
            capture_output=True, text=True,
        )
    return snapshot_files(workspace)


def run_grader(task: dict, workspace: Path, transcript_path: Path,
               events_path: Path, home: Path, timeout: int, *, strict=False) -> tuple[bool, list, str | None]:
    command = [
        str(part).replace("{candidate_workspace}", str(workspace))
        for part in task["grader"]
    ]
    env = base_env(home)
    env["KIANA_EVAL_TRANSCRIPT"] = str(transcript_path)
    env["KIANA_EVAL_EVENTS"] = str(events_path)
    try:
        result = subprocess.run(
            command, cwd=task["_dir"], env=env, capture_output=True, text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return False, [], "grader timed out"
    try:
        payload = json.loads(result.stdout)
    except ValueError:
        detail = (result.stderr or result.stdout or "").strip()[-400:]
        return False, [], "invalid grader output: " + detail
    if strict and not native.valid_grade(payload, result.returncode):
        return False, [], "inconsistent grader result"
    return bool(payload.get("passed")), list(payload.get("checks", [])), None


def events_from_responder(responder: FakeResponder) -> dict:
    calls = []
    for call in responder.calls:
        if call.get("action") not in ("say", None):
            calls.append({
                "name": call.get("name", call.get("action")),
                "arguments": call.get("arguments", {}),
            })
    return {"tool_calls": calls}


def events_from_proxy(proxy: RealProxy) -> dict:
    calls = []
    for record in proxy.requests:
        for call in record.get("tool_calls") or []:
            calls.append({
                "name": call.get("name"),
                "arguments": call.get("input", {}),
            })
    return {"tool_calls": calls}


def _final_say_text(task_id: str, strict: bool) -> str:
    actions, _ = script_for(task_id, strict)
    return "\n".join(action[1] for action in actions if action[0] == "say")


def trial_command(binary: Path, prompt: str, system_flag: str | None, prompt_path: Path) -> list[str]:
    extra = [system_flag, str(prompt_path)] if system_flag else []
    return [
        str(binary), "--offline", "--app", "agent", "--trust-project",
        "--no-skills", "--yes", "--no-sandbox", *extra, "-p", prompt,
    ]


def run_trial(task: dict, arm: str, prompt_text: str | None, prompt_label: str,
              repeat: int, binary: Path, args, *, fake: bool, tariff: dict[str, Decimal] | None,
              max_cost_remaining: Decimal | None) -> dict:
    task_dir = task["_dir"]
    started = time.monotonic_ns()
    with tempfile.TemporaryDirectory(prefix="sp-ab-") as temp:
        temp_dir = Path(temp)
        home = temp_dir / "home"
        home.mkdir()
        workspace = temp_dir / "workspace"
        baseline = prepare_workspace(task_dir, workspace, home)
        prompt_path = temp_dir / "version-prompt.txt"
        native_build = prompt_text is None
        if not native_build:
            prompt_path.write_text(prompt_text, encoding="utf-8")
        transcript_path = temp_dir / "transcript.txt"
        events_path = temp_dir / "events.json"
        stub_events_path = temp_dir / "stub-events.json"
        argv = trial_command(binary, task["prompt"], args.system_flag, prompt_path)
        timed_out = False
        stdout = ""
        stderr = ""
        exit_code = None
        responder = None
        proxy = None
        provider_errors: list[str] = []
        if fake:
            responder = FakeResponder(task["id"])
            with fake_provider(home, responder, skill_lookup=False) as (env, errors):
                provider_errors = errors
                env["KIANA_EVAL_TASK_ID"] = task["id"]
                env["KIANA_EVAL_ARM"] = arm
                env["KIANA_EVAL_EVENTS_OUT"] = str(stub_events_path)
                try:
                    result = subprocess.run(
                        argv, cwd=workspace, env=env, stdin=subprocess.DEVNULL,
                        capture_output=True, text=True, errors="replace",
                        timeout=args.timeout,
                    )
                    exit_code = result.returncode
                    stdout, stderr = result.stdout, result.stderr
                except subprocess.TimeoutExpired as error:
                    timed_out = True
                    stdout = (error.stdout or "") if isinstance(error.stdout, str) else ""
                    stderr = (error.stderr or "") if isinstance(error.stderr, str) else ""
        else:
            proxy = RealProxy(
                args.base_url, args.api_key, args.model, tariff, max_cost_remaining, native_build=native_build
            )
            with proxy.serve(home) as env:
                if not native_build:
                    env["KIANA_EVAL_TASK_ID"] = task["id"]
                    env["KIANA_EVAL_ARM"] = arm
                    env["KIANA_EVAL_EVENTS_OUT"] = str(stub_events_path)
                try:
                    result = subprocess.run(
                        argv, cwd=workspace, env=env, stdin=subprocess.DEVNULL,
                        capture_output=True, text=True, errors="replace",
                        timeout=args.timeout,
                    )
                    exit_code = result.returncode
                    stdout, stderr = result.stdout, result.stderr
                except subprocess.TimeoutExpired as error:
                    timed_out = True
                    stdout = (error.stdout or "") if isinstance(error.stdout, str) else ""
                    stderr = (error.stderr or "") if isinstance(error.stderr, str) else ""

        transcript_path.write_text(stdout, encoding="utf-8")
        if not native_build and stub_events_path.is_file():
            try:
                events = json.loads(stub_events_path.read_text(encoding="utf-8"))
            except ValueError:
                events = {"tool_calls": []}
        elif responder is not None:
            events = events_from_responder(responder)
        else:
            events = events_from_proxy(proxy)
        events_path.write_text(json.dumps(events, ensure_ascii=False), encoding="utf-8")

        passed, checks, grader_error = run_grader(
            task, workspace, transcript_path, events_path, home,
            timeout=max(60, int(task.get("timeout_seconds", 120))), strict=native_build,
        )
        changed = changed_paths(workspace, baseline)
        if fake:
            prompt_tokens = responder.prompt_tokens if responder is not None else 0
            completion_tokens = responder.completion_tokens if responder is not None else 0
            if prompt_tokens == 0 and completion_tokens == 0:
                prompt_tokens = max(1, (len(prompt_text) + len(task["prompt"])) // 4)
                completion_tokens = max(1, len(stdout) // 4)
            total_tokens = prompt_tokens + completion_tokens
            cost = Decimal(0)
        else:
            prompt_tokens = sum(
                int((record.get("tokens") or {}).get("prompt_total", 0))
                for record in proxy.requests
            )
            completion_tokens = sum(
                int((record.get("tokens") or {}).get("output", 0))
                for record in proxy.requests
            )
            total_tokens = prompt_tokens + completion_tokens
            cost = proxy.spent
        elapsed_ms = (time.monotonic_ns() - started) // 1_000_000
        row = {
            "task": task["id"],
            "category": task.get("category"),
            "arm": arm,
            "repeat": repeat,
            "prompt_label": prompt_label,
            "prompt_sha256": sha256_text(prompt_text) if not native_build else None,
            "passed": passed,
            "checks": checks,
            "grader_error": grader_error,
            "changed_files": len(changed),
            "changed_paths": changed,
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": total_tokens,
            "elapsed_ms": elapsed_ms,
            "cost_usd": decimal_text(cost),
            "exit_code": exit_code,
            "timed_out": timed_out,
            "model_calls": (
                len(responder.calls) if responder is not None
                else len(proxy.requests) if proxy is not None else 0
            ),
            "tool_calls": [call.get("name") for call in events.get("tool_calls", [])],
            "provider_errors": provider_errors + (proxy.errors if proxy is not None else []),
            "budget_exceeded": bool(proxy.budget_exceeded) if proxy is not None else False,
            "stderr_tail": stderr[-400:] if stderr else "",
        }
        if native_build:
            return native.native_row(row, proxy.requests, args.model, stdout)
        return row


def summarize(arm: str, rows: list[dict], label: str, prompt_sha: str) -> dict:
    count = len(rows)
    passed = sum(1 for row in rows if row["passed"])
    changed = sum(row["changed_files"] for row in rows)
    prompt_tokens = sum(row["prompt_tokens"] for row in rows)
    completion_tokens = sum(row["completion_tokens"] for row in rows)
    total_tokens = sum(row["total_tokens"] for row in rows)
    elapsed_ms = sum(row["elapsed_ms"] for row in rows)
    cost = sum((Decimal(row["cost_usd"]) for row in rows), start=Decimal(0))
    return {
        "arm": arm,
        "prompt_label": label,
        "prompt_sha256": prompt_sha,
        "trials": count,
        "passed": passed,
        "pass_rate": passed / count if count else 0.0,
        "changed_files_total": changed,
        "changed_files_avg": changed / count if count else 0.0,
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": total_tokens,
        "elapsed_ms_total": elapsed_ms,
        "elapsed_ms_avg": elapsed_ms / count if count else 0.0,
        "cost_usd": decimal_text(cost),
    }


def print_summary(summary: dict[str, dict]) -> None:
    print(
        "arm  prompt                    trials  passed  changed_avg  tokens  avg_ms  cost_usd"
    )
    for arm in ARMS:
        row = summary[arm]
        print(
            f"{arm:<4} {row['prompt_label'][:24]:<24} {row['trials']:>6}  "
            f"{row['passed']:>6}  {row['changed_files_avg']:>11.2f}  "
            f"{row['total_tokens']:>6}  {row['elapsed_ms_avg']:>6.0f}  {row['cost_usd']:>8}"
        )


def resolve_binary(args) -> Path:
    raw = args.cli or os.environ.get("KIANA_TEST_BIN") or shutil.which("kiana")
    if not raw:
        raise ValueError("missing CLI binary: pass --cli or set KIANA_TEST_BIN")
    binary = Path(raw).resolve(strict=True)
    if not os.access(binary, os.X_OK):
        raise ValueError(f"CLI binary is not executable: {binary}")
    return binary


def resolve_real_config(args) -> None:
    args.base_url = args.base_url or os.environ.get("KIANA_EVAL_BASE_URL")
    args.model = args.model or os.environ.get("KIANA_EVAL_MODEL")
    if not args.base_url:
        raise ValueError("real mode requires --base-url or KIANA_EVAL_BASE_URL")
    if not args.model:
        raise ValueError("real mode requires --model or KIANA_EVAL_MODEL")
    key = os.environ.get("KIANA_EVAL_API_KEY")
    if not key:
        key_file = os.environ.get("KIANA_EVAL_KEY_FILE")
        if key_file and Path(key_file).is_file():
            key = Path(key_file).read_text(encoding="utf-8").strip()
    if not key:
        raise ValueError("real mode requires KIANA_EVAL_API_KEY or KIANA_EVAL_KEY_FILE")
    args.api_key = key


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Run the system-prompt behavior suite with two prompt versions."
    )
    parser.add_argument("--suite", default=str(REPO_ROOT / "evals/suites/system-prompt"))
    parser.add_argument("--root", default=str(REPO_ROOT))
    parser.add_argument("--snapshot", default=None)
    parser.add_argument("--variant")
    parser.add_argument("--prompt-a", default=None,
                        help="file path or literal text; default snapshot variant")
    parser.add_argument("--prompt-b", default=None,
                        help="file path or literal text; default current source variant")
    parser.add_argument("--system-flag", choices=["--system-prompt", "--append-system-prompt"])
    parser.add_argument("--tasks", default=None, help="comma-separated task ids")
    parser.add_argument("--category", default=None)
    parser.add_argument("--repeats", type=int, default=MIN_REPEATS)
    parser.add_argument("--fake", action="store_true", help="use the deterministic loopback model")
    parser.add_argument("--cli", default=None, help="Kiana CLI binary; default KIANA_TEST_BIN or PATH")
    for arm in ("a", "b"):
        parser.add_argument(f"--cli-{arm}", help="native default prompt comparison: executable")
        parser.add_argument(f"--sha256-{arm}", help="expected lowercase SHA-256 of executable")
    parser.add_argument("--model", default=None)
    parser.add_argument("--base-url", default=None)
    parser.add_argument("--pricing-file", default=None)
    parser.add_argument("--input-price-usd-per-million", default=None)
    parser.add_argument("--output-price-usd-per-million", default=None)
    parser.add_argument("--cache-read-price-usd-per-million", default=None)
    parser.add_argument("--estimate-input-tokens", type=int, default=6000)
    parser.add_argument("--estimate-output-tokens", type=int, default=800)
    parser.add_argument("--max-cost-usd", default=None)
    parser.add_argument("--yes", action="store_true", help="skip real-model cost confirmation")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--output", default=None, help="write the JSON report here")
    parser.add_argument("--list", action="store_true", help="list tasks and exit")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    root = Path(args.root).resolve()
    suite_dir = Path(args.suite).resolve()
    try:
        tasks = load_tasks(suite_dir)
        if args.list:
            for task in tasks:
                print(f"{task['id']}\t{task.get('category', '')}\t{task.get('title', '')}")
            return 0
        tasks = select_tasks(tasks, args.tasks, args.category)
        if args.repeats < MIN_REPEATS:
            raise ValueError(f"--repeats must be at least {MIN_REPEATS}")
        builds = native.resolve_builds(args)
        if builds:
            if not all(task.get("category") for task in tasks):
                raise ValueError("native comparison requires a category for every task")
            if not tasks or len({task["id"] for task in tasks}) != len(tasks):
                raise ValueError("native comparison needs distinct task ids")
            prompt_a = prompt_b = None
            label_a, label_b = "native:A", "native:B"
            sha_a, sha_b = args.sha256_a, args.sha256_b
        else:
            args.variant = DEFAULT_VARIANT if args.variant is None else args.variant
            args.system_flag = args.system_flag or "--system-prompt"
            prompt_a, label_a, prompt_b, label_b = resolve_prompts(args, root, args.variant)
            sha_a, sha_b = sha256_text(prompt_a), sha256_text(prompt_b)
            binary = resolve_binary(args)
        max_cost = (
            _parse_decimal(args.max_cost_usd, "max-cost-usd")
            if args.max_cost_usd is not None else None
        )
        if args.estimate_input_tokens < 0 or args.estimate_output_tokens < 0:
            raise ValueError("token estimates must be non-negative")
        if args.fake:
            args.model = args.model or os.environ.get("KIANA_EVAL_MODEL") or "trial"
            tariff = None
            planned = len(tasks) * len(ARMS) * args.repeats
            estimate = Decimal(0)
        else:
            resolve_real_config(args)
            tariff = load_tariff(args, root, args.model)
            planned = len(tasks) * len(ARMS) * args.repeats
            estimate = estimate_cost(
                tariff, planned, args.estimate_input_tokens, args.estimate_output_tokens
            )
    except (ValueError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2

    print(f"mode: {'fake' if args.fake else 'real'}  model: {args.model}  tasks: {len(tasks)}  repeats: {args.repeats}")
    print(f"arm A: {label_a} sha256={sha_a[:12]}")
    print(f"arm B: {label_b} sha256={sha_b[:12]}")
    if sha_a == sha_b:
        print("note: prompt A and prompt B are identical")
    if not args.fake:
        print(
            f"estimated cost: ${decimal_text(estimate)} USD for {planned} trials "
            f"({args.estimate_input_tokens} input + {args.estimate_output_tokens} output "
            "tokens/trial, list price)"
        )
        if not args.yes:
            try:
                answer = input("Start real-model run? [y/N] ").strip().lower()
            except EOFError:
                answer = ""
            if answer not in ("y", "yes"):
                print("aborted before any trial")
                return 1

    started_at = datetime.now(timezone.utc).isoformat()
    rows: list[dict] = []
    spent = Decimal(0)
    skipped = 0
    budget_stopped = False
    usage_unknown = False
    for repeat in range(1, args.repeats + 1):
        for task in tasks:
            for arm in ARMS:
                if usage_unknown:
                    skipped += 1
                    continue
                if max_cost is not None and spent >= max_cost:
                    budget_stopped = True
                    skipped += 1
                    continue
                prompt_text, prompt_label = (
                    (prompt_a, label_a) if arm == "A" else (prompt_b, label_b)
                )
                remaining = None if max_cost is None else max(Decimal(0), max_cost - spent)
                if builds:
                    binary = builds[arm]
                    try:
                        native.verify_binary(binary, sha_a if arm == "A" else sha_b)
                    except (ValueError, OSError) as error:
                        print(f"error: {error}", file=sys.stderr)
                        return 2
                row = run_trial(
                    task, arm, prompt_text, prompt_label, repeat, binary, args,
                    fake=args.fake, tariff=tariff, max_cost_remaining=remaining,
                )
                if builds and row["usage_unknown"]:
                    usage_unknown = True
                rows.append(row)
                spent += Decimal(row["cost_usd"])
                print(
                    f"[{arm} r{repeat}] {task['id']} pass={'yes' if row['passed'] else 'no'} "
                    f"changed={row['changed_files']} tokens={row['total_tokens']} "
                    f"{row['elapsed_ms']}ms"
                )
                if row["budget_exceeded"] or (max_cost is not None and spent >= max_cost):
                    budget_stopped = True

    by_arm = {
        arm: [row for row in rows if row["arm"] == arm]
        for arm in ARMS
    }
    summary = {
        "A": summarize("A", by_arm["A"], label_a, sha_a),
        "B": summarize("B", by_arm["B"], label_b, sha_b),
    }
    print_summary(summary)
    if usage_unknown:
        print("stopped: final cost unverified")
    elif skipped:
        print(f"budget stopped: {skipped} trial(s) skipped at --max-cost-usd {args.max_cost_usd}")
    report = {
        "schema": 1,
        "mode": "fake" if args.fake else "real",
        "model": args.model,
        "suite": str(suite_dir),
        "variant": args.variant,
        "system_flag": args.system_flag,
        "repeats": args.repeats,
        "tasks": [task["id"] for task in tasks],
        "prompt_a": {"label": label_a, "sha256": sha_a},
        "prompt_b": {"label": label_b, "sha256": sha_b},
        "planned_trials": planned,
        "completed_trials": len(rows),
        "skipped_trials": skipped,
        "budget_stopped": budget_stopped,
        "estimated_cost_usd": decimal_text(estimate),
        "max_cost_usd": args.max_cost_usd,
        "total_cost_usd": decimal_text(spent),
        "trials": rows,
        "summary": summary,
    }
    if builds:
        for arm, digest in (("A", sha_a), ("B", sha_b)):
            del report[f"prompt_{arm.lower()}"]
            del summary[arm]["prompt_sha256"]
            summary[arm]["binary_sha256"] = digest
        report.update(
            schema=2, comparison="native", started_at=started_at, suite="system-prompt",
            usage_unknown=usage_unknown,
            tariff_usd_per_million={key: decimal_text(tariff[key]) for key in ("input", "output", "cacheRead")},
            **native.paired_results(tasks, args.repeats, rows),
        )
        print(f"complete paired comparison: {report['complete']}")
    if args.output:
        output_path = Path(args.output)
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_text(
            json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
        )
    return 1 if builds and not report["complete"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
