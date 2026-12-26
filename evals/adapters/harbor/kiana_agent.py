"""Harbor custom agent adapter for Kiana Native (Phase 1 upgraded).

Runs the real Kiana release binary inside the task container with explicit budget,
loop-guard, and optional wiretap tagging. Writes Harbor ATIF ``trajectory.json`` (validated with Harbor's own model),
preserves the legacy raw JSONL trajectory as ``kiana-trajectory.json``, keeps rich
per-tool/error diagnostics and token/cache breakdown, and allows Harbor's official
verifier to evaluate the workspace even when Kiana exits via budget/turn/loop cap.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import math
import os
import re
import shlex
import subprocess
import time
import urllib.parse
import uuid
from collections.abc import Mapping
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

try:
    from . import kiana_atif
except ImportError:
    _atif_path = Path(__file__).with_name("kiana_atif.py")
    _atif_spec = importlib.util.spec_from_file_location("kiana_atif", _atif_path)
    if _atif_spec is None or _atif_spec.loader is None:
        raise
    kiana_atif = importlib.util.module_from_spec(_atif_spec)
    _atif_spec.loader.exec_module(kiana_atif)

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

MCP_EXPOSURE_DIRECT = "direct"
MCP_SERVER_NAME_RE = re.compile(r"^[A-Za-z0-9_-]+$")
# 题目带 MCP 服务器时不能传 --no-extensions（会连 MCP 一起关掉），改用 settings
# 负向名单逐个关掉其他内建扩展，保留 mcp。
MCP_DISABLED_BUILTIN_EXTENSIONS = (
    "llama.cpp",
    "codemode",
    "tool-search",
    "ide-tools",
    "git-tools",
    "internal-docs",
)
# web-tools 是内联扩展，不在 builtin 扩展名单里，只能用工具名单排除。
MCP_EXCLUDED_TOOL_NAMES = ("web_search", "web_fetch")
MCP_STEP_METADATA_KEYS = (
    "mcp_exposure",
    "mcp_server_count",
    "mcp_tool_count",
    "mcp_only_tools",
)


class McpInfrastructureError(RuntimeError):
    """题目自带的 MCP 服务器无法按适配器要求启动或连接。"""


def _field(obj: Any, name: str, default: Any = None) -> Any:
    if isinstance(obj, Mapping):
        return obj.get(name, default)
    return getattr(obj, name, default)


def _sanitize_mcp_tool_name(raw: str) -> str:
    """按 Kiana 的 UTF-16 码元规则清洗 MCP 工具名。"""
    units = raw.encode("utf-16-le")
    out: list[str] = []
    for index in range(0, len(units), 2):
        unit = int.from_bytes(units[index : index + 2], "little")
        if (
            0x30 <= unit <= 0x39
            or 0x41 <= unit <= 0x5A
            or 0x61 <= unit <= 0x7A
            or unit == 0x5F
        ):
            out.append(chr(unit))
        else:
            out.append("_")
    return "".join(out)


def _visible_mcp_tool_name(server: str, tool: str) -> str:
    """按 Kiana 的 create_mcp_tool_name 规则计算模型看到的工具名。"""
    name = _sanitize_mcp_tool_name(f"mcp__{server}__{tool}")
    if len(name) <= 64:
        return name
    suffix = hashlib.sha256(f"{server}\0{tool}".encode("utf-8")).hexdigest()[:8]
    keep = 64 - len(suffix) - 1
    return f"{name[:keep]}_{suffix}"


def _parse_mcp_list_payload(stdout: str) -> dict[str, Any] | None:
    text = stdout.strip()
    if not text:
        return None
    try:
        payload = json.loads(text)
    except json.JSONDecodeError:
        start = text.find("{")
        end = text.rfind("}")
        if start == -1 or end <= start:
            return None
        try:
            payload = json.loads(text[start : end + 1])
        except json.JSONDecodeError:
            return None
    return payload if isinstance(payload, dict) else None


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

    capabilities = AgentCapabilities(
        base_url=True,
        resume=True,
        mcp_servers=True,
        mcp_http_headers=True,
        atif=True,
    )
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
        self._mcp_only_tools = os.environ.get("KIANA_MCP_ONLY_TOOLS", "0") == "1"
        if not hasattr(self, "_web_tools_disabled_by_policy"):
            self._web_tools_disabled_by_policy = False
        self._binary_sha256: str | None = None
        self._parsed = False
        self._step_index = 0
        self._current_jsonl_path: Path | None = None
        self._current_stderr_path: Path | None = None
        self._current_resume = False
        self._current_session_entries_path: Path | None = None
        self._current_subagent_paths: list[Path] = []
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

    def _mcp_server_configs(self) -> list[dict[str, Any]]:
        """把 Harbor 传入的 MCP 服务器校验并转换成 Kiana mcp.json 条目。"""
        raw_servers = getattr(self, "mcp_servers", None) or []
        configs: list[dict[str, Any]] = []
        seen: set[str] = set()
        for index, raw in enumerate(raw_servers):
            name = _field(raw, "name")
            if not isinstance(name, str) or not name:
                raise McpInfrastructureError(f"MCP server #{index} has no name")
            if not MCP_SERVER_NAME_RE.fullmatch(name):
                raise McpInfrastructureError(
                    f"MCP server name {name!r} is invalid; Kiana only accepts [A-Za-z0-9_-]+"
                )
            if name in seen:
                raise McpInfrastructureError(f"duplicate MCP server name {name!r}")
            seen.add(name)
            transport = _field(raw, "transport")
            if transport is None:
                transport = _field(raw, "type")
            if isinstance(transport, str):
                transport = transport.strip().lower()
            else:
                transport = None
            url = _field(raw, "url")
            command = _field(raw, "command")
            if not transport:
                if isinstance(command, str) and command:
                    transport = "stdio"
                elif isinstance(url, str) and url:
                    transport = "streamable-http"
                else:
                    raise McpInfrastructureError(
                        f"MCP server '{name}' has neither command nor url"
                    )
            if transport == "http":
                transport = "streamable-http"
            if transport == "sse":
                raise McpInfrastructureError(
                    f"MCP server '{name}' uses legacy sse transport; "
                    "Kiana only supports stdio and streamable-http"
                )
            if transport == "stdio":
                if not isinstance(command, str) or not command:
                    raise McpInfrastructureError(
                        f"MCP server '{name}' uses stdio but has no command"
                    )
                args = _field(raw, "args", []) or []
                if not isinstance(args, (list, tuple)) or any(
                    not isinstance(arg, str) for arg in args
                ):
                    raise McpInfrastructureError(
                        f"MCP server '{name}' args must be a list of strings"
                    )
                headers = _field(raw, "headers")
                if headers:
                    raise McpInfrastructureError(
                        f"MCP server '{name}' uses stdio and cannot carry HTTP headers"
                    )
                entry: dict[str, Any] = {
                    "type": "stdio",
                    "command": command,
                    "args": list(args),
                    "exposure": MCP_EXPOSURE_DIRECT,
                }
                env = _field(raw, "env")
                if env is not None:
                    if not isinstance(env, Mapping) or any(
                        not isinstance(key, str) or not isinstance(value, str)
                        for key, value in env.items()
                    ):
                        raise McpInfrastructureError(
                            f"MCP server '{name}' env must map strings to strings"
                        )
                    entry["env"] = dict(env)
                cwd = _field(raw, "cwd")
                if cwd is not None:
                    if not isinstance(cwd, str) or not cwd:
                        raise McpInfrastructureError(
                            f"MCP server '{name}' cwd must be a non-empty string"
                        )
                    entry["cwd"] = cwd
            elif transport == "streamable-http":
                if not isinstance(url, str) or not url:
                    raise McpInfrastructureError(
                        f"MCP server '{name}' uses streamable-http but has no url"
                    )
                parsed = urllib.parse.urlparse(url)
                if parsed.scheme not in ("http", "https") or not parsed.netloc:
                    raise McpInfrastructureError(
                        f"MCP server '{name}' url must be an http(s) URL"
                    )
                headers = _field(raw, "headers", {}) or {}
                if not isinstance(headers, Mapping) or any(
                    not isinstance(key, str) or not isinstance(value, str)
                    for key, value in headers.items()
                ):
                    raise McpInfrastructureError(
                        f"MCP server '{name}' headers must map strings to strings"
                    )
                entry = {
                    "type": "streamable-http",
                    "url": url,
                    "exposure": MCP_EXPOSURE_DIRECT,
                }
                if headers:
                    entry["headers"] = dict(headers)
            else:
                raise McpInfrastructureError(
                    f"MCP server '{name}' has unsupported transport {transport!r}"
                )
            configs.append({"name": name, "transport": transport, "entry": entry})
        return configs

    @staticmethod
    def _mcp_empty_summary(
        name: Any, transport: Any, *, error: str | None = None
    ) -> dict[str, Any]:
        return {
            "name": name if isinstance(name, str) else "",
            "transport": transport if isinstance(transport, str) else None,
            "state": "unknown",
            "exposure": None,
            "enabled": None,
            "tool_count": 0,
            "tools": [],
            "visible_tools": [],
            "error": error,
        }

    def _mcp_declared_summaries(self) -> list[dict[str, Any]]:
        raw_servers = getattr(self, "mcp_servers", None) or []
        summaries: list[dict[str, Any]] = []
        for raw in raw_servers:
            name = _field(raw, "name")
            transport = _field(raw, "transport")
            if transport is None:
                transport = _field(raw, "type")
            if isinstance(transport, str):
                transport = transport.strip().lower()
                if transport == "http":
                    transport = "streamable-http"
            else:
                transport = None
            summaries.append(self._mcp_empty_summary(name, transport))
        return summaries

    def _prepare_mcp_headers(self, configs: list[dict[str, Any]]) -> dict[str, str]:
        """把 Harbor 解析出的 HTTP 头环境变量引用写进 mcp.json 并返回注入环境。"""
        if not any(
            cfg["transport"] == "streamable-http" and cfg["entry"].get("headers")
            for cfg in configs
        ):
            return {}
        try:
            header_env = self.mcp_header_env
        except AttributeError:
            return {}
        except ValueError as exc:
            raise McpInfrastructureError(
                f"MCP header environment resolution failed: {exc}"
            ) from exc
        if header_env is None:
            return {}
        refs = getattr(header_env, "refs", None) or {}
        env = getattr(header_env, "env", None) or {}
        if isinstance(refs, Mapping):
            for cfg in configs:
                if cfg["transport"] != "streamable-http":
                    continue
                headers = cfg["entry"].get("headers")
                if not isinstance(headers, dict):
                    continue
                server_refs = refs.get(cfg["name"])
                if isinstance(server_refs, Mapping):
                    cfg["entry"]["headers"] = {
                        key: f"${{{server_refs[key]}}}"
                        if key in server_refs
                        else value
                        for key, value in headers.items()
                    }
        if not isinstance(env, Mapping):
            return {}
        return {str(key): str(value) for key, value in env.items()}

    def _mcp_metadata(
        self,
        summaries: list[dict[str, Any]],
        *,
        error: str | None = None,
    ) -> dict[str, Any]:
        metadata: dict[str, Any] = {
            "mcp_exposure": MCP_EXPOSURE_DIRECT,
            "mcp_server_count": len(summaries),
            "mcp_tool_count": sum(
                int(item.get("tool_count") or 0) for item in summaries
            ),
            "mcp_only_tools": bool(self._mcp_only_tools),
            "mcp_servers": summaries,
            "web_tools_disabled_by_policy": bool(
                getattr(self, "_web_tools_disabled_by_policy", False)
            ),
        }
        if error:
            metadata["mcp_error"] = error
        return metadata

    def _record_mcp_failure(
        self,
        context: AgentContext,
        summaries: list[dict[str, Any]],
        error: str,
    ) -> None:
        context.metadata = {
            "eval_tier": self._eval_tier,
            **self._mcp_metadata(summaries, error=error),
        }
        context.model_usage = {}
        self._parsed = True

    @staticmethod
    def _mcp_summary(
        config: dict[str, Any], report: Any
    ) -> dict[str, Any]:
        name = config["name"]
        if not isinstance(report, Mapping):
            return {
                "name": name,
                "transport": config["transport"],
                "state": "unknown",
                "exposure": None,
                "enabled": None,
                "tool_count": 0,
                "tools": [],
                "visible_tools": [],
                "error": "missing from mcp list output",
            }
        raw_tools = report.get("tools")
        tools = (
            [item for item in raw_tools if isinstance(item, str)]
            if isinstance(raw_tools, list)
            else []
        )
        return {
            "name": name,
            "transport": config["transport"],
            "state": report.get("state"),
            "exposure": report.get("exposure"),
            "enabled": report.get("enabled"),
            "tool_count": len(tools),
            "tools": tools,
            "visible_tools": [_visible_mcp_tool_name(name, tool) for tool in tools],
            "error": report.get("error"),
        }

    def _write_mcp_preflight_log(self, result: Any, error: str | None) -> None:
        if result is None:
            text = f"error={error}\n"
        else:
            text = (
                f"return_code={getattr(result, 'return_code', None)}\n"
                f"stdout=\n{getattr(result, 'stdout', '')}\n"
                f"stderr=\n{getattr(result, 'stderr', '')}\n"
            )
            if error:
                text += f"error={error}\n"
        try:
            (self.logs_dir / "adapter-mcp-preflight.log").write_text(
                text, encoding="utf-8"
            )
        except OSError:
            pass

    async def _preflight_mcp(
        self,
        environment: BaseEnvironment,
        container_kiana_home: Path,
        agent_env: dict[str, str],
        configs: list[dict[str, Any]],
    ) -> tuple[list[dict[str, Any]], str | None]:
        """真实连接每个 MCP 服务器；失败时不进入主运行。"""
        command = (
            f"KIANA_CODING_AGENT_DIR={shlex.quote(str(container_kiana_home))} "
            f"{shlex.quote(REMOTE_BINARY)} mcp list --json"
        )
        try:
            result = await environment.exec(command, env=agent_env, timeout_sec=120)
        except Exception as exc:
            error = f"MCP preflight command failed to run: {exc}"
            self._write_mcp_preflight_log(None, error)
            summaries = [
                {
                    **self._mcp_empty_summary(cfg["name"], cfg["transport"]),
                    "error": error,
                }
                for cfg in configs
            ]
            return summaries, error

        errors: list[str] = []
        payload = _parse_mcp_list_payload(result.stdout or "")
        reports: dict[str, Mapping[str, Any]] = {}
        if payload is None:
            detail = (result.stderr or result.stdout or "").strip()[-500:]
            errors.append(f"MCP preflight did not return JSON: {detail}")
        else:
            raw_servers = payload.get("servers")
            if isinstance(raw_servers, list):
                for item in raw_servers:
                    if isinstance(item, Mapping) and isinstance(item.get("name"), str):
                        reports[item["name"]] = item
            else:
                errors.append("MCP preflight JSON has no servers list")
            raw_errors = payload.get("errors")
            if raw_errors:
                if isinstance(raw_errors, list):
                    errors.append(
                        "MCP preflight reported errors: "
                        + "; ".join(str(item) for item in raw_errors)
                    )
                else:
                    errors.append(f"MCP preflight reported errors: {raw_errors}")

        expected_names = [cfg["name"] for cfg in configs]
        for name in expected_names:
            if name not in reports:
                errors.append(f"MCP server '{name}' is missing from mcp list output")
        for name in reports:
            if name not in expected_names:
                errors.append(f"unexpected MCP server '{name}' in mcp list output")

        summaries: list[dict[str, Any]] = []
        for cfg in configs:
            report = reports.get(cfg["name"])
            summaries.append(self._mcp_summary(cfg, report))
            if report is None:
                continue
            state = report.get("state")
            if state != "connected":
                detail = report.get("error")
                message = f"MCP server '{cfg['name']}' did not connect (state={state!r})"
                if detail:
                    message += f": {detail}"
                errors.append(message)
            if report.get("enabled") is False:
                errors.append(f"MCP server '{cfg['name']}' is disabled")
            exposure = report.get("exposure")
            if exposure != MCP_EXPOSURE_DIRECT:
                errors.append(
                    f"MCP server '{cfg['name']}' exposure is {exposure!r}, "
                    f"expected '{MCP_EXPOSURE_DIRECT}'"
                )
            tool_exposure = report.get("toolExposure")
            if isinstance(tool_exposure, Mapping):
                for tool_name, value in tool_exposure.items():
                    if value != MCP_EXPOSURE_DIRECT:
                        errors.append(
                            f"MCP tool '{tool_name}' on server '{cfg['name']}' exposure is "
                            f"{value!r}, expected '{MCP_EXPOSURE_DIRECT}'"
                        )
            tools = report.get("tools")
            if not isinstance(tools, list) or any(
                not isinstance(item, str) for item in tools
            ):
                errors.append(f"MCP server '{cfg['name']}' tools list is malformed")
        if result.return_code != 0 and not errors:
            errors.append(f"MCP preflight exited with code {result.return_code}")
        error = "; ".join(errors) if errors else None
        self._write_mcp_preflight_log(result, error)
        return summaries, error

    def _run_settings(self, mcp_configs: list[dict[str, Any]]) -> dict[str, Any] | None:
        settings: dict[str, Any] = {}
        if self._eval_tier == "task":
            settings.update(self._task_loop_guard_settings())
        if mcp_configs:
            settings["extensions"] = [
                f"-builtin:{name}" for name in MCP_DISABLED_BUILTIN_EXTENSIONS
            ]
        return settings or None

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
    async def set_web_tools_disabled(
        self, disabled: bool, environment: BaseEnvironment
    ) -> None:
        """记录 Harbor 的联网工具策略；带 MCP 时联网工具已从工具名单排除。"""
        self._web_tools_disabled_by_policy = bool(disabled)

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

        mcp_configs: list[dict[str, Any]] = []
        mcp_header_env: dict[str, str] = {}
        try:
            mcp_configs = self._mcp_server_configs()
            mcp_header_env = self._prepare_mcp_headers(mcp_configs)
        except McpInfrastructureError as exc:
            self._record_mcp_failure(context, self._mcp_declared_summaries(), str(exc))
            raise

        instruction_path = self.logs_dir / "instruction.md"
        instruction_path.write_text(instruction, encoding="utf-8")
        remote_instruction = container_agent_dir / "instruction.md"
        await environment.upload_file(str(instruction_path), str(remote_instruction))

        models, key_env = self._models_json()
        models_path = host_kiana_home / "models.json"
        models_path.write_text(json.dumps(models, indent=2), encoding="utf-8")
        remote_models = container_kiana_home / "models.json"
        await environment.upload_file(str(models_path), str(remote_models))

        if mcp_configs:
            mcp_payload = {
                "mcpServers": {cfg["name"]: cfg["entry"] for cfg in mcp_configs}
            }
            mcp_path = host_kiana_home / "mcp.json"
            mcp_path.write_text(
                json.dumps(mcp_payload, indent=2, ensure_ascii=False) + "\n",
                encoding="utf-8",
            )
            await environment.upload_file(
                str(mcp_path), str(container_kiana_home / "mcp.json")
            )

        settings = self._run_settings(mcp_configs)
        if settings is not None:
            settings_path = host_kiana_home / "settings.json"
            settings_path.write_text(
                json.dumps(settings, indent=2) + "\n",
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
        for name, value in mcp_header_env.items():
            agent_env.setdefault(name, value)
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

        mcp_summaries: list[dict[str, Any]] = []
        if mcp_configs:
            mcp_summaries, mcp_error = await self._preflight_mcp(
                environment, container_kiana_home, agent_env, mcp_configs
            )
            if mcp_error:
                self._record_mcp_failure(context, mcp_summaries, mcp_error)
                raise McpInfrastructureError(mcp_error)

        if mcp_configs:
            cli_flags = [
                f"--provider harbor",
                f"--model {shlex.quote(model)}",
                f"--permission-mode {shlex.quote(self._permission_mode)}",
                "--no-skills --no-context-files --offline",
                f"--exclude-tools {shlex.quote(','.join(MCP_EXCLUDED_TOOL_NAMES))}",
                "--mode json",
                f"--session-id {shlex.quote(session_id)}",
                f"--session-dir {shlex.quote(session_dir)}",
            ]
            if self._mcp_only_tools:
                cli_flags.append("--no-builtin-tools")
        else:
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
        await self._collect_session_files(
            environment, session_dir, container_kiana_home, session_id
        )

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
        if mcp_configs:
            metadata.update(self._mcp_metadata(mcp_summaries))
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
        # 每步都上传当前诊断/轨迹/会话状态；resume 时容器里还留着上一步的同名文件，
        # 先覆盖掉，避免 Harbor 随后下载整个 agent 目录时用旧文件覆盖。
        await self._upload_session_artifacts(environment, container_agent_dir)
        if resume:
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

    async def _collect_session_files(
        self,
        environment: BaseEnvironment,
        session_dir: str,
        container_kiana_home: Any,
        session_id: str,
    ) -> None:
        """把容器里的持久化主会话和 Work/子代理会话 JSONL 拉回 host 供 ATIF 转换。"""
        self._current_session_entries_path = None
        self._current_subagent_paths = []
        session_root = str(session_dir).rstrip("/")
        continuity_root = str(container_kiana_home / "continuity").rstrip("/")
        command = (
            f"find {shlex.quote(session_root)} {shlex.quote(continuity_root)} "
            "-type f -name '*.jsonl' -print 2>/dev/null"
        )
        try:
            listed = await environment.exec(command, timeout_sec=60)
        except Exception:
            return
        downloaded: list[Path] = []
        seen: set[str] = set()
        for raw in (listed.stdout or "").splitlines():
            remote = raw.strip()
            if not remote or remote in seen or not remote.endswith(".jsonl"):
                continue
            seen.add(remote)
            if remote.startswith(session_root + "/"):
                relative = remote[len(session_root) + 1 :]
                local = self.logs_dir / "sessions" / relative
            elif remote.startswith(continuity_root + "/"):
                relative = remote[len(continuity_root) + 1 :]
                local = self.logs_dir / "continuity" / relative
            else:
                local = self.logs_dir / "sessions" / Path(remote).name
            try:
                local.parent.mkdir(parents=True, exist_ok=True)
                await environment.download_file(remote, str(local))
            except Exception:
                continue
            if local.is_file():
                downloaded.append(local)
        main_path, subagent_paths = self._classify_session_files(downloaded, session_id)
        self._current_session_entries_path = main_path
        self._current_subagent_paths = subagent_paths

    @staticmethod
    def _classify_session_files(
        paths: list[Path], session_id: str | None
    ) -> tuple[Path | None, list[Path]]:
        main_path: Path | None = None
        subagents: list[Path] = []
        for path in paths:
            if not kiana_atif.has_persisted_entries(path):
                continue
            header = kiana_atif.read_session_header(path)
            link = kiana_atif._read_subagent_link(path)
            header_id = header.get("id") or header.get("session_id")
            parent_id = (
                header.get("parentSession")
                or header.get("parent_session")
                or link.get("parentSessionId")
            )
            if parent_id and session_id and str(parent_id) == str(session_id):
                subagents.append(path)
            elif header_id and session_id and str(header_id) == str(session_id):
                if main_path is None:
                    main_path = path
        return main_path, subagents

    def _local_session_inputs(self) -> tuple[Path | None, list[Path]]:
        if self._current_session_entries_path is not None or self._current_subagent_paths:
            return self._current_session_entries_path, list(self._current_subagent_paths)
        candidates: list[Path] = []
        for root in (self.logs_dir / "sessions", self.logs_dir / "continuity"):
            if root.is_dir():
                candidates.extend(sorted(root.rglob("*.jsonl")))
        return self._classify_session_files(candidates, self._session_id)

    async def _upload_session_artifacts(
        self, environment: BaseEnvironment, container_agent_dir: Any
    ) -> None:
        names = (
            "diagnostics.json",
            "trajectory.json",
            "kiana-trajectory.json",
            "session.json",
        )
        uploads: list[tuple[Path, Any]] = []
        for name in names:
            local = self.logs_dir / name
            if local.is_file():
                uploads.append((local, container_agent_dir / name))
        subagents_dir = self.logs_dir / "subagents"
        if subagents_dir.is_dir():
            for local in sorted(subagents_dir.rglob("*.json")):
                relative = local.relative_to(self.logs_dir)
                uploads.append((local, container_agent_dir / relative))
        for local, remote in uploads:
            try:
                await environment.upload_file(str(local), str(remote))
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
        for key in MCP_STEP_METADATA_KEYS:
            if key in context.metadata:
                record[key] = context.metadata[key]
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
        if self._session_steps:
            latest = self._session_steps[-1]
            for key in MCP_STEP_METADATA_KEYS:
                if key in latest:
                    state[key] = latest[key]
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
            "cost_usd": round(cost, 12),
            "cache_hit_ratio": (cache_tokens / total_in) if total_in > 0 else None,
            "last_result_event": last_result_event,
        }
        context.metadata = {
            **metadata,
            **{k: v for k, v in diag.items() if k != "last_result_event"},
        }

        diagnostics_payload = {**metadata, **diag}
        (self.logs_dir / "diagnostics.json").write_text(
            json.dumps(diagnostics_payload, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        legacy_trajectory = {
            "agent": "kiana",
            "model": model,
            "metadata": context.metadata,
            "messages": messages,
        }
        (self.logs_dir / "kiana-trajectory.json").write_text(
            json.dumps(legacy_trajectory, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        self._write_atif_trajectory(
            jsonl_path=jsonl_path,
            model=model,
            diagnostics_payload=diagnostics_payload,
            current_usage={
                "prompt_tokens": input_tokens + cache_tokens + cache_write_tokens,
                "completion_tokens": output_tokens,
                "cached_tokens": cache_tokens,
                "cost_usd": round(cost, 12),
            },
        )
        return diag

    def _write_atif_trajectory(
        self,
        *,
        jsonl_path: Path,
        model: str,
        diagnostics_payload: dict[str, Any],
        current_usage: dict[str, Any],
    ) -> None:
        run_paths: list[Path] = []
        run_metadata: list[dict[str, Any]] = []
        seen: set[Path] = set()
        for record in self._session_steps:
            name = record.get("jsonl")
            if not isinstance(name, str) or not name:
                continue
            path = self.logs_dir / name
            if not path.is_file() or path.resolve() in seen:
                continue
            seen.add(path.resolve())
            run_paths.append(path)
            run_metadata.append(
                {
                    "run_index": int(record.get("step") or len(run_paths)),
                    "jsonl": name,
                    "resume": bool(record.get("resume")),
                }
            )
        if jsonl_path.is_file() and jsonl_path.resolve() not in seen:
            run_paths.append(jsonl_path)
            run_metadata.append(
                {
                    "run_index": int(self._step_index or (len(run_paths) + 1)),
                    "jsonl": jsonl_path.name,
                    "resume": bool(self._current_resume),
                }
            )
        totals = {
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "cached_tokens": 0,
            "cost_usd": 0.0,
        }
        for record in self._session_steps:
            usage = record.get("usage") or {}
            totals["prompt_tokens"] += int(usage.get("n_input_tokens") or 0)
            totals["completion_tokens"] += int(usage.get("n_output_tokens") or 0)
            totals["cached_tokens"] += int(usage.get("n_cache_tokens") or 0)
            totals["cost_usd"] += float(usage.get("cost_usd") or 0.0)
        totals["prompt_tokens"] += int(current_usage.get("prompt_tokens") or 0)
        totals["completion_tokens"] += int(current_usage.get("completion_tokens") or 0)
        totals["cached_tokens"] += int(current_usage.get("cached_tokens") or 0)
        totals["cost_usd"] = round(
            totals["cost_usd"] + float(current_usage.get("cost_usd") or 0.0), 12
        )
        session_entries_path, subagent_paths = self._local_session_inputs()
        trajectory = kiana_atif.build_trajectory(
            run_paths,
            session_entries_path=session_entries_path,
            subagent_paths=subagent_paths,
            diagnostics=diagnostics_payload,
            totals=totals,
            agent_version=str(diagnostics_payload.get("kiana_version") or "unknown"),
            model_name=model,
            session_id=self._session_id,
            session_dir=self._session_dir,
            run_metadata=run_metadata,
            source_label=jsonl_path.name,
        )
        kiana_atif.write_bundle(trajectory, self.logs_dir / "trajectory.json")

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        if self._parsed:
            return
        jsonl_path = self._current_jsonl_path or (self.logs_dir / "kiana.jsonl")
        if not jsonl_path.is_file():
            if self._current_resume:
                # 续会话在启动前就失败时容器里还留着上一步的 trajectory.json /
                # kiana-trajectory.json；显式给空用量，避免 Harbor 回填上一步用量。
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
        if getattr(self, "mcp_servers", None):
            metadata.update(self._mcp_metadata(self._mcp_declared_summaries()))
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
