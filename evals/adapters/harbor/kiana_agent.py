"""Harbor custom agent adapter for Kiana Native (Phase 1 upgraded).

Runs the real Kiana release binary inside the task container with explicit budget,
loop-guard, and optional wiretap tagging. Preserves raw JSONL trajectory, rich
per-tool/error diagnostics, token/cache breakdown, and allows Harbor's official
verifier to evaluate the workspace even when Kiana exits via budget/turn/loop cap.
"""

from __future__ import annotations

import hashlib
import json
import math
import os
import shlex
import subprocess
import time
import urllib.parse
import uuid
from pathlib import Path
from typing import Any, override

from harbor.agents.agent_auth_resolution import ModelConnectionSpec, ProviderAccess
from harbor.agents.base import BaseAgent
from harbor.agents.capabilities import AgentCapabilities
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext, ModelUsage
from harbor.models.model_api_format import ModelApiFormat
from harbor.models.task.config import TaskOS
from harbor.models.trial.paths import EnvironmentPaths

REMOTE_BINARY = "/opt/kiana/kiana"
DEFAULT_MODEL = "workbuddy/deepseek-v4.1-flash"
DEFAULT_GATEWAY = "http://host.docker.internal:3426"
DEFAULT_BINARY = "/data/cargo-target/release/kiana"
DEFAULT_CA_BUNDLE = "/etc/ssl/certs/ca-certificates.crt"

EVAL_TIERS = ("short", "task")
THINKING_LEVELS = ("off", "minimal", "low", "medium", "high", "xhigh", "max")
TASK_WRAPUP_SEC = 120
LOOP_GUARD_MAX_THRESHOLD = 4294967295  # u32::MAX; keeps every detector in reminder-only mode.

TERMINATION_DONE = "做完"
TERMINATION_TIME = "时间"
TERMINATION_COST = "花费"
TERMINATION_LOOP = "循环"
TERMINATION_ERROR = "报错"

# Kiana 默认的循环保护阈值（reminderAt, stopAt）；task 档保留 reminderAt，只把 stopAt 抬到上限。
LOOP_GUARD_THRESHOLDS = {
    "consecutiveToolCalls": (3, 5),
    "globalRepeatedToolCalls": (8, 15),
    "alternatingToolCalls": (3, 5),
    "readFileLoop": (4, 8),
    "shellStagnation": (2, 4),
    "actionStagnation": (4, 6),
    "invalidArgumentRepeat": (2, 3),
    "executionFailureRepeat": (3, 5),
    "repeatedThought": (2, 3),
    "contentChanting": (6, 10),
    "longCycleRepetition": (2, 4),
    "turnToolCallLimit": (100, 1000),
}

# Gateway pricing in USD per million tokens (local DeepSeek V4.1 gateway).
DEFAULT_COST = {
    "input": 1.0,
    "output": 4.0,
    "cacheRead": 0.02,
    "cacheWrite": 0.0125,
}


def _tail(path: Path, limit: int = 4000) -> str:
    try:
        text = path.read_text(errors="replace")
    except OSError:
        return ""
    return text[-limit:]


def _sha256_file(path: Path) -> str | None:
    try:
        h = hashlib.sha256()
        with path.open("rb") as f:
            for chunk in iter(lambda: f.read(1024 * 1024), b""):
                h.update(chunk)
        return h.hexdigest()
    except OSError:
        return None


def _git_head() -> str | None:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "HEAD"],
            cwd=str(Path(__file__).resolve().parents[3]),
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=5,
        )
        return out.strip()
    except Exception:
        return None


