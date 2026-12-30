"""Kiana 轨迹转 Harbor ATIF 的假模型验收测试。

覆盖 #485 的六条验收：
1. 3 个工具调用 + 1 次压缩的假运行通过 ATIF 校验；
2. token 和花费与 diagnostics.json 一致；
3. 两个执行者的 Work 运行，主轨迹和两份子轨迹互相能找到；
4. JSONL 最后一行写坏时前面步骤仍导出并标成不完整；
5. 输出符合 Harbor 查看器读取的 trajectory.json 结构；
6. 独立补转脚本 convert_trajectory.py 能转换已有结果。
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import types
import unittest
from enum import Enum
from pathlib import Path, PurePosixPath
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
ADAPTER_DIR = ROOT / "evals" / "adapters" / "harbor"
ADAPTER_PATH = ADAPTER_DIR / "kiana_agent.py"
CONVERT_SCRIPT = ROOT / "evals" / "tools" / "convert_trajectory.py"
if str(ADAPTER_DIR) not in sys.path:
    sys.path.insert(0, str(ADAPTER_DIR))

import kiana_atif  # noqa: E402


def _stub_harbor_modules() -> dict[str, types.ModuleType]:
    class ModelApiFormat(str, Enum):
        ANTHROPIC_MESSAGES = "anthropic-messages"
        OPENAI_CHAT_COMPLETIONS = "openai-chat-completions"

    class TaskOS(str, Enum):
        LINUX = "linux"
        WINDOWS = "windows"

    class ModelConnectionSpec:
        def __init__(self, **kwargs):
            self.__dict__.update(kwargs)

    class ProviderAccess:
        def __init__(self, **kwargs):
            self.__dict__.update(kwargs)

    class AgentCapabilities:
        def __init__(self, **kwargs):
            self.__dict__.update(kwargs)

    class AgentContext:
        def __init__(self):
            self.n_input_tokens = 0
            self.n_cache_tokens = 0
            self.n_output_tokens = 0
            self.cost_usd = None
            self.model_usage = None
            self.metadata = {}

    class ModelUsage:
        def __init__(
            self,
            n_input_tokens=0,
            n_cache_tokens=0,
            n_output_tokens=0,
            cost_usd=None,
        ):
            self.n_input_tokens = n_input_tokens
            self.n_cache_tokens = n_cache_tokens
            self.n_output_tokens = n_output_tokens
            self.cost_usd = cost_usd

    class EnvironmentPaths:
        @classmethod
        def for_os(cls, os):
            return types.SimpleNamespace(agent_dir=PurePosixPath("/logs/agent"))

    class BaseEnvironment:
        pass

    class BaseAgent:
        def __init__(self, logs_dir, model_name=None, **kwargs):
            self.logs_dir = Path(logs_dir)
            self.model_name = model_name
            self.extra_env = {}
            self.mcp_servers = list(kwargs.get("mcp_servers") or [])
            self._web_tools_disabled_by_policy = False
            self.model_connection = types.SimpleNamespace(
                model_id="test-model",
                model_api_format=ModelApiFormat.ANTHROPIC_MESSAGES,
                execution_base_url="http://gateway.test",
                env={},
                api_key="test-key",
            )

        async def resume(self, instruction, environment, context):
            raise NotImplementedError

    modules: dict[str, types.ModuleType] = {}

    def add(name: str, **attrs):
        module = types.ModuleType(name)
        for key, value in attrs.items():
            setattr(module, key, value)
        modules[name] = module
        return module

    for package in (
        "harbor",
        "harbor.agents",
        "harbor.environments",
        "harbor.models",
        "harbor.models.agent",
        "harbor.models.task",
        "harbor.models.trial",
    ):
        module = add(package)
        module.__path__ = []

    add(
        "harbor.agents.agent_auth_resolution",
        ModelConnectionSpec=ModelConnectionSpec,
        ProviderAccess=ProviderAccess,
    )
    add("harbor.agents.base", BaseAgent=BaseAgent)
    add("harbor.agents.capabilities", AgentCapabilities=AgentCapabilities)
    add("harbor.environments.base", BaseEnvironment=BaseEnvironment)
    add(
        "harbor.models.agent.context",
        AgentContext=AgentContext,
        ModelUsage=ModelUsage,
    )
    add("harbor.models.model_api_format", ModelApiFormat=ModelApiFormat)
    add("harbor.models.task.config", TaskOS=TaskOS)
    add("harbor.models.trial.paths", EnvironmentPaths=EnvironmentPaths)
    return modules


def _load_adapter():
    stubs = _stub_harbor_modules()
    with patch.dict(sys.modules, stubs):
        spec = importlib.util.spec_from_file_location(
            "test_kiana_atif_kiana_agent", ADAPTER_PATH
        )
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


kiana_agent = _load_adapter()


def _write_jsonl(path: Path, entries: list, *, broken_tail: str | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    lines = [json.dumps(entry, ensure_ascii=False) for entry in entries]
    if broken_tail is not None:
        lines.append(broken_tail)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def _usage(
    input_tokens: int,
    output_tokens: int,
    cache_read: int = 0,
    cache_write: int = 0,
    cost: float = 0.0,
) -> dict:
    return {
        "input": input_tokens,
        "output": output_tokens,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": input_tokens + output_tokens + cache_read + cache_write,
        "cost": {"total": cost},
    }


def _session_header(session_id: str, *, parent: str | None = None) -> dict:
    header = {
        "type": "session",
        "version": 3,
        "id": session_id,
        "timestamp": "2026-01-01T00:00:00.000Z",
        "cwd": "/app",
    }
    if parent:
        header["parentSession"] = parent
    return header


def _message_entry(
    entry_id: str,
    parent_id: str | None,
    timestamp: str,
    message: dict,
) -> dict:
    return {
        "type": "message",
        "id": entry_id,
        "parentId": parent_id,
        "timestamp": timestamp,
        "message": message,
    }


def _assistant_message(
    content: list,
    *,
    timestamp: int,
    usage: dict | None = None,
    model: str = "test-model",
    stop_reason: str = "toolUse",
) -> dict:
    message = {
        "role": "assistant",
        "content": content,
        "api": "anthropic",
        "provider": "harbor",
        "model": model,
        "stopReason": stop_reason,
        "timestamp": timestamp,
    }
    if usage is not None:
        message["usage"] = usage
    return message


def _user_message(text: str, timestamp: int) -> dict:
    return {
        "role": "user",
        "content": [{"type": "text", "text": text}],
        "timestamp": timestamp,
    }


def _tool_result_message(
    call_id: str,
    tool_name: str,
    text: str,
    *,
    timestamp: int,
    is_error: bool = False,
    details: dict | None = None,
) -> dict:
    message = {
        "role": "toolResult",
        "toolCallId": call_id,
        "toolName": tool_name,
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
        "timestamp": timestamp,
    }
    if details is not None:
        message["details"] = details
    return message


def _tools_and_compaction_cli_events(session_id: str) -> tuple[list[dict], list[dict], dict]:
    """3 个工具调用 + 1 次压缩的假 CLI 事件流、持久化条目和 diagnostics。"""

    t0 = 1_700_000_000_000
    calls = [
        ("call-1", "read", {"path": "a.txt"}, "file content", False, 12),
        ("call-2", "grep", {"pattern": "needle"}, "grep failed: bad regex", True, 8),
        ("call-3", "bash", {"command": "echo hi"}, "hi", False, 25),
    ]
    assistant_content = [{"type": "text", "text": "working"}]
    for call_id, name, arguments, _text, _error, _duration in calls:
        assistant_content.append(
            {
                "type": "tool_call",
                "id": call_id,
                "name": name,
                "arguments": arguments,
            }
        )
    assistant1 = _assistant_message(
        assistant_content,
        timestamp=t0 + 1_000,
        usage=_usage(100, 20, cache_read=10, cache_write=5, cost=0.01),
    )
    assistant2 = _assistant_message(
        [{"type": "text", "text": "after compaction"}],
        timestamp=t0 + 9_000,
        usage=_usage(50, 10, cache_read=20, cache_write=0, cost=0.02),
        stop_reason="endTurn",
    )
    user1 = _user_message("do three things", t0)

    events: list[dict] = [
        {"type": "session", **_session_header(session_id)},
        {"type": "message_end", "message": user1},
    ]
    for call_id, name, arguments, _text, _error, _duration in calls:
        events.append(
            {
                "type": "tool_execution_start",
                "toolCallId": call_id,
                "toolName": name,
                "args": arguments,
            }
        )
    events.append({"type": "message_end", "message": assistant1})
    for call_id, name, _arguments, text, is_error, duration in calls:
        events.append(
            {
                "type": "tool_execution_end",
                "toolCallId": call_id,
                "toolName": name,
                "result": {"content": [{"type": "text", "text": text}]},
                "isError": is_error,
                "durationMs": duration,
            }
        )
        events.append(
            {
                "type": "message_end",
                "message": _tool_result_message(
                    call_id,
                    name,
                    text,
                    timestamp=t0 + 2_000,
                    is_error=is_error,
                ),
            }
        )
    events.extend(
        [
            {"type": "compaction_start", "reason": "threshold"},
            {
                "type": "compaction_end",
                "reason": "threshold",
                "aborted": False,
                "willRetry": False,
                "result": {
                    "summary": "compacted summary",
                    "firstKeptEntryId": "entry-user",
                    "tokensBefore": 500,
                    "estimatedTokensAfter": 120,
                },
            },
            {"type": "message_end", "message": assistant2},
            {
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "result": "after compaction",
                "session_id": session_id,
                "total_cost_usd": 0.03,
                "stop_reason": "end_turn",
            },
        ]
    )

    entries: list[dict] = [_session_header(session_id)]
    entries.append(
        _message_entry("entry-user", None, "2026-01-01T00:00:00.000Z", user1)
    )
    entries.append(
        _message_entry("entry-assistant-1", "entry-user", "2026-01-01T00:00:01.000Z", assistant1)
    )
    parent_id = "entry-assistant-1"
    for index, (call_id, name, _arguments, text, is_error, _duration) in enumerate(calls):
        entry_id = f"entry-tool-{index + 1}"
        entries.append(
            _message_entry(
                entry_id,
                parent_id,
                "2026-01-01T00:00:02.000Z",
                _tool_result_message(
                    call_id, name, text, timestamp=t0 + 2_000, is_error=is_error
                ),
            )
        )
        parent_id = entry_id
    # 压缩保留 entry-user 到压缩条目前的条目；entry-user 也是被复制进新上下文的一条。
    entries.append(
        {
            "type": "compaction",
            "id": "entry-compaction",
            "parentId": parent_id,
            "timestamp": "2026-01-01T00:00:08.000Z",
            "summary": "compacted summary",
            "firstKeptEntryId": "entry-user",
            "tokensBefore": 500,
            "details": {"keptUserEntryIds": ["entry-user"]},
        }
    )
    entries.append(
        _message_entry(
            "entry-assistant-2",
            "entry-compaction",
            "2026-01-01T00:00:09.000Z",
            assistant2,
        )
    )

    diagnostics = {
        "kiana_version": "test 0.1",
        "uncached_input_tokens": 150,
        "cache_read_tokens": 30,
        "cache_write_tokens": 5,
        "output_tokens": 30,
        "cost_usd": 0.03,
        "assistant_messages": 2,
        "tool_calls": 3,
        "compactions": 1,
    }
    return events, entries, diagnostics


def _work_parent_fixture(session_id: str) -> tuple[list[dict], list[dict], list[tuple[str, list[dict]]]]:
    """Work 父会话和两个执行者子会话的持久化条目与 CLI 事件。"""

    t0 = 1_700_000_100_000
    user1 = _user_message("delegate two work tasks", t0)
    assistant1 = _assistant_message(
        [
            {"type": "text", "text": "delegating"},
            {
                "type": "tool_call",
                "id": "call-a",
                "name": "task",
                "arguments": {"agent": "executor-a", "prompt": "task a"},
            },
            {
                "type": "tool_call",
                "id": "call-b",
                "name": "task",
                "arguments": {"agent": "executor-b", "prompt": "task b"},
            },
        ],
        timestamp=t0 + 1_000,
        usage=_usage(100, 20, cost=0.01),
    )
    details_a = {
        "workId": "work-a",
        "runId": "run-a",
        "generation": 1,
        "status": "completed",
        "terminal": True,
        "agent": "executor-a",
        "description": "task a",
        "parentTurnId": "turn-1",
        "sessionFile": "/logs/agent/kiana/continuity/work/worker-transcripts/child-a.jsonl",
        "persisted": True,
        "isolation": "worktree",
    }
    details_b = {
        "workId": "work-b",
        "runId": "run-b",
        "generation": 1,
        "status": "completed",
        "terminal": True,
        "agent": "executor-b",
        "description": "task b",
        "parentTurnId": "turn-1",
        "sessionFile": "/logs/agent/kiana/continuity/work/worker-transcripts/child-b.jsonl",
        "persisted": True,
        "isolation": "worktree",
    }
    result_a = _tool_result_message(
        "call-a", "task", "a done", timestamp=t0 + 2_000, details=details_a
    )
    result_b = _tool_result_message(
        "call-b", "task", "b done", timestamp=t0 + 3_000, details=details_b
    )
    assistant2 = _assistant_message(
        [{"type": "text", "text": "all done"}],
        timestamp=t0 + 4_000,
        usage=_usage(30, 10, cost=0.005),
        stop_reason="endTurn",
    )

    entries: list[dict] = [_session_header(session_id)]
    entries.append(_message_entry("p-user", None, "2026-01-01T00:00:00.000Z", user1))
    entries.append(
        _message_entry("p-assistant-1", "p-user", "2026-01-01T00:00:01.000Z", assistant1)
    )
    entries.append(
        _message_entry("p-tool-a", "p-assistant-1", "2026-01-01T00:00:02.000Z", result_a)
    )
    entries.append(
        _message_entry("p-tool-b", "p-tool-a", "2026-01-01T00:00:03.000Z", result_b)
    )
    entries.append(
        {
            "type": "custom",
            "id": "p-spawn-a",
            "parentId": "p-assistant-1",
            "timestamp": "2026-01-01T00:00:01.500Z",
            "customType": "kiana.subagent.spawned",
            "data": {
                "parentSessionId": session_id,
                "childSessionId": "child-a",
                "sidechainId": "side-a",
                "agent": "executor-a",
                "depth": 1,
                "createdAtMs": t0 + 1_500,
            },
        }
    )
    entries.append(
        _message_entry("p-assistant-2", "p-tool-b", "2026-01-01T00:00:04.000Z", assistant2)
    )

    cli_events: list[dict] = [
        {"type": "session", **_session_header(session_id)},
        {"type": "message_end", "message": user1},
        {
            "type": "tool_execution_start",
            "toolCallId": "call-a",
            "toolName": "task",
            "args": {"agent": "executor-a", "prompt": "task a"},
        },
        {
            "type": "tool_execution_start",
            "toolCallId": "call-b",
            "toolName": "task",
            "args": {"agent": "executor-b", "prompt": "task b"},
        },
        {"type": "message_end", "message": assistant1},
        {
            "type": "tool_execution_end",
            "toolCallId": "call-a",
            "toolName": "task",
            "result": {"content": [{"type": "text", "text": "a done"}]},
            "isError": False,
            "durationMs": 10,
        },
        {
            "type": "tool_execution_end",
            "toolCallId": "call-b",
            "toolName": "task",
            "result": {"content": [{"type": "text", "text": "b done"}]},
            "isError": False,
            "durationMs": 20,
        },
        {"type": "message_end", "message": result_a},
        {"type": "message_end", "message": result_b},
        {"type": "message_end", "message": assistant2},
        {
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "result": "all done",
            "session_id": session_id,
            "total_cost_usd": 0.015,
            "stop_reason": "end_turn",
        },
    ]

    child_a = [
        _session_header("child-a", parent=session_id),
        {
            "type": "custom",
            "id": "link-a",
            "parentId": None,
            "timestamp": "2026-01-01T00:00:01.500Z",
            "customType": "kiana.subagent.link",
            "data": {
                "parentSessionId": session_id,
                "childSessionId": "child-a",
                "sidechainId": "side-a",
                "agent": "executor-a",
                "depth": 1,
                "createdAtMs": t0 + 1_500,
            },
        },
        _message_entry(
            "ca-user",
            "link-a",
            "2026-01-01T00:00:01.600Z",
            _user_message("task a", t0 + 1_600),
        ),
        _message_entry(
            "ca-assistant",
            "ca-user",
            "2026-01-01T00:00:02.000Z",
            _assistant_message(
                [{"type": "text", "text": "a done"}],
                timestamp=t0 + 2_000,
                usage=_usage(30, 10, cost=0.005),
                stop_reason="endTurn",
            ),
        ),
    ]
    child_b = [
        _session_header("child-b", parent=session_id),
        {
            "type": "custom",
            "id": "link-b",
            "parentId": None,
            "timestamp": "2026-01-01T00:00:01.500Z",
            "customType": "kiana.subagent.link",
            "data": {
                "parentSessionId": session_id,
                "childSessionId": "child-b",
                "sidechainId": "side-b",
                "agent": "executor-b",
                "depth": 1,
                "createdAtMs": t0 + 1_500,
            },
        },
        _message_entry(
            "cb-user",
            "link-b",
            "2026-01-01T00:00:01.700Z",
            _user_message("task b", t0 + 1_700),
        ),
        _message_entry(
            "cb-assistant",
            "cb-user",
            "2026-01-01T00:00:03.000Z",
            _assistant_message(
                [{"type": "text", "text": "b done"}],
                timestamp=t0 + 3_000,
                usage=_usage(40, 15, cost=0.007),
                stop_reason="endTurn",
            ),
        ),
    ]
    diagnostics = {
        "uncached_input_tokens": 130,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "output_tokens": 30,
        "cost_usd": 0.015,
    }
    return entries, cli_events, [("child-a", child_a), ("child-b", child_b)], diagnostics


class FakeKianaEnvironment:
    """假容器：写入 CLI JSONL、持久化会话和 Work 子会话文件，支持 find/download。"""

    def __init__(self, scenario: str):
        self.os = kiana_agent.TaskOS.LINUX
        self.scenario = scenario
        self.files: dict[str, bytes] = {
            "/logs/agent/ca-certificates.crt": b"ca",
        }
        self.dirs = {"/logs/agent", "/logs/agent/kiana", "/logs/agent/sessions"}
        self.commands: list[str] = []

    async def upload_file(self, source_path: str, target_path: str) -> None:
        self.files[target_path] = Path(source_path).read_bytes()

    async def download_file(self, source_path: str, target_path: str) -> None:
        if source_path not in self.files:
            raise FileNotFoundError(source_path)
        target = Path(target_path)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(self.files[source_path])

    def find_session_files(self, session_id: str) -> list[str]:
        return sorted(
            path
            for path, data in self.files.items()
            if path.startswith("/logs/agent/sessions/")
            and path.endswith(".jsonl")
            and (
                session_id in path
                or session_id in data.decode("utf-8", errors="replace")
            )
        )

    async def exec(self, command: str, env=None, timeout_sec=None):
        self.commands.append(command)
        if command.startswith("mkdir -p "):
            for raw in command[len("mkdir -p ") :].split():
                path = raw.strip("'\"")
                self.dirs.add(path)
                parent = path
                while parent not in ("", "/"):
                    parent = parent.rsplit("/", 1)[0] or "/"
                    self.dirs.add(parent)
            return _ExecResult()
        if "KIANA_SESSION_PRESENT" in command:
            match = re.search(r"grep -qF -- (\S+) (\S+)/\*\.jsonl", command)
            if not match:
                return _ExecResult()
            session_id, session_dir = match.groups()
            prefix = session_dir.rstrip("/") + "/"
            present = any(
                path.startswith(prefix)
                and path.endswith(".jsonl")
                and (
                    session_id in path
                    or session_id in data.decode("utf-8", errors="replace")
                )
                for path, data in self.files.items()
            )
            return _ExecResult(
                stdout="KIANA_SESSION_PRESENT\n"
                if present
                else "KIANA_SESSION_MISSING\n"
            )
        if command.startswith("find ") and "*.jsonl" in command:
            parts = command.split()
            roots = [part.strip("'\"") for part in parts[1:] if not part.startswith("-")]
            found = []
            for path in sorted(self.files):
                if not path.endswith(".jsonl"):
                    continue
                if any(path == root or path.startswith(root.rstrip("/") + "/") for root in roots):
                    found.append(path)
            return _ExecResult(stdout="\n".join(found) + ("\n" if found else ""))
        if "--list-models harbor" in command:
            return _ExecResult(stdout="harbor/test-model\n")
        if "--version" in command:
            return _ExecResult(stdout="kiana test 0.1\n")
        if "--mode json" in command and "--session-id" in command:
            return self._run_kiana(command)
        return _ExecResult()

    def _run_kiana(self, command: str) -> "_ExecResult":
        session_id = re.search(r"--session-id\s+(\S+)", command).group(1)
        session_dir = re.search(r"--session-dir\s+(\S+)", command).group(1)
        out_match = re.search(r">\s+(\S+)\s+2>\s+(\S+)", command)
        assert out_match is not None, command
        remote_jsonl, remote_stderr = out_match.groups()
        session_path = (
            f"{session_dir.rstrip('/')}/2026-01-01T00-00-00-000Z_{session_id}.jsonl"
        )
        if self.scenario == "tools_compaction":
            events, entries, _diagnostics = _tools_and_compaction_cli_events(session_id)
            self.files[remote_jsonl] = (
                "\n".join(json.dumps(item) for item in events) + "\n"
            ).encode("utf-8")
            self.files[session_path] = (
                "\n".join(json.dumps(item) for item in entries) + "\n"
            ).encode("utf-8")
        elif self.scenario == "work":
            entries, events, children, _diagnostics = _work_parent_fixture(session_id)
            self.files[remote_jsonl] = (
                "\n".join(json.dumps(item) for item in events) + "\n"
            ).encode("utf-8")
            self.files[session_path] = (
                "\n".join(json.dumps(item) for item in entries) + "\n"
            ).encode("utf-8")
            for child_id, child_entries in children:
                remote = (
                    "/logs/agent/kiana/continuity/work/worker-transcripts/"
                    f"{child_id}.jsonl"
                )
                self.files[remote] = (
                    "\n".join(json.dumps(item) for item in child_entries) + "\n"
                ).encode("utf-8")
        elif self.scenario == "broken_tail":
            _events, entries, _diagnostics = _tools_and_compaction_cli_events(session_id)
            self.files[remote_jsonl] = (
                "\n".join(json.dumps(item) for item in _events) + "\n"
            ).encode("utf-8")
            lines = [json.dumps(item) for item in entries[:-1]]
            lines.append('{"type":"message","id":"broken')
            self.files[session_path] = ("\n".join(lines) + "\n").encode("utf-8")
        else:
            raise AssertionError(self.scenario)
        self.files[remote_stderr] = b""
        return _ExecResult()


class _ExecResult:
    def __init__(self, return_code=0, stdout="", stderr=""):
        self.return_code = return_code
        self.stdout = stdout
        self.stderr = stderr


class KianaAtifConversionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_cli_three_tool_calls_and_compaction_passes_validation_and_matches_diagnostics(self):
        events, _entries, diagnostics = _tools_and_compaction_cli_events("cli-session")
        # diagnostics.json 是 token/花费的权威来源；即使会话里少报了用量，
        # 转换结果也必须和 diagnostics.json 对齐。
        diagnostics = dict(diagnostics, output_tokens=31, cost_usd=0.04)
        run_path = self.root / "kiana.jsonl"
        _write_jsonl(run_path, events)
        trajectory = kiana_atif.build_trajectory(
            [run_path],
            diagnostics=diagnostics,
            agent_version="test 0.1",
            model_name="test-model",
            session_id="cli-session",
        )

        self.assertEqual(trajectory["schema_version"], kiana_atif.ATIF_SCHEMA_VERSION)
        self.assertEqual(
            [step["step_id"] for step in trajectory["steps"]],
            list(range(1, len(trajectory["steps"]) + 1)),
        )
        sources = [step["source"] for step in trajectory["steps"]]
        self.assertEqual(sources, ["user", "agent", "system", "agent"])

        agent_step = trajectory["steps"][1]
        self.assertEqual(len(agent_step["tool_calls"]), 3)
        call_ids = [call["tool_call_id"] for call in agent_step["tool_calls"]]
        self.assertEqual(call_ids, ["call-1", "call-2", "call-3"])
        results = agent_step["observation"]["results"]
        self.assertEqual([item["source_call_id"] for item in results], call_ids)
        by_call = {item["source_call_id"]: item for item in results}
        self.assertEqual(by_call["call-1"]["content"], "file content")
        self.assertTrue(by_call["call-2"]["extra"]["is_error"])
        self.assertEqual(by_call["call-3"]["content"], "hi")
        self.assertEqual(by_call["call-1"]["extra"]["duration_ms"], 12)

        compaction_step = trajectory["steps"][2]
        self.assertEqual(compaction_step["message"], "compacted summary")
        self.assertEqual(
            compaction_step["extra"]["context_management"],
            {"type": "compaction", "boundary": "replace"},
        )
        self.assertEqual(
            compaction_step["extra"]["kiana_compaction"]["reason"], "threshold"
        )
        self.assertEqual(
            compaction_step["extra"]["kiana_compaction"]["tokensBefore"], 500
        )
        self.assertIn("compaction", trajectory["notes"].lower())

        # 验收 2：token 和花费与 diagnostics.json 一致。
        prompt = (
            diagnostics["uncached_input_tokens"]
            + diagnostics["cache_read_tokens"]
            + diagnostics["cache_write_tokens"]
        )
        final = trajectory["final_metrics"]
        self.assertEqual(final["total_prompt_tokens"], prompt)
        self.assertEqual(
            final["total_completion_tokens"], diagnostics["output_tokens"]
        )
        self.assertEqual(
            final["total_cached_tokens"], diagnostics["cache_read_tokens"]
        )
        self.assertAlmostEqual(final["total_cost_usd"], diagnostics["cost_usd"])
        self.assertEqual(final["total_steps"], len(trajectory["steps"]))
        self.assertEqual(
            trajectory["extra"]["kiana"]["diagnostics"]["metrics_source"], "diagnostics"
        )

    def test_persisted_compaction_marks_copied_context_and_keeps_pre_compaction_steps(self):
        entries = [
            _session_header("persisted-session"),
            _message_entry(
                "e1",
                None,
                "2026-01-01T00:00:00.000Z",
                _user_message("first question", 1_700_000_000_000),
            ),
            _message_entry(
                "e2",
                "e1",
                "2026-01-01T00:00:01.000Z",
                _assistant_message(
                    [{"type": "text", "text": "first answer"}],
                    timestamp=1_700_000_001_000,
                    usage=_usage(10, 5, cost=0.001),
                    stop_reason="endTurn",
                ),
            ),
            _message_entry(
                "e3",
                "e2",
                "2026-01-01T00:00:02.000Z",
                _user_message("kept question", 1_700_000_002_000),
            ),
            _message_entry(
                "e4",
                "e3",
                "2026-01-01T00:00:03.000Z",
                _assistant_message(
                    [{"type": "text", "text": "kept answer"}],
                    timestamp=1_700_000_003_000,
                    usage=_usage(20, 10, cost=0.002),
                    stop_reason="endTurn",
                ),
            ),
            {
                "type": "compaction",
                "id": "cmp1",
                "parentId": "e4",
                "timestamp": "2026-01-01T00:00:04.000Z",
                "summary": "persisted compaction summary",
                "firstKeptEntryId": "e3",
                "tokensBefore": 400,
                "estimatedTokensAfter": 100,
            },
            _message_entry(
                "e5",
                "cmp1",
                "2026-01-01T00:00:05.000Z",
                _assistant_message(
                    [{"type": "text", "text": "after compaction"}],
                    timestamp=1_700_000_005_000,
                    usage=_usage(30, 15, cost=0.003),
                    stop_reason="endTurn",
                ),
            ),
        ]
        path = self.root / "session.jsonl"
        _write_jsonl(path, entries)
        trajectory = kiana_atif.build_trajectory(
            session_entries_path=path,
            diagnostics={
                "uncached_input_tokens": 60,
                "cache_read_tokens": 0,
                "cache_write_tokens": 0,
                "output_tokens": 30,
                "cost_usd": 0.006,
            },
            model_name="test-model",
            session_id="persisted-session",
        )

        self.assertEqual(
            [step["source"] for step in trajectory["steps"]],
            ["user", "agent", "user", "agent", "system", "agent"],
        )
        messages = [step["message"] for step in trajectory["steps"]]
        self.assertIn("first question", messages)
        self.assertIn("kept question", messages)
        self.assertIn("persisted compaction summary", messages)
        copied = [
            step["step_id"]
            for step in trajectory["steps"]
            if step.get("is_copied_context")
        ]
        self.assertEqual(copied, [3, 4])
        self.assertNotIn("is_copied_context", trajectory["steps"][0])
        self.assertNotIn("is_copied_context", trajectory["steps"][1])
        self.assertNotIn("is_copied_context", trajectory["steps"][4])
        self.assertNotIn("is_copied_context", trajectory["steps"][5])
        compaction = trajectory["extra"]["kiana"]["compactions"][0]
        self.assertEqual(compaction["first_kept_entry_id"], "e3")
        self.assertEqual(compaction["copied_step_ids"], [3, 4])
        self.assertTrue(compaction["copied_context_resolved"])
        self.assertEqual(trajectory["final_metrics"]["total_prompt_tokens"], 60)
        self.assertAlmostEqual(trajectory["final_metrics"]["total_cost_usd"], 0.006)

    def test_multi_step_resume_merges_runs_and_marks_run_starts(self):
        t0 = 1_700_000_200_000
        user1 = _user_message("step one", t0)
        assistant1 = _assistant_message(
            [{"type": "text", "text": "reply-1"}],
            timestamp=t0 + 1_000,
            usage=_usage(100, 20, cost=0.01),
            stop_reason="endTurn",
        )
        user2 = _user_message("step two", t0 + 5_000)
        assistant2 = _assistant_message(
            [{"type": "text", "text": "reply-2"}],
            timestamp=t0 + 6_000,
            usage=_usage(200, 40, cost=0.02),
            stop_reason="endTurn",
        )
        persisted = [
            _session_header("multi-session"),
            _message_entry("m1", None, "2026-01-01T00:00:00.000Z", user1),
            _message_entry("m2", "m1", "2026-01-01T00:00:01.000Z", assistant1),
            _message_entry("m3", "m2", "2026-01-01T00:00:05.000Z", user2),
            _message_entry("m4", "m3", "2026-01-01T00:00:06.000Z", assistant2),
        ]
        session_path = self.root / "session.jsonl"
        _write_jsonl(session_path, persisted)

        def run_events(messages: list[dict]) -> list[dict]:
            events = [{"type": "session", **_session_header("multi-session")}]
            for message in messages:
                events.append({"type": "message_end", "message": message})
            events.append(
                {
                    "type": "result",
                    "subtype": "success",
                    "session_id": "multi-session",
                    "stop_reason": "end_turn",
                }
            )
            return events

        run1 = self.root / "kiana.jsonl"
        run2 = self.root / "kiana.step-02.jsonl"
        _write_jsonl(run1, run_events([user1, assistant1]))
        _write_jsonl(run2, run_events([user2, assistant2]))
        trajectory = kiana_atif.build_trajectory(
            [run1, run2],
            session_entries_path=session_path,
            totals={
                "prompt_tokens": 300,
                "completion_tokens": 60,
                "cached_tokens": 0,
                "cost_usd": 0.03,
            },
            run_metadata=[
                {"run_index": 1, "jsonl": "kiana.jsonl", "resume": False},
                {"run_index": 2, "jsonl": "kiana.step-02.jsonl", "resume": True},
            ],
            model_name="test-model",
            session_id="multi-session",
        )
        self.assertEqual(len(trajectory["steps"]), 4)
        self.assertEqual(
            trajectory["steps"][0]["extra"]["kiana_run_start"], True
        )
        self.assertEqual(trajectory["steps"][0]["extra"]["kiana_run_index"], 1)
        self.assertNotIn("kiana_run_start", trajectory["steps"][1]["extra"])
        self.assertEqual(
            trajectory["steps"][2]["extra"]["kiana_run_start"], True
        )
        self.assertEqual(trajectory["steps"][2]["extra"]["kiana_run_index"], 2)
        self.assertTrue(trajectory["steps"][2]["extra"]["kiana_resumed"])
        runs = trajectory["extra"]["kiana"]["runs"]
        self.assertEqual([run["start_step_id"] for run in runs], [1, 3])
        self.assertEqual([run["jsonl"] for run in runs], ["kiana.jsonl", "kiana.step-02.jsonl"])
        self.assertEqual(trajectory["final_metrics"]["total_prompt_tokens"], 300)
        self.assertEqual(trajectory["final_metrics"]["total_completion_tokens"], 60)
        self.assertAlmostEqual(trajectory["final_metrics"]["total_cost_usd"], 0.03)

    def test_broken_trailing_jsonl_line_marks_incomplete_and_keeps_steps(self):
        events, entries, diagnostics = _tools_and_compaction_cli_events("broken-session")
        path = self.root / "session.jsonl"
        _write_jsonl(path, entries, broken_tail='{"type":"message","id":"truncated')
        trajectory = kiana_atif.build_trajectory(
            session_entries_path=path,
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="broken-session",
        )
        messages = [step["message"] for step in trajectory["steps"]]
        self.assertIn("do three things", messages)
        self.assertIn("after compaction", messages)
        self.assertTrue(trajectory["extra"]["incomplete"])
        self.assertTrue(trajectory["extra"]["kiana"]["incomplete"])
        self.assertEqual(
            trajectory["extra"]["bad_json_lines"],
            [{"file": "session.jsonl", "line": len(entries) + 1}],
        )
        self.assertIn("incomplete", trajectory["notes"].lower())
        self.assertIn(str(len(entries) + 1), trajectory["notes"])

        # CLI 事件流末尾截断同样不崩，并标成不完整。
        cli_path = self.root / "kiana.jsonl"
        _write_jsonl(cli_path, events, broken_tail='{"type":"message_end"')
        cli_trajectory = kiana_atif.build_trajectory(
            [cli_path],
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="broken-session",
        )
        self.assertTrue(cli_trajectory["extra"]["incomplete"])
        self.assertGreaterEqual(len(cli_trajectory["steps"]), 4)

    def test_work_two_executors_three_records_cross_reference(self):
        entries, _events, children, diagnostics = _work_parent_fixture("work-parent")
        parent_path = self.root / "sessions" / "work-parent.jsonl"
        _write_jsonl(parent_path, entries)
        child_paths = []
        for child_id, child_entries in children:
            child_path = self.root / "continuity" / "worker-transcripts" / f"{child_id}.jsonl"
            _write_jsonl(child_path, child_entries)
            child_paths.append(child_path)

        trajectory = kiana_atif.build_trajectory(
            session_entries_path=parent_path,
            subagent_paths=child_paths,
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="work-parent",
        )
        embedded = trajectory["subagent_trajectories"]
        self.assertEqual(len(embedded), 2)
        self.assertEqual(
            sorted(child["trajectory_id"] for child in embedded),
            ["child-a", "child-b"],
        )
        self.assertEqual(
            len({child["trajectory_id"] for child in embedded}), 2
        )

        delegating_step = next(
            step
            for step in trajectory["steps"]
            if step.get("tool_calls")
            and any(call["function_name"] == "task" for call in step["tool_calls"])
        )
        results = delegating_step["observation"]["results"]
        refs = {
            result["source_call_id"]: result["subagent_trajectory_ref"][0]
            for result in results
            if result.get("subagent_trajectory_ref")
        }
        self.assertEqual(set(refs), {"call-a", "call-b"})
        self.assertEqual(refs["call-a"]["trajectory_id"], "child-a")
        self.assertEqual(refs["call-b"]["trajectory_id"], "child-b")
        self.assertEqual(
            refs["call-a"]["trajectory_path"],
            "subagents/child-a.trajectory.json",
        )
        self.assertEqual(refs["call-a"]["extra"]["workId"], "work-a")
        self.assertEqual(refs["call-b"]["extra"]["workId"], "work-b")

        # 写盘后三份记录能互相找到。
        output = self.root / "agent" / "trajectory.json"
        written = kiana_atif.write_bundle(trajectory, output)
        written_names = sorted(path.relative_to(output.parent).as_posix() for path in written)
        self.assertEqual(
            written_names,
            [
                "subagents/child-a.trajectory.json",
                "subagents/child-b.trajectory.json",
                "trajectory.json",
            ],
        )
        on_disk = json.loads(output.read_text(encoding="utf-8"))
        for ref in refs.values():
            child_file = output.parent / ref["trajectory_path"]
            self.assertTrue(child_file.is_file(), child_file)
            child_data = json.loads(child_file.read_text(encoding="utf-8"))
            self.assertEqual(child_data["trajectory_id"], ref["trajectory_id"])
            parent_ref = child_data["extra"]["kiana_parent"]
            self.assertEqual(parent_ref["session_id"], "work-parent")
            self.assertEqual(parent_ref["trajectory_id"], on_disk["trajectory_id"])
            self.assertEqual(parent_ref["trajectory_path"], "../trajectory.json")
            self.assertEqual(parent_ref["step_id"], delegating_step["step_id"])
            self.assertEqual(parent_ref["tool_call_id"], ref["trajectory_id"].replace("child", "call"))
            work = child_data["extra"]["kiana_work"]
            self.assertEqual(
                work["workId"], "work-a" if ref["trajectory_id"] == "child-a" else "work-b"
            )
            self.assertIn(work["runId"], ("run-a", "run-b"))
            self.assertTrue(work["sessionFile"].endswith(f"{ref['trajectory_id']}.jsonl"))
            self.assertEqual(
                child_data["extra"]["kiana_subagent"]["parentSessionId"], "work-parent"
            )

        root_subagents = on_disk["extra"]["subagents"]
        self.assertEqual(len(root_subagents), 2)
        self.assertEqual(
            {item["trajectory_id"] for item in root_subagents}, {"child-a", "child-b"}
        )
        self.assertEqual(
            on_disk["final_metrics"]["extra"]["kiana_subagent_totals"]["prompt_tokens"], 70
        )
        self.assertEqual(
            on_disk["final_metrics"]["extra"]["kiana_subagent_totals"]["completion_tokens"], 25
        )
        self.assertAlmostEqual(
            on_disk["final_metrics"]["extra"]["kiana_subagent_totals"]["cost_usd"],
            0.012,
        )
        # 根 final_metrics 只算主轨迹，和 diagnostics.json 对齐。
        self.assertEqual(on_disk["final_metrics"]["total_prompt_tokens"], 130)
        self.assertAlmostEqual(on_disk["final_metrics"]["total_cost_usd"], 0.015)

    def test_without_diagnostics_derives_metrics_and_marks_source(self):
        t0 = 1_700_000_300_000
        events = [
            {"type": "session", **_session_header("no-diag")},
            {"type": "message_end", "message": _user_message("hi", t0)},
            {
                "type": "message_end",
                "message": _assistant_message(
                    [{"type": "text", "text": "hello"}],
                    timestamp=t0 + 1_000,
                    usage=_usage(12, 3, cache_read=2, cost=0.004),
                    stop_reason="endTurn",
                ),
            },
        ]
        path = self.root / "kiana.jsonl"
        _write_jsonl(path, events)
        trajectory = kiana_atif.build_trajectory(
            [path], model_name="test-model", session_id="no-diag"
        )
        self.assertEqual(trajectory["final_metrics"]["total_prompt_tokens"], 14)
        self.assertEqual(trajectory["final_metrics"]["total_completion_tokens"], 3)
        self.assertEqual(trajectory["final_metrics"]["total_cached_tokens"], 2)
        self.assertAlmostEqual(trajectory["final_metrics"]["total_cost_usd"], 0.004)
        self.assertFalse(
            trajectory["extra"]["kiana"]["diagnostics"]["provided"]
        )
        self.assertIn("diagnostics.json was not provided", trajectory["notes"])

        no_usage_events = [
            {"type": "session", **_session_header("no-usage")},
            {"type": "message_end", "message": _user_message("hi", t0)},
            {
                "type": "message_end",
                "message": _assistant_message(
                    [{"type": "text", "text": "hello"}],
                    timestamp=t0 + 1_000,
                    stop_reason="endTurn",
                ),
            },
        ]
        no_usage_path = self.root / "no-usage.jsonl"
        _write_jsonl(no_usage_path, no_usage_events)
        no_usage = kiana_atif.build_trajectory(
            [no_usage_path], model_name="test-model", session_id="no-usage"
        )
        self.assertEqual(no_usage["final_metrics"]["total_prompt_tokens"], 0)
        self.assertEqual(no_usage["final_metrics"]["total_cost_usd"], 0.0)
        self.assertEqual(
            no_usage["extra"]["kiana"]["diagnostics"]["metrics_source"], "default_zero"
        )

    def test_validation_rejects_invalid_atif_structures(self):
        events, _entries, diagnostics = _tools_and_compaction_cli_events("invalid-check")
        path = self.root / "kiana.jsonl"
        _write_jsonl(path, events)
        valid = kiana_atif.build_trajectory(
            [path],
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="invalid-check",
        )

        # 未知字段
        bad = json.loads(json.dumps(valid))
        bad["unexpected"] = True
        with self.assertRaisesRegex(ValueError, "unknown fields"):
            kiana_atif._validate_and_normalize(bad)

        # step_id 不连续
        bad = json.loads(json.dumps(valid))
        bad["steps"][1]["step_id"] = 9
        with self.assertRaisesRegex(ValueError, "step_id"):
            kiana_atif._validate_and_normalize(bad)

        # observation 的 source_call_id 必须在本 step 的 tool_calls 里
        bad = json.loads(json.dumps(valid))
        bad["steps"][1]["observation"]["results"][0]["source_call_id"] = "missing"
        with self.assertRaisesRegex(ValueError, "source_call_id"):
            kiana_atif._validate_and_normalize(bad)

        # 非 agent 步骤不能带 model_name/metrics
        bad = json.loads(json.dumps(valid))
        bad["steps"][0]["model_name"] = "test-model"
        with self.assertRaisesRegex(ValueError, "only allowed"):
            kiana_atif._validate_and_normalize(bad)

        # 嵌入的子轨迹必须有唯一 trajectory_id
        bad = json.loads(json.dumps(valid))
        child = json.loads(json.dumps(valid))
        child.pop("trajectory_id", None)
        bad["subagent_trajectories"] = [child]
        with self.assertRaisesRegex(ValueError, "trajectory_id"):
            kiana_atif._validate_and_normalize(bad)

        # 空 steps 不合法
        bad = json.loads(json.dumps(valid))
        bad["steps"] = []
        with self.assertRaisesRegex(ValueError, "steps"):
            kiana_atif._validate_and_normalize(bad)

    def test_viewer_contract_reads_trajectory_json_from_trial_dir(self):
        """Harbor 查看器接口直接读 <job>/<trial>/agent/trajectory.json。"""

        events, _entries, diagnostics = _tools_and_compaction_cli_events("viewer-session")
        path = self.root / "kiana.jsonl"
        _write_jsonl(path, events)
        trajectory = kiana_atif.build_trajectory(
            [path],
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="viewer-session",
        )
        trial_dir = self.root / "job-1" / "trial-1"
        agent_dir = trial_dir / "agent"
        kiana_atif.write_bundle(trajectory, agent_dir / "trajectory.json")
        loaded = json.loads((agent_dir / "trajectory.json").read_text(encoding="utf-8"))

        # 查看器前端消费的字段：steps / step_id / timestamp / source / message /
        # tool_calls / observation.results / final_metrics.total_cost_usd。
        self.assertIsInstance(loaded["steps"], list)
        self.assertGreater(len(loaded["steps"]), 0)
        for step in loaded["steps"]:
            self.assertIsInstance(step["step_id"], int)
            self.assertIsInstance(step["source"], str)
            self.assertIsInstance(step["message"], str)
            self.assertTrue(step["timestamp"].endswith("Z"))
            for call in step.get("tool_calls") or []:
                self.assertIn("tool_call_id", call)
                self.assertIn("function_name", call)
                self.assertIsInstance(call["arguments"], dict)
            for result in (step.get("observation") or {}).get("results") or []:
                self.assertIn("source_call_id", result)
                self.assertIn("content", result)
        self.assertIn("total_cost_usd", loaded["final_metrics"])

    def test_fallback_rejects_and_harbor_model_accepts_when_available(self):
        """有 Harbor 模型时用它的 Trajectory.model_validate 校验。"""

        try:
            from harbor.models.trajectories import Trajectory  # type: ignore
        except Exception:
            Trajectory = None  # type: ignore[assignment]
        events, _entries, diagnostics = _tools_and_compaction_cli_events("model-check")
        path = self.root / "kiana.jsonl"
        _write_jsonl(path, events)
        trajectory = kiana_atif.build_trajectory(
            [path],
            diagnostics=diagnostics,
            model_name="test-model",
            session_id="model-check",
        )
        if Trajectory is not None:
            model = Trajectory.model_validate(trajectory)
            self.assertEqual(model.schema_version, kiana_atif.ATIF_SCHEMA_VERSION)
        # 内置严格校验始终可用，且和上面的 Harbor 校验输出一致。
        kiana_atif._validate_fallback(trajectory)


class ConvertTrajectoryCliTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def _run(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, "-B", str(CONVERT_SCRIPT), *args],
            capture_output=True,
            text=True,
            cwd=str(ROOT),
        )

    def test_convert_existing_cli_result_with_diagnostics(self):
        events, _entries, diagnostics = _tools_and_compaction_cli_events("convert-cli")
        logs = self.root / "logs"
        logs.mkdir()
        session_path = logs / "kiana.jsonl"
        _write_jsonl(session_path, events)
        diagnostics_path = logs / "diagnostics.json"
        diagnostics_path.write_text(json.dumps(diagnostics), encoding="utf-8")
        output = logs / "trajectory.json"
        result = self._run(
            "--session",
            str(session_path),
            "--diagnostics",
            str(diagnostics_path),
            "--output",
            str(output),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(str(output), result.stdout)
        trajectory = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(trajectory["schema_version"], kiana_atif.ATIF_SCHEMA_VERSION)
        self.assertEqual(trajectory["final_metrics"]["total_prompt_tokens"], 185)
        self.assertEqual(trajectory["final_metrics"]["total_completion_tokens"], 30)
        self.assertEqual(trajectory["final_metrics"]["total_cached_tokens"], 30)
        self.assertAlmostEqual(trajectory["final_metrics"]["total_cost_usd"], 0.03)
        self.assertEqual(
            len(
                [
                    step
                    for step in trajectory["steps"]
                    if step.get("tool_calls")
                ]
            ),
            1,
        )
        kiana_atif._validate_fallback(trajectory)

    def test_convert_without_diagnostics_marks_metrics_missing(self):
        events, _entries, _diagnostics = _tools_and_compaction_cli_events("convert-no-diag")
        logs = self.root / "logs"
        logs.mkdir()
        session_path = logs / "kiana.jsonl"
        _write_jsonl(session_path, events)
        output = logs / "trajectory.json"
        result = self._run("--session", str(session_path), "--output", str(output))
        self.assertEqual(result.returncode, 0, result.stderr)
        trajectory = json.loads(output.read_text(encoding="utf-8"))
        self.assertFalse(trajectory["extra"]["kiana"]["diagnostics"]["provided"])
        self.assertIn("diagnostics.json was not provided", trajectory["notes"])
        self.assertEqual(trajectory["final_metrics"]["total_prompt_tokens"], 185)

    def test_convert_from_session_state_discovers_work_subagents_and_multi_step(self):
        entries, events, children, diagnostics = _work_parent_fixture("state-parent")
        logs = self.root / "agent"
        sessions_dir = logs / "sessions"
        sessions_dir.mkdir(parents=True)
        main_session = sessions_dir / "2026-01-01T00-00-00-000Z_state-parent.jsonl"
        _write_jsonl(main_session, entries)
        child_dir = logs / "continuity" / "work" / "worker-transcripts"
        for child_id, child_entries in children:
            _write_jsonl(child_dir / f"{child_id}.jsonl", child_entries)

        run1 = logs / "kiana.jsonl"
        _write_jsonl(run1, events)
        # 第二步续会话再跑一次（追加到同一会话文件），CLI JSONL 只含本步事件。
        t0 = 1_700_000_400_000
        user2 = _user_message("follow up", t0)
        assistant2 = _assistant_message(
            [{"type": "text", "text": "follow up done"}],
            timestamp=t0 + 1_000,
            usage=_usage(50, 10, cost=0.004),
            stop_reason="endTurn",
        )
        persisted = list(entries)
        persisted.append(
            _message_entry("p-user-2", "p-assistant-2", "2026-01-01T00:00:10.000Z", user2)
        )
        persisted.append(
            _message_entry("p-assistant-3", "p-user-2", "2026-01-01T00:00:11.000Z", assistant2)
        )
        _write_jsonl(main_session, persisted)
        run2 = logs / "kiana.step-02.jsonl"
        _write_jsonl(
            run2,
            [
                {"type": "session", **_session_header("state-parent")},
                {"type": "message_end", "message": user2},
                {"type": "message_end", "message": assistant2},
                {
                    "type": "result",
                    "subtype": "success",
                    "session_id": "state-parent",
                    "stop_reason": "end_turn",
                },
            ],
        )
        (logs / "diagnostics.json").write_text(json.dumps(diagnostics), encoding="utf-8")
        state = {
            "session_id": "state-parent",
            "session_dir": "/logs/agent/sessions",
            "steps": [
                {"step": 1, "resume": False, "jsonl": "kiana.jsonl"},
                {"step": 2, "resume": True, "jsonl": "kiana.step-02.jsonl"},
            ],
            "total_usage": {
                "n_input_tokens": 130,
                "n_cache_tokens": 0,
                "n_output_tokens": 30,
                "cost_usd": 0.015,
            },
        }
        state_path = logs / "session.json"
        state_path.write_text(json.dumps(state), encoding="utf-8")

        output = logs / "trajectory.json"
        result = self._run("--session-state", str(state_path), "--output", str(output))
        self.assertEqual(result.returncode, 0, result.stderr)
        trajectory = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(trajectory["session_id"], "state-parent")
        self.assertEqual(len(trajectory["subagent_trajectories"]), 2)
        self.assertEqual(
            sorted(
                [
                    path.relative_to(logs).as_posix()
                    for path in [logs / "trajectory.json"]
                    + list((logs / "subagents").glob("*.trajectory.json"))
                    if path.is_file()
                ]
            ),
            [
                "subagents/child-a.trajectory.json",
                "subagents/child-b.trajectory.json",
                "trajectory.json",
            ],
        )
        # 两次运行合并进同一条轨迹，起点标在 step extra。
        runs = trajectory["extra"]["kiana"]["runs"]
        self.assertEqual(len(runs), 2)
        self.assertEqual(runs[0]["start_step_id"], 1)
        self.assertGreater(runs[1]["start_step_id"], 1)
        run_starts = [
            step["step_id"]
            for step in trajectory["steps"]
            if step.get("extra", {}).get("kiana_run_start")
        ]
        self.assertEqual(run_starts, [runs[0]["start_step_id"], runs[1]["start_step_id"]])
        refs = [
            result["subagent_trajectory_ref"][0]
            for step in trajectory["steps"]
            for result in (step.get("observation") or {}).get("results") or []
            if result.get("subagent_trajectory_ref")
        ]
        self.assertEqual(len(refs), 2)
        for ref in refs:
            self.assertTrue((logs / ref["trajectory_path"]).is_file())


class AdapterAtifTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.logs_dir = self.root / "trial" / "agent"
        self.logs_dir.mkdir(parents=True)

        def fake_check_output(argv, **kwargs):
            if "--version" in argv:
                return "kiana test 0.1\n"
            if "rev-parse" in argv:
                return "abc123\n"
            raise AssertionError(argv)

        patcher = patch.object(
            kiana_agent.subprocess, "check_output", side_effect=fake_check_output
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        env_patcher = patch.dict(
            os.environ,
            {
                "KIANA_ALLOW_KEYLESS": "1",
                "KIANA_WIRETAP_TAG": "0",
                "KIANA_EXEC_TIMEOUT_SEC": "30",
                "KIANA_THINKING": "low",
            },
        )
        env_patcher.start()
        self.addCleanup(env_patcher.stop)
        self.agent = kiana_agent.KianaAgent(
            logs_dir=self.logs_dir, model_name="test-model"
        )

    def _make_env(self, scenario: str) -> FakeKianaEnvironment:
        return FakeKianaEnvironment(scenario)

    async def test_adapter_writes_valid_atif_for_three_tools_and_compaction(self):
        env = self._make_env("tools_compaction")
        context = kiana_agent.AgentContext()
        await self.agent.run("do three things", env, context)

        self.assertTrue((self.logs_dir / "trajectory.json").is_file())
        self.assertTrue((self.logs_dir / "kiana-trajectory.json").is_file())
        self.assertTrue((self.logs_dir / "diagnostics.json").is_file())
        trajectory = json.loads((self.logs_dir / "trajectory.json").read_text())
        diagnostics = json.loads((self.logs_dir / "diagnostics.json").read_text())
        kiana_atif._validate_fallback(trajectory)

        self.assertEqual(trajectory["schema_version"], kiana_atif.ATIF_SCHEMA_VERSION)
        self.assertEqual(trajectory["agent"]["name"], "kiana")
        self.assertEqual(trajectory["agent"]["model_name"], "test-model")
        self.assertTrue(self.agent.capabilities.atif)
        tool_steps = [step for step in trajectory["steps"] if step.get("tool_calls")]
        self.assertEqual(len(tool_steps), 1)
        self.assertEqual(len(tool_steps[0]["tool_calls"]), 3)
        self.assertEqual(len(tool_steps[0]["observation"]["results"]), 3)
        compaction_steps = [
            step
            for step in trajectory["steps"]
            if (step.get("extra") or {}).get("context_management", {}).get("type")
            == "compaction"
        ]
        self.assertEqual(len(compaction_steps), 1)
        self.assertEqual(compaction_steps[0]["message"], "compacted summary")
        self.assertGreater(
            len(
                [
                    step
                    for step in trajectory["steps"]
                    if step.get("is_copied_context")
                ]
            ),
            0,
        )
        self.assertEqual(diagnostics["tool_calls"], 3)
        self.assertEqual(diagnostics["compactions"], 1)

        # 验收 2：adapter 写出的 ATIF final_metrics 与 diagnostics.json 一致。
        prompt = (
            diagnostics["uncached_input_tokens"]
            + diagnostics["cache_read_tokens"]
            + diagnostics["cache_write_tokens"]
        )
        final = trajectory["final_metrics"]
        self.assertEqual(final["total_prompt_tokens"], prompt)
        self.assertEqual(
            final["total_completion_tokens"], diagnostics["output_tokens"]
        )
        self.assertEqual(
            final["total_cached_tokens"], diagnostics["cache_read_tokens"]
        )
        self.assertAlmostEqual(final["total_cost_usd"], diagnostics["cost_usd"])
        self.assertEqual(context.n_input_tokens, prompt)
        self.assertEqual(context.n_output_tokens, diagnostics["output_tokens"])

    async def test_adapter_collects_work_executor_subagents_and_writes_bundle(self):
        env = self._make_env("work")
        context = kiana_agent.AgentContext()
        await self.agent.run("delegate two work tasks", env, context)

        trajectory = json.loads((self.logs_dir / "trajectory.json").read_text())
        kiana_atif._validate_fallback(trajectory)
        self.assertEqual(len(trajectory["subagent_trajectories"]), 2)
        self.assertEqual(
            sorted(
                [
                    path.relative_to(self.logs_dir).as_posix()
                    for path in [self.logs_dir / "trajectory.json"]
                    + list((self.logs_dir / "subagents").glob("*.trajectory.json"))
                    if path.is_file()
                ]
            ),
            [
                "subagents/child-a.trajectory.json",
                "subagents/child-b.trajectory.json",
                "trajectory.json",
            ],
        )
        # 适配器把子轨迹也上传到容器 agent 目录，Harbor 下载日志时能带走。
        for child_id in ("child-a", "child-b"):
            self.assertIn(
                f"/logs/agent/subagents/{child_id}.trajectory.json", env.files
            )
        refs = [
            result["subagent_trajectory_ref"][0]
            for step in trajectory["steps"]
            for result in (step.get("observation") or {}).get("results") or []
            if result.get("subagent_trajectory_ref")
        ]
        self.assertEqual(len(refs), 2)
        self.assertEqual(
            sorted(ref["trajectory_id"] for ref in refs), ["child-a", "child-b"]
        )
        for ref in refs:
            child_path = self.logs_dir / ref["trajectory_path"]
            self.assertTrue(child_path.is_file())
            child = json.loads(child_path.read_text())
            self.assertEqual(child["trajectory_id"], ref["trajectory_id"])
            self.assertEqual(
                child["extra"]["kiana_parent"]["session_id"], trajectory["session_id"]
            )
            self.assertEqual(
                child["extra"]["kiana_parent"]["trajectory_path"], "../trajectory.json"
            )
            self.assertIn("workId", child["extra"]["kiana_work"])
        self.assertEqual(len(trajectory["extra"]["subagents"]), 2)

    async def test_adapter_broken_session_tail_exports_steps_and_marks_incomplete(self):
        env = self._make_env("broken_tail")
        context = kiana_agent.AgentContext()
        await self.agent.run("do three things", env, context)

        trajectory = json.loads((self.logs_dir / "trajectory.json").read_text())
        kiana_atif._validate_fallback(trajectory)
        self.assertGreaterEqual(len(trajectory["steps"]), 3)
        self.assertTrue(trajectory["extra"]["incomplete"])
        self.assertTrue(trajectory["extra"]["kiana"]["incomplete"])
        self.assertTrue(trajectory["extra"]["bad_json_lines"])
        self.assertIn("incomplete", trajectory["notes"].lower())


if __name__ == "__main__":
    unittest.main()