def _session_identity(jsonl_path: Path) -> tuple[str | None, str | None]:
    """读取 Kiana JSONL 里的 session header 编号和 result 事件返回的编号。"""
    header_id: str | None = None
    result_id: str | None = None
    if not jsonl_path.is_file():
        return header_id, result_id
    for line in jsonl_path.read_text(errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(event, dict):
            continue
        kind = event.get("type")
        if kind == "session" and header_id is None:
            value = event.get("id") or event.get("session_id")
            if value:
                header_id = str(value)
        elif kind == "result":
            value = event.get("session_id") or event.get("id")
            if value:
                result_id = str(value)
    return header_id, result_id


class KianaAgent(BaseAgent):
    """Run the Kiana Native CLI as a Harbor agent."""

    capabilities = AgentCapabilities(base_url=True, resume=True)
    MODEL_CONNECTION = ModelConnectionSpec(
        supported_api_formats=[
            ModelApiFormat.ANTHROPIC_MESSAGES,
            ModelApiFormat.OPENAI_CHAT_COMPLETIONS,
        ],
        api_key_destination_names={
            ModelApiFormat.ANTHROPIC_MESSAGES.value: "ANTHROPIC_AUTH_TOKEN",
            ModelApiFormat.OPENAI_CHAT_COMPLETIONS.value: "OPENAI_API_KEY",
        },
        base_url_destination_names={"default": "KIANA_BASE_URL"},
        agent_provider_access=ProviderAccess(
            api_key_candidate_names=[
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
            ],
            base_url_candidate_names=["ANTHROPIC_BASE_URL", "OPENAI_BASE_URL"],
        ),
        inject_default_base_url=True,
    )

    def __init__(self, *args: Any, **kwargs: Any):
        super().__init__(*args, **kwargs)
        self._binary = Path(os.environ.get("KIANA_BINARY", DEFAULT_BINARY))
        self._ca_bundle = Path(os.environ.get("KIANA_CA_BUNDLE", DEFAULT_CA_BUNDLE))
        self._permission_mode = os.environ.get("KIANA_PERMISSION_MODE", "bypass")
        self._eval_tier = os.environ.get("KIANA_TIER", "short").strip().lower() or "short"
        self._thinking = os.environ.get("KIANA_THINKING", "").strip()
        self._max_turns = os.environ.get("KIANA_MAX_TURNS", "60")
        self._max_wall_clock_ms = os.environ.get("KIANA_MAX_WALL_CLOCK_MS", "720000")
        self._loop_guard_stop = os.environ.get("KIANA_LOOP_GUARD_STOP", "1") == "1"
        self._task_timeout_sec = os.environ.get("KIANA_TASK_TIMEOUT_SEC", "").strip()
        self._max_cost_usd = os.environ.get("KIANA_MAX_COST_USD", "").strip()
        self._wiretap_dir = os.environ.get("KIANA_WIRETAP_DIR", "").strip()
        self._wiretap_tag = os.environ.get("KIANA_WIRETAP_TAG", "1") == "1"
        self._extra_cli = os.environ.get("KIANA_EXTRA_CLI", "")
        self._binary_sha256: str | None = None
        self._parsed = False
        self._step_index = 0
        self._current_jsonl_path: Path | None = None
        self._current_stderr_path: Path | None = None
        self._current_resume = False
        self._session_id: str | None = None
        self._session_dir: str | None = None
        self._session_steps: list[dict[str, Any]] = []
        self._state_loaded = False

    def _task_timeout_value(self) -> float | None:
        if not self._task_timeout_sec:
            return None
        try:
            value = float(self._task_timeout_sec)
        except ValueError as exc:
            raise RuntimeError(
                "KIANA_TASK_TIMEOUT_SEC must be the task's time limit in seconds "
                f"(got {self._task_timeout_sec!r})"
            ) from exc
        if not math.isfinite(value) or value <= TASK_WRAPUP_SEC:
            raise RuntimeError(
                "KIANA_TASK_TIMEOUT_SEC must be greater than "
                f"{TASK_WRAPUP_SEC} seconds to leave time for wrap-up "
                f"(got {self._task_timeout_sec!r})"
            )
        return value

    def _task_timeout_metadata(self) -> int | float | None:
        if self._eval_tier != "task":
            return None
        value = self._task_timeout_value()
        if value is None:
            return None
        return int(value) if value.is_integer() else value

    def _effective_wall_clock_ms(self) -> int:
        if self._eval_tier == "task":
            timeout = self._task_timeout_value()
            assert timeout is not None
            return int(round((timeout - TASK_WRAPUP_SEC) * 1000))
        return int(self._max_wall_clock_ms or 0)

    def _effective_max_turns(self) -> str | None:
        if self._eval_tier == "task":
            return None
        return self._max_turns

    def _effective_loop_guard_stop(self) -> bool:
        if self._eval_tier == "task":
            return False
        return self._loop_guard_stop

    def _max_cost_value(self) -> float | None:
        if not self._max_cost_usd:
            return None
        try:
            value = float(self._max_cost_usd)
        except ValueError as exc:
            raise RuntimeError(
                "KIANA_MAX_COST_USD must be a finite positive number "
                f"(got {self._max_cost_usd!r})"
            ) from exc
        if not math.isfinite(value) or value <= 0:
            raise RuntimeError(
                "KIANA_MAX_COST_USD must be a finite positive number "
                f"(got {self._max_cost_usd!r})"
            )
        return value

    def _validate_config(self) -> None:
        if self._eval_tier not in EVAL_TIERS:
            raise RuntimeError(
                f"KIANA_TIER must be one of {', '.join(EVAL_TIERS)} (got {self._eval_tier!r})"
            )
        if not self._thinking:
            raise RuntimeError(
                "KIANA_THINKING must be set explicitly; pick one of "
                "<off|minimal|low|medium|high|xhigh|max>, for example "
                "KIANA_THINKING=medium. run_differential_harbor.py sets it from "
                "--reasoning-effort automatically."
            )
        if self._thinking not in THINKING_LEVELS:
            raise RuntimeError(
                f"KIANA_THINKING must be one of <{'|'.join(THINKING_LEVELS)}> "
                f"(got {self._thinking!r}); set it explicitly, for example "
                "KIANA_THINKING=medium. run_differential_harbor.py sets it from "
                "--reasoning-effort automatically."
            )
        if self._eval_tier == "task":
            timeout = self._task_timeout_value()
            if timeout is None:
                raise RuntimeError(
                    "KIANA_TIER=task requires KIANA_TASK_TIMEOUT_SEC, the task's own "
                    "time limit in seconds (from task.toml [agent] timeout_sec), "
                    "for example KIANA_TASK_TIMEOUT_SEC=3600. "
                    "run_differential_harbor.py passes it from the dataset."
                )
        self._max_cost_value()

    @staticmethod
    @override
    def name() -> str:
        return "kiana"

    @override
    def version(self) -> str:
        binary = os.environ.get("KIANA_BINARY", DEFAULT_BINARY)
        return subprocess.check_output(
            [binary, "--version"], text=True, timeout=10, stderr=subprocess.DEVNULL
        ).strip()

    def _effective_model(self) -> tuple[str, ModelApiFormat]:
        access = self.model_connection
        model = access.model_id or self.model_name or DEFAULT_MODEL
        fmt = access.model_api_format or ModelApiFormat.ANTHROPIC_MESSAGES
        return model, fmt

    def _trial_tag(self) -> str:
        # self.logs_dir is <job>/<trial_name>/agent
        return self.logs_dir.parent.name or "default"

    def _gateway_url(self, fmt: ModelApiFormat) -> str:
        raw = (
            self.model_connection.execution_base_url
            or os.environ.get("KIANA_GATEWAY_BASE_URL")
            or DEFAULT_GATEWAY
        ).rstrip("/")
        if raw.endswith("/v1"):
            raw = raw[:-3]
        if self._wiretap_tag and "/trial/" not in raw:
            encoded = urllib.parse.quote(f"kiana__{self._trial_tag()}", safe="")
            raw = f"{raw}/trial/{encoded}"
        if fmt is ModelApiFormat.ANTHROPIC_MESSAGES:
            # Kiana posts to <baseUrl>/v1/messages.
            return raw
        # Kiana's openai-completions adapter expects a /v1 base.
        return f"{raw}/v1"

    def _models_json(self) -> tuple[dict[str, Any], str]:
        model, fmt = self._effective_model()
        base_url = self._gateway_url(fmt)
        if fmt is ModelApiFormat.ANTHROPIC_MESSAGES:
            api = "anthropic-messages"
            key_env = "ANTHROPIC_AUTH_TOKEN"
        else:
            api = "openai-completions"
            key_env = "OPENAI_API_KEY"
        provider = {
            "name": "Harbor Gateway",
            "baseUrl": base_url,
            "api": api,
            "apiKey": f"${key_env}",
            "authHeader": True,
            "models": [
                {
                    "id": model,
                    "name": model,
                    "contextWindow": int(os.environ.get("KIANA_CONTEXT_WINDOW", "1000000")),
                    "maxTokens": int(os.environ.get("KIANA_MAX_TOKENS", "128000")),
                    "reasoning": True,
                    "input": ["text"],
                    "cost": {
                        "input": float(os.environ.get("KIANA_COST_INPUT", DEFAULT_COST["input"])),
                        "output": float(os.environ.get("KIANA_COST_OUTPUT", DEFAULT_COST["output"])),
                        "cacheRead": float(os.environ.get("KIANA_COST_CACHE_READ", DEFAULT_COST["cacheRead"])),
                        "cacheWrite": float(os.environ.get("KIANA_COST_CACHE_WRITE", DEFAULT_COST["cacheWrite"])),
                    },
                }
            ],
        }
        profile = json.loads(Path(__file__).with_name("gateway_models.json").read_text()).get(model)
        if profile:
            entry = provider["models"][0]
            entry.update(profile["model"])
            # Gateway publishes input/output/cache-read rates. Separate estimates
            # from paid bills; no cache-write price is advertised for these routes.
            entry["cost"] = {**profile["tariffUsdPerMillion"], "cacheWrite": 0}
            if fmt is not ModelApiFormat.ANTHROPIC_MESSAGES:
                entry.pop("compat", None)
        return {"providers": {"harbor": provider}}, key_env

    def _agent_env(self, key_env: str) -> dict[str, str]:
        access = self.model_connection
        env = dict(access.env)
        if access.api_key and key_env not in env:
            env[key_env] = access.api_key
        return env

    def _task_loop_guard_settings(self) -> dict[str, Any]:
        """task 档只提醒、不硬停：把每个检测器的 stopAt 抬到 u32::MAX。"""
        return {
            "loopGuard": {
                "enabled": True,
                "stopOnDetection": False,
                "softToolCallsPerTurn": LOOP_GUARD_MAX_THRESHOLD,
                "hardToolCallMultiplier": 10,
                "globalWindow": 100,
                "thresholds": {
                    name: {
                        "reminderAt": reminder_at,
                        "stopAt": LOOP_GUARD_MAX_THRESHOLD,
                    }
                    for name, (reminder_at, _stop_at) in LOOP_GUARD_THRESHOLDS.items()
                },
            }
        }

    def _wiretap_trial_dir(self) -> Path | None:
        if not self._wiretap_dir:
            return None
        base = Path(self._wiretap_dir)
        if not base.is_dir():
            return None
        _model, fmt = self._effective_model()
        parsed = urllib.parse.urlparse(self._gateway_url(fmt))
        parts = [part for part in parsed.path.split("/") if part]
        tag: str | None = None
        for index, part in enumerate(parts):
            if part == "trial" and index + 1 < len(parts):
                tag = urllib.parse.unquote(parts[index + 1])
                break
        if not tag:
            tag = f"kiana__{self._trial_tag()}"
        candidate = base / tag
        return candidate if candidate.is_dir() else None

    @staticmethod
    def _count_loop_guard_reminders(text: str) -> int:
        return text.count("<loop-guard") + text.count("\\u003cloop-guard")

    @staticmethod
    def _message_text(message: dict[str, Any]) -> str:
        content = message.get("content")
        if isinstance(content, str):
            return content
        parts: list[str] = []
        if isinstance(content, list):
            for block in content:
                if isinstance(block, str):
                    parts.append(block)
                elif isinstance(block, dict):
                    for key in ("text", "thinking", "content"):
                        value = block.get(key)
                        if isinstance(value, str):
                            parts.append(value)
        return "\n".join(parts)

    def _wiretap_loop_guard_reminders(self) -> int | None:
        trial_dir = self._wiretap_trial_dir()
        if trial_dir is None:
            return None
        files = sorted(trial_dir.glob("turn-*.req.json")) + sorted(
            trial_dir.glob("turn-*.req.raw")
        )
        if not files:
            return None
        total = 0
        for path in files:
            try:
                total += self._count_loop_guard_reminders(
                    path.read_text(errors="replace")
                )
            except OSError:
                continue
        return total

    @staticmethod
    def _normalize_termination(
        *,
        raw_reason: str,
        stop_reason: str,
        budget_kind: str,
        exit_code: Any,
        loop_guard_triggered: bool,
    ) -> str:
        if loop_guard_triggered:
            return TERMINATION_LOOP
        raw_lower = raw_reason.lower()
        stop_lower = stop_reason.lower()
        budget_lower = budget_kind.lower()
        if (
            budget_lower in ("wallclock", "wall_clock", "time")
            or stop_lower in ("timecapped", "time_capped")
            or raw_lower in ("wall_clock_budget", "timecapped", "time_capped", "wallclock")
        ):
            return TERMINATION_TIME
        if (
            budget_lower in ("cost", "costcapped")
            or stop_lower == "costcapped"
            or raw_lower in ("costcapped", "cost_budget", "max_cost")
            or "cost" in raw_lower
        ):
            return TERMINATION_COST
        normal_raw = raw_reason in ("success", "completed", "stop", "end_turn")
        normal_stop = not stop_reason or stop_lower in (
            "stop",
            "end_turn",
            "completed",
            "success",
        )
        if normal_raw and normal_stop and exit_code in (None, 0):
            return TERMINATION_DONE
        return TERMINATION_ERROR

    @override
    async def setup(self, environment: BaseEnvironment) -> None:
        if environment.os is TaskOS.WINDOWS:
            raise RuntimeError("Kiana Harbor adapter only supports Linux containers")
        if not self._binary.is_file():
            raise FileNotFoundError(
                f"Kiana binary not found: {self._binary}. "
                "Build with `cargo build --release -p kiana-coding-agent` "
                "or set KIANA_BINARY."
            )
        self._binary_sha256 = _sha256_file(self._binary)
        created = await environment.exec("mkdir -p /opt/kiana", timeout_sec=30)
        if created.return_code != 0:
            raise RuntimeError(f"mkdir /opt/kiana failed: {created.stderr}")
        await environment.upload_file(str(self._binary), REMOTE_BINARY)
        checked = await environment.exec(
            f"chmod +x {shlex.quote(REMOTE_BINARY)} && {shlex.quote(REMOTE_BINARY)} --version",
            timeout_sec=120,
        )
        if checked.return_code != 0:
            raise RuntimeError(
                "uploaded Kiana binary is not runnable in the task image: "
                f"{checked.stderr or checked.stdout}"
            )

        if not self._ca_bundle.is_file():
            raise FileNotFoundError(f"CA bundle not found: {self._ca_bundle}")
        env_paths = EnvironmentPaths.for_os(environment.os)
        remote_ca = str(env_paths.agent_dir / "ca-certificates.crt")
        await environment.upload_file(str(self._ca_bundle), remote_ca)

    @override
    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        self._validate_config()
        self._load_session_state()
        env_paths = EnvironmentPaths.for_os(environment.os)
        session_id = str(uuid.uuid4())
        session_dir = str(env_paths.agent_dir / "sessions")
        self._session_id = session_id
        self._session_dir = session_dir
        await self._run_step(
            instruction,
            environment,
            context,
            resume=False,
            session_id=session_id,
            session_dir=session_dir,
        )

    @override
    async def resume(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        self._validate_config()
        self._load_session_state()
        env_paths = EnvironmentPaths.for_os(environment.os)
        session_dir = self._session_dir or str(env_paths.agent_dir / "sessions")
        self._session_dir = session_dir
        if not self._session_id:
            raise RuntimeError(
                "Kiana resume infrastructure error: no prior session id is recorded"
            )
        await self._run_step(
            instruction,
            environment,
            context,
            resume=True,
            session_id=self._session_id,
            session_dir=session_dir,
        )

    async def _run_step(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
        *,
        resume: bool,
        session_id: str,
        session_dir: str,
    ) -> None:
        self._validate_config()
        env_paths = EnvironmentPaths.for_os(environment.os)
        container_agent_dir = env_paths.agent_dir
        container_kiana_home = container_agent_dir / "kiana"
        host_kiana_home = self.logs_dir / "kiana"
        host_kiana_home.mkdir(parents=True, exist_ok=True)

        step = self._step_index + 1
        self._parsed = False
        self._current_resume = resume
        if step <= 1:
            jsonl_name = "kiana.jsonl"
            stderr_name = "kiana.stderr.log"
        else:
            jsonl_name = f"kiana.step-{step:02d}.jsonl"
            stderr_name = f"kiana.step-{step:02d}.stderr.log"
        jsonl_path = self.logs_dir / jsonl_name
        stderr_path = self.logs_dir / stderr_name
        remote_jsonl = container_agent_dir / jsonl_name
        remote_stderr = container_agent_dir / stderr_name
        self._current_jsonl_path = jsonl_path
        self._current_stderr_path = stderr_path
        self._session_id = session_id
        self._session_dir = session_dir

        made = await environment.exec(
            f"mkdir -p {shlex.quote(str(container_kiana_home))} "
            f"{shlex.quote(session_dir)}"
        )
        if made.return_code != 0:
            raise RuntimeError(f"cannot create Kiana config dir: {made.stderr}")

        if resume:
            await self._require_session_file(environment, session_dir, session_id)

        self._step_index = step

        instruction_path = self.logs_dir / "instruction.md"
        instruction_path.write_text(instruction, encoding="utf-8")
        remote_instruction = container_agent_dir / "instruction.md"
        await environment.upload_file(str(instruction_path), str(remote_instruction))

        models, key_env = self._models_json()
        models_path = host_kiana_home / "models.json"
        models_path.write_text(json.dumps(models, indent=2), encoding="utf-8")
        remote_models = container_kiana_home / "models.json"
        await environment.upload_file(str(models_path), str(remote_models))

        if self._eval_tier == "task":
            settings_path = host_kiana_home / "settings.json"
            settings_path.write_text(
                json.dumps(self._task_loop_guard_settings(), indent=2) + "\n",
                encoding="utf-8",
            )
            remote_settings = container_kiana_home / "settings.json"
            await environment.upload_file(str(settings_path), str(remote_settings))

        model, _fmt = self._effective_model()

        agent_env = self._agent_env(key_env)
        agent_env.setdefault(
            "SSL_CERT_FILE", str(container_agent_dir / "ca-certificates.crt")
        )
        if os.environ.get("KIANA_INJECT_PROXY", "0") == "1":
            proxy = os.environ.get(
                "KIANA_CONTAINER_PROXY", "http://host.docker.internal:7890"
            )
            for name in ("HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"):
                agent_env.setdefault(name, proxy)
            bypass = "host.docker.internal,127.0.0.1,localhost,172.17.0.1"
            agent_env.setdefault("NO_PROXY", bypass)
            agent_env.setdefault("no_proxy", bypass)
        if key_env not in agent_env and not os.environ.get("KIANA_ALLOW_KEYLESS"):
            raise RuntimeError(
                f"no API key resolved for {key_env}; pass --api-key-name {key_env} "
                "or set KIANA_ALLOW_KEYLESS=1 for a keyless gateway"
            )

        preflight = await environment.exec(
            f"ls -la {shlex.quote(str(container_kiana_home))}; "
            f"KIANA_CODING_AGENT_DIR={shlex.quote(str(container_kiana_home))} "
            f"{shlex.quote(REMOTE_BINARY)} --no-extensions --offline "
            "--list-models harbor",
            env=agent_env,
            timeout_sec=120,
        )
        (self.logs_dir / "adapter-preflight.log").write_text(
            f"return_code={preflight.return_code}\n"
            f"stdout=\n{preflight.stdout}\n"
            f"stderr=\n{preflight.stderr}\n",
            encoding="utf-8",
        )

        cli_flags = [
            f"--provider harbor",
            f"--model {shlex.quote(model)}",
            f"--permission-mode {shlex.quote(self._permission_mode)}",
            "--no-extensions --no-mcp --no-skills --no-context-files --offline",
            "--mode json",
            f"--session-id {shlex.quote(session_id)}",
            f"--session-dir {shlex.quote(session_dir)}",
        ]
        if self._thinking:
            cli_flags.append(f"--thinking {shlex.quote(self._thinking)}")
        max_turns = self._effective_max_turns()
        if max_turns and int(max_turns) > 0:
            cli_flags.append(f"--max-turns {int(max_turns)}")
        max_wall_clock_ms = self._effective_wall_clock_ms()
        if max_wall_clock_ms > 0:
            cli_flags.append(f"--max-wall-clock-ms {max_wall_clock_ms}")
        max_cost = self._max_cost_value()
        if max_cost is not None:
            cli_flags.append(f"--max-cost-usd {shlex.quote(self._max_cost_usd)}")
        if self._effective_loop_guard_stop():
            cli_flags.append("--loop-guard-stop")
        if self._extra_cli:
            cli_flags.append(self._extra_cli)

        command = (
            f"KIANA_CODING_AGENT_DIR={shlex.quote(str(container_kiana_home))} "
            f"{shlex.quote(REMOTE_BINARY)} {' '.join(cli_flags)} "
            f"-p \"$(cat {shlex.quote(str(remote_instruction))})\" < /dev/null "
            f"> {shlex.quote(str(remote_jsonl))} 2> {shlex.quote(str(remote_stderr))}"
        )

        if self._eval_tier == "task":
            timeout = self._task_timeout_value()
            assert timeout is not None
            exec_timeout = max(
                int(os.environ.get("KIANA_EXEC_TIMEOUT_SEC", "0") or 0),
                int(math.ceil(timeout)) + 60,
            )
        else:
            exec_timeout = int(os.environ.get("KIANA_EXEC_TIMEOUT_SEC", "1800"))
        started = time.monotonic()
        result = await environment.exec(
            command,
            env=agent_env,
            timeout_sec=exec_timeout,
        )
        latency = time.monotonic() - started

        for remote, local in ((remote_jsonl, jsonl_path), (remote_stderr, stderr_path)):
            try:
                await environment.download_file(str(remote), str(local))
            except Exception:
                pass

        metadata = {
            "kiana_version": self.version(),
            "kiana_binary": str(self._binary),
            "kiana_binary_sha256": self._binary_sha256,
            "adapter_checkout_head": _git_head(),
            "model_id": model,
            "api_format": _fmt.value,
            "gateway": self._gateway_url(_fmt),
            "permission_mode": self._permission_mode,
            "thinking": self._thinking,
            "eval_tier": self._eval_tier,
            "task_timeout_sec": self._task_timeout_metadata(),
            "max_turns": self._effective_max_turns(),
            "max_wall_clock_ms": str(self._effective_wall_clock_ms()),
            "max_cost_usd": max_cost,
            "loop_guard_stop": self._effective_loop_guard_stop(),
            "latency_sec": latency,
            "exit_code": result.return_code,
            "jsonl": str(jsonl_path),
            "stderr": str(stderr_path),
        }
        diag = self._populate_from_logs(context, jsonl_path, metadata)
        self._record_step(
            context,
            diag,
            jsonl_name=jsonl_name,
            stderr_name=stderr_name,
            exit_code=result.return_code,
            resume=resume,
        )
        self._write_session_state()
        if resume:
            # resume 时容器里还留着上一步的同名诊断文件；先上传当前步的，
            # 避免 Harbor 随后下载整个 agent 目录时用旧文件覆盖。
            await self._upload_session_artifacts(environment, container_agent_dir)
            self._validate_resumed_session(jsonl_path, stderr_path, session_id)

        # Critical Phase 1 fix: WP13 returns exit_code=1 when Kiana stops due to
        # max-turns / wall-clock budget / loop-guard. If Kiana actually ran model
        # turns and produced work, do NOT abort Harbor's official verifier — let
        # the verifier grade the workspace and record the termination reason!
        if result.return_code != 0:
            if diag.get("assistant_messages", 0) == 0:
                raise RuntimeError(
                    f"Kiana startup/infra failure (exit {result.return_code}, 0 assistant turns): "
                    f"{_tail(stderr_path)}"
                )

    def _load_session_state(self) -> None:
        if self._state_loaded:
            return
        self._state_loaded = True
        path = self.logs_dir / "session.json"
        if not path.is_file():
            return
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return
        if not isinstance(data, dict):
            return
        if self._session_id is None and isinstance(data.get("session_id"), str):
            self._session_id = data["session_id"]
        if self._session_dir is None and isinstance(data.get("session_dir"), str):
            self._session_dir = data["session_dir"]
        steps = data.get("steps")
        if isinstance(steps, list) and not self._session_steps:
            self._session_steps = [s for s in steps if isinstance(s, dict)]
        if self._step_index == 0:
            step = data.get("step")
            if isinstance(step, int) and step > 0:
                self._step_index = step

    async def _require_session_file(
        self, environment: BaseEnvironment, session_dir: str, session_id: str
    ) -> None:
        """续会话前确认容器里的会话文件还在；缺失按基础设施错误处理。"""
        command = (
            f"if grep -qF -- {shlex.quote(session_id)} {shlex.quote(session_dir)}/*.jsonl "
            "2>/dev/null || "
            f"ls {shlex.quote(session_dir)}/*{shlex.quote(session_id)}*.jsonl >/dev/null 2>&1; "
            "then echo KIANA_SESSION_PRESENT; else echo KIANA_SESSION_MISSING; fi"
        )
        try:
            checked = await environment.exec(command, timeout_sec=60)
        except Exception:
            # 探测命令失败时继续跑；后面还会用 stderr 警告和返回编号再核对。
            return
        output = f"{checked.stdout or ''}\n{checked.stderr or ''}"
        if "KIANA_SESSION_PRESENT" in output:
            return
        if "KIANA_SESSION_MISSING" in output:
            raise RuntimeError(
                "Kiana resume infrastructure error: session file for "
                f"{session_id} is missing from {session_dir}"
            )

    def _validate_resumed_session(
        self, jsonl_path: Path, stderr_path: Path, session_id: str
    ) -> None:
        stderr_text = ""
        try:
            stderr_text = stderr_path.read_text(errors="replace")
        except OSError:
            pass
        if "No project session found with id" in stderr_text:
            raise RuntimeError(
                "Kiana resume infrastructure error: session "
                f"{session_id} was not found and Kiana created a new session; "
                f"stderr tail: {stderr_text[-1000:]}"
            )
        header_id, result_id = _session_identity(jsonl_path)
        for source, returned in (("header", header_id), ("result", result_id)):
            if returned is not None and returned != session_id:
                raise RuntimeError(
                    "Kiana resume infrastructure error: "
                    f"{source} returned session id {returned!r}, "
                    f"expected {session_id!r}"
                )

    async def _upload_session_artifacts(
        self, environment: BaseEnvironment, container_agent_dir: Any
    ) -> None:
        for name in ("diagnostics.json", "trajectory.json", "session.json"):
            local = self.logs_dir / name
            if not local.is_file():
                continue
            try:
                await environment.upload_file(
                    str(local), str(container_agent_dir / name)
                )
            except Exception:
                pass

    def _record_step(
        self,
        context: AgentContext,
        diag: dict[str, Any],
        *,
        jsonl_name: str,
        stderr_name: str,
        exit_code: int | None,
        resume: bool,
    ) -> None:
        if not self._session_id or self._step_index <= 0:
            return
        uncached = int(diag.get("uncached_input_tokens") or 0)
        cache_read = int(diag.get("cache_read_tokens") or 0)
        cache_write = int(diag.get("cache_write_tokens") or 0)
        output = int(diag.get("output_tokens") or 0)
        cost = context.cost_usd if context.cost_usd is not None else 0.0
        record = {
            "step": self._step_index,
            "resume": resume,
            "session_id": self._session_id,
            "session_dir": self._session_dir,
            "jsonl": jsonl_name,
            "stderr": stderr_name,
            "eval_tier": self._eval_tier,
            "exit_code": exit_code,
            "assistant_messages": int(diag.get("assistant_messages") or 0),
            "usage": {
                "n_input_tokens": uncached + cache_read + cache_write,
                "n_cache_tokens": cache_read,
                "uncached_input_tokens": uncached,
                "cache_write_tokens": cache_write,
                "n_output_tokens": output,
                "cost_usd": round(float(cost), 12),
            },
        }
        self._session_steps = [
            item
            for item in self._session_steps
            if int(item.get("step") or 0) != self._step_index
        ]
        self._session_steps.append(record)
        self._session_steps.sort(key=lambda item: int(item.get("step") or 0))

    def _write_session_state(self) -> None:
        if not self._session_id:
            return
        total = {
            "n_input_tokens": 0,
            "n_cache_tokens": 0,
            "uncached_input_tokens": 0,
            "cache_write_tokens": 0,
            "n_output_tokens": 0,
            "cost_usd": 0.0,
        }
        for record in self._session_steps:
            usage = record.get("usage") or {}
            for key in total:
                if key == "cost_usd":
                    total[key] += float(usage.get(key) or 0.0)
                else:
                    total[key] += int(usage.get(key) or 0)
        total["cost_usd"] = round(total["cost_usd"], 12)
        state = {
            "session_id": self._session_id,
            "session_dir": self._session_dir,
            "eval_tier": self._eval_tier,
            "step": self._step_index,
            "steps": self._session_steps,
            "total_usage": total,
        }
        (self.logs_dir / "session.json").write_text(
            json.dumps(state, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )

    def _populate_from_logs(
        self, context: AgentContext, jsonl_path: Path, metadata: dict[str, Any]
    ) -> dict[str, Any]:
        input_tokens = 0
        cache_tokens = 0
        cache_write_tokens = 0
        output_tokens = 0
        cost = 0.0
        assistant_messages = 0
        tool_calls = 0
        tool_calls_by_name: dict[str, int] = {}
        tool_errors: dict[str, int] = {}
        compactions = 0
        loop_guard_triggered = False
        loop_guard_reminders_jsonl = 0
        raw_termination_reason = ""
        stop_reason = ""
        budget_kind = ""
        last_result_event: dict[str, Any] | None = None
        last_assistant_message: dict[str, Any] | None = None
        messages: list[dict[str, Any]] = []

        if jsonl_path.is_file():
            for line in jsonl_path.read_text(errors="replace").splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    event = json.loads(line)
                except json.JSONDecodeError:
                    continue
                kind = event.get("type")
                if kind == "message_end":
                    message = event.get("message") or {}
                    if message.get("role") == "assistant":
                        assistant_messages += 1
                        last_assistant_message = message
                        usage = message.get("usage") or {}
                        input_tokens += int(usage.get("input") or 0)
                        cache_tokens += int(usage.get("cacheRead") or 0)
                        cache_write_tokens += int(usage.get("cacheWrite") or 0)
                        output_tokens += int(usage.get("output") or 0)
                        cost += float((usage.get("cost") or {}).get("total") or 0.0)
                    elif message.get("role") == "user":
                        loop_guard_reminders_jsonl += self._count_loop_guard_reminders(
                            self._message_text(message)
                        )
                    messages.append(message)
                elif kind == "tool_execution_start":
                    tool_calls += 1
                    tname = str(event.get("toolName") or event.get("tool_name") or "unknown")
                    tool_calls_by_name[tname] = tool_calls_by_name.get(tname, 0) + 1
                elif kind == "tool_execution_end":
                    if event.get("isError") or event.get("is_error"):
                        tname = str(event.get("toolName") or event.get("tool_name") or "unknown")
                        tool_errors[tname] = tool_errors.get(tname, 0) + 1
                elif kind in ("auto_compaction_end", "compaction_end"):
                    compactions += 1
                elif kind == "result":
                    last_result_event = event
                    subtype = str(event.get("subtype") or "")
                    stop_reason = str(
                        event.get("stop_reason") or event.get("stopReason") or ""
                    )
                    budget = event.get("budget") or {}
                    if isinstance(budget, dict):
                        budget_kind = str(budget.get("kind") or budget.get("reason") or "")
                    if subtype:
                        raw_termination_reason = subtype
                    if isinstance(budget, dict) and budget.get("reason"):
                        raw_termination_reason = str(budget["reason"])
                    result_text = str(event.get("result") or "")
                    raw_stop = ""
                    if last_assistant_message is not None:
                        raw_stop = str(
                            last_assistant_message.get("rawStopReason")
                            or last_assistant_message.get("raw_stop_reason")
                            or ""
                        )
                    if (
                        raw_stop == "loopDetected"
                        or "loopDetected" in result_text
                        or "Stopped by the loop guard" in result_text
                        or "loop" in subtype.lower()
                    ):
                        loop_guard_triggered = True

        if not raw_termination_reason and stop_reason:
            raw_termination_reason = stop_reason
        if not raw_termination_reason:
            if metadata.get("exit_code") == 0:
                raw_termination_reason = "completed"
            elif assistant_messages == 0:
                raw_termination_reason = "startup_error"
            else:
                raw_termination_reason = f"nonzero_exit_{metadata.get('exit_code')}"

        termination_reason = self._normalize_termination(
            raw_reason=raw_termination_reason,
            stop_reason=stop_reason,
            budget_kind=budget_kind,
            exit_code=metadata.get("exit_code"),
            loop_guard_triggered=loop_guard_triggered,
        )
        wiretap_reminders = self._wiretap_loop_guard_reminders()
        loop_guard_reminders = (
            wiretap_reminders if wiretap_reminders is not None else loop_guard_reminders_jsonl
        )

        self._parsed = True
        total_in = input_tokens + cache_tokens + cache_write_tokens
        context.n_input_tokens = total_in
        context.n_cache_tokens = cache_tokens
        context.n_output_tokens = output_tokens
        context.cost_usd = cost if cost > 0 else None
        model, _fmt = self._effective_model()
        context.model_usage = {
            model: ModelUsage(
                n_input_tokens=total_in,
                n_cache_tokens=cache_tokens,
                n_output_tokens=output_tokens,
                cost_usd=cost if cost > 0 else None,
            )
        }
        diag = {
            "assistant_messages": assistant_messages,
            "tool_calls": tool_calls,
            "tool_calls_by_name": tool_calls_by_name,
            "tool_errors": tool_errors,
            "compactions": compactions,
            "loop_guard_triggered": loop_guard_triggered,
            "loop_guard_reminders": loop_guard_reminders,
            "termination_reason": termination_reason,
            "raw_termination_reason": raw_termination_reason,
            "stop_reason": stop_reason or None,
            "budget_kind": budget_kind or None,
            "uncached_input_tokens": input_tokens,
            "cache_read_tokens": cache_tokens,
            "cache_write_tokens": cache_write_tokens,
            "output_tokens": output_tokens,
            "cache_hit_ratio": (cache_tokens / total_in) if total_in > 0 else None,
            "last_result_event": last_result_event,
        }
        context.metadata = {
            **metadata,
            **{k: v for k, v in diag.items() if k != "last_result_event"},
        }

        (self.logs_dir / "diagnostics.json").write_text(
            json.dumps({**metadata, **diag}, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        trajectory = {
            "agent": "kiana",
            "model": model,
            "metadata": context.metadata,
            "messages": messages,
        }
        (self.logs_dir / "trajectory.json").write_text(
            json.dumps(trajectory, indent=2, ensure_ascii=False),
            encoding="utf-8",
        )
        return diag

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        if self._parsed:
            return
        jsonl_path = self._current_jsonl_path or (self.logs_dir / "kiana.jsonl")
        if not jsonl_path.is_file():
            if self._current_resume:
                # 续会话在启动前就失败时容器里还留着上一步的 trajectory.json；
                # 显式给空用量，避免 Harbor 回填上一步用量造成重复计算。
                context.model_usage = {}
            return
        model, fmt = self._effective_model()
        metadata = {
            "kiana_version": self.version(),
            "kiana_binary": str(self._binary),
            "kiana_binary_sha256": self._binary_sha256,
            "model_id": model,
            "api_format": fmt.value,
            "gateway": self._gateway_url(fmt),
            "permission_mode": self._permission_mode,
            "thinking": self._thinking,
            "eval_tier": self._eval_tier,
            "task_timeout_sec": self._task_timeout_metadata(),
            "max_turns": self._effective_max_turns(),
            "max_wall_clock_ms": str(self._effective_wall_clock_ms()),
            "max_cost_usd": self._max_cost_value(),
            "loop_guard_stop": self._effective_loop_guard_stop(),
        }
        diag = self._populate_from_logs(context, jsonl_path, metadata)
        stderr_path = self._current_stderr_path or (self.logs_dir / "kiana.stderr.log")
        self._record_step(
            context,
            diag,
            jsonl_name=jsonl_path.name,
            stderr_name=stderr_path.name,
            exit_code=None,
            resume=self._current_resume,
        )
        self._write_session_state()
