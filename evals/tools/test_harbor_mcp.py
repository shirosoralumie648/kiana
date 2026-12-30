"""Harbor 适配器 MCP 支持测试（#480）。

用假 harbor 模块、假容器和假 Kiana CLI 驱动 KianaAgent，不依赖真实 Harbor、
Docker、MCP 服务器或模型服务。
"""

from __future__ import annotations

import importlib.util
import io
import json
import os
import re
import shlex
import sys
import tempfile
import types
import unittest
from contextlib import redirect_stdout
from enum import Enum
from pathlib import Path, PurePosixPath
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
ADAPTER_PATH = ROOT / "evals" / "adapters" / "harbor" / "kiana_agent.py"

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harbor_receipts  # noqa: E402
import run_differential_harbor as runner  # noqa: E402


def _stub_harbor_modules() -> dict[str, types.ModuleType]:
    """构造 kiana_agent.py 导入所需的最小 harbor 接口。"""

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
            self._extra_env = dict(kwargs.get("extra_env") or {})
            self._web_tools_disabled_by_policy = False
            self.model_connection = types.SimpleNamespace(
                model_id="test-model",
                model_api_format=ModelApiFormat.ANTHROPIC_MESSAGES,
                execution_base_url="http://gateway.test",
                env={},
                api_key="test-key",
            )

        @property
        def mcp_header_env(self):
            """模拟 Harbor 为 HTTP 头生成的 ${VAR} 引用和解析结果。"""
            refs: dict[str, dict[str, str]] = {}
            env: dict[str, str] = {}
            for server_index, server in enumerate(self.mcp_servers):
                if isinstance(server, dict):
                    name = server.get("name")
                    headers = server.get("headers") or {}
                else:
                    name = getattr(server, "name", None)
                    headers = getattr(server, "headers", None) or {}
                for header_index, (header, value) in enumerate(headers.items()):
                    var = f"MCP_AUTH_TEST_{server_index}_{header_index}"
                    refs.setdefault(str(name), {})[header] = var
                    match = re.fullmatch(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}", value)
                    if match:
                        source = match.group(1)
                        resolved = self._extra_env.get(source, os.environ.get(source))
                        if resolved is None:
                            raise ValueError(
                                f"MCP server '{name}' header '{header}' references "
                                f"unset variable '{source}'"
                            )
                        env[var] = resolved
                    else:
                        env[var] = value
            return types.SimpleNamespace(refs=refs, env=env)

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
            "test_harbor_mcp_kiana_agent", ADAPTER_PATH
        )
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


kiana_agent = _load_adapter()


class FakeExecResult:
    def __init__(self, return_code=0, stdout="", stderr=""):
        self.return_code = return_code
        self.stdout = stdout
        self.stderr = stderr


class FakeEnvironment:
    """模拟容器文件系统、`kiana mcp list --json` 和假模型 CLI。"""

    def __init__(self):
        self.os = kiana_agent.TaskOS.LINUX
        self.files: dict[str, bytes] = {
            "/logs/agent/ca-certificates.crt": b"ca",
        }
        self.commands: list[str] = []
        self.kiana_commands: list[str] = []
        self.kiana_envs: list[dict[str, str]] = []
        self.requests: list[dict] = []
        self.tool_calls: list[str] = []
        self.mcp_list_return_code = 0
        self.mcp_list_errors: list[str] = []
        self.server_tools: dict[str, list[str]] = {}
        self.mcp_reports: dict[str, dict] = {}

    async def upload_file(self, source_path: str, target_path: str) -> None:
        self.files[target_path] = Path(source_path).read_bytes()

    async def download_file(self, source_path: str, target_path: str) -> None:
        if source_path not in self.files:
            raise FileNotFoundError(source_path)
        target = Path(target_path)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(self.files[source_path])

    def _read_json_file(self, path: str) -> dict:
        if path not in self.files:
            return {}
        return json.loads(self.files[path].decode("utf-8"))

    def _mcp_list_payload(self) -> dict:
        mcp_config = self._read_json_file("/logs/agent/kiana/mcp.json")
        servers: list[dict] = []
        for name, entry in (mcp_config.get("mcpServers") or {}).items():
            report = {
                "name": name,
                "state": "connected",
                "exposure": entry.get("exposure"),
                "enabled": True,
                "tools": list(self.server_tools.get(name, [])),
            }
            report.update(self.mcp_reports.get(name, {}))
            report["name"] = name
            if "exposure" not in report or report["exposure"] is None:
                report["exposure"] = entry.get("exposure")
            if "enabled" not in report:
                report["enabled"] = True
            if "tools" not in report:
                report["tools"] = list(self.server_tools.get(name, []))
            tools = report.get("tools")
            if isinstance(tools, list):
                report.setdefault(
                    "toolExposure",
                    {
                        tool: report.get("exposure")
                        for tool in tools
                        if isinstance(tool, str)
                    },
                )
            servers.append(report)
        payload: dict = {"servers": servers, "errors": list(self.mcp_list_errors)}
        return payload

    async def exec(self, command: str, env=None, timeout_sec=None) -> FakeExecResult:
        self.commands.append(command)

        if command.startswith("mkdir -p "):
            for raw in command[len("mkdir -p ") :].split():
                path = raw.strip("'\"")
                self.files.setdefault(path, b"")
            return FakeExecResult()

        if "--list-models harbor" in command:
            return FakeExecResult(stdout="harbor/test-model\n")

        if "--version" in command:
            return FakeExecResult(stdout="kiana test 0.1\n")

        if " mcp list --json" in command:
            return FakeExecResult(
                return_code=self.mcp_list_return_code,
                stdout=json.dumps(self._mcp_list_payload()),
            )

        if "--mode json" in command and "--session-id" in command:
            self.kiana_envs.append(dict(env or {}))
            return self._run_kiana(command)

        return FakeExecResult()

    def _run_kiana(self, command: str) -> FakeExecResult:
        self.kiana_commands.append(command)
        tokens = shlex.split(command)
        stop = tokens.index("-p") if "-p" in tokens else len(tokens)
        flag_tokens = tokens[:stop]

        session_id = re.search(r"--session-id\s+(\S+)", command).group(1)
        session_dir = re.search(r"--session-dir\s+(\S+)", command).group(1)
        out_match = re.search(r">\s+(\S+)\s+2>\s+(\S+)", command)
        assert out_match is not None, command
        remote_jsonl, remote_stderr = out_match.groups()

        instruction = self.files["/logs/agent/instruction.md"].decode("utf-8")
        mcp_config = self._read_json_file("/logs/agent/kiana/mcp.json")
        settings = self._read_json_file("/logs/agent/kiana/settings.json")

        tools: list[str] = []
        if "--no-builtin-tools" not in flag_tokens:
            tools.extend(["read", "write", "edit", "bash", "grep", "find", "ls"])
        # web-tools 是内联扩展，不受 --no-extensions 影响。
        tools.extend(["web_search", "web_fetch"])
        if (
            mcp_config
            and "--no-mcp" not in flag_tokens
            and "--no-extensions" not in flag_tokens
        ):
            for name in (mcp_config.get("mcpServers") or {}):
                for tool in self.server_tools.get(name, []):
                    tools.append(f"mcp__{name}__{tool}")
        excluded: set[str] = set()
        for index, token in enumerate(flag_tokens):
            if token in ("--exclude-tools", "-xt") and index + 1 < len(flag_tokens):
                excluded.update(
                    part for part in flag_tokens[index + 1].split(",") if part
                )
        tools = [tool for tool in tools if tool not in excluded]

        mcp_tool = next((tool for tool in tools if tool.startswith("mcp__")), None)
        self.requests.append(
            {
                "session_id": session_id,
                "instruction": instruction,
                "tools": tools,
                "mcp_json": mcp_config,
                "settings": settings,
                "flags": flag_tokens,
                "command": command,
            }
        )

        user_event = {
            "type": "message_end",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": instruction}],
            },
        }
        assistant_event = {
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "done"}],
                "usage": {
                    "input": 10,
                    "cacheRead": 0,
                    "cacheWrite": 0,
                    "output": 5,
                    "cost": {"total": 0.001},
                },
            },
        }
        events = [user_event, assistant_event]
        if mcp_tool is not None:
            self.tool_calls.append(mcp_tool)
            events.extend(
                [
                    {
                        "type": "tool_execution_start",
                        "toolName": mcp_tool,
                    },
                    {
                        "type": "tool_execution_end",
                        "toolName": mcp_tool,
                        "isError": False,
                    },
                ]
            )
        events.append(
            {
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "result": "done",
                "session_id": session_id,
                "num_turns": 1,
                "total_cost_usd": 0.001,
                "usage": {
                    "input_tokens": 10,
                    "cache_read_input_tokens": 0,
                    "cache_creation_input_tokens": 0,
                    "output_tokens": 5,
                },
                "stop_reason": "end_turn",
            }
        )
        self.files[remote_jsonl] = (
            "\n".join(json.dumps(event) for event in events) + "\n"
        ).encode("utf-8")
        self.files[remote_stderr] = b""
        # 写一份会话文件，便于后续需要 resume 的用例使用。
        session_path = f"{session_dir.rstrip('/')}/2026-01-01T00-00-00-000Z_{session_id}.jsonl"
        self.files[session_path] = (
            "\n".join(json.dumps(event) for event in events) + "\n"
        ).encode("utf-8")
        return FakeExecResult(return_code=0)


class HarborMcpTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.logs_dir = self.root / "trial" / "agent"
        self.logs_dir.mkdir(parents=True)
        self.env = FakeEnvironment()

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

    def new_agent(self, mcp_servers=None):
        return kiana_agent.KianaAgent(
            logs_dir=self.logs_dir,
            model_name="test-model",
            mcp_servers=mcp_servers or [],
        )

    def new_context(self):
        return kiana_agent.AgentContext()

    def test_capabilities_declare_mcp(self):
        capabilities = kiana_agent.KianaAgent.capabilities
        self.assertTrue(capabilities.mcp_servers)
        self.assertTrue(capabilities.mcp_http_headers)

    async def test_stdio_server_exposes_three_tools_in_first_request_and_calls_one(self):
        self.env.server_tools["office"] = ["read_doc", "write_doc", "list_docs"]
        agent = self.new_agent(
            [
                {
                    "name": "office",
                    "transport": "stdio",
                    "command": "python3",
                    "args": ["server.py"],
                }
            ]
        )
        context = self.new_context()
        await agent.run("use the office tools", self.env, context)

        mcp_config = json.loads(
            self.env.files["/logs/agent/kiana/mcp.json"].decode("utf-8")
        )
        self.assertEqual(
            mcp_config,
            {
                "mcpServers": {
                    "office": {
                        "type": "stdio",
                        "command": "python3",
                        "args": ["server.py"],
                        "exposure": "direct",
                    }
                }
            },
        )
        settings = json.loads(
            self.env.files["/logs/agent/kiana/settings.json"].decode("utf-8")
        )
        self.assertIn("-builtin:llama.cpp", settings["extensions"])
        self.assertNotIn("-builtin:mcp", settings["extensions"])

        command = self.env.kiana_commands[0]
        self.assertNotIn("--no-extensions", command)
        self.assertNotIn("--no-mcp", command)
        self.assertIn("--exclude-tools web_search,web_fetch", command)
        self.assertNotIn("--no-builtin-tools", command)

        self.assertEqual(len(self.env.requests), 1)
        first_request = self.env.requests[0]
        visible = [
            "mcp__office__read_doc",
            "mcp__office__write_doc",
            "mcp__office__list_docs",
        ]
        for name in visible:
            self.assertIn(name, first_request["tools"])
        self.assertNotIn("web_search", first_request["tools"])
        self.assertNotIn("web_fetch", first_request["tools"])

        # 假模型调用第一个 MCP 工具成功，诊断里能看到调用且没有错误。
        self.assertEqual(self.env.tool_calls, ["mcp__office__read_doc"])
        diagnostics = json.loads((self.logs_dir / "diagnostics.json").read_text())
        self.assertEqual(diagnostics["tool_calls_by_name"], {"mcp__office__read_doc": 1})
        self.assertEqual(diagnostics["tool_errors"], {})

        self.assertEqual(context.metadata["mcp_exposure"], "direct")
        self.assertEqual(context.metadata["mcp_server_count"], 1)
        self.assertEqual(context.metadata["mcp_tool_count"], 3)
        self.assertIs(context.metadata["mcp_only_tools"], False)
        self.assertEqual(context.metadata["mcp_servers"][0]["state"], "connected")
        self.assertEqual(context.metadata["mcp_servers"][0]["visible_tools"], visible)
        session = json.loads((self.logs_dir / "session.json").read_text())
        self.assertEqual(session["mcp_exposure"], "direct")
        self.assertEqual(session["mcp_server_count"], 1)
        self.assertEqual(session["mcp_tool_count"], 3)

    async def test_streamable_http_server_with_headers_exposes_three_tools(self):
        self.env.server_tools["calendar"] = [
            "create_event",
            "list_events",
            "delete_event",
        ]
        with patch.dict(os.environ, {"CALENDAR_TOKEN": "tok-123"}):
            agent = self.new_agent(
                [
                    {
                        "name": "calendar",
                        "transport": "streamable-http",
                        "url": "http://calendar.test:8765/mcp",
                        "headers": {"Authorization": "${CALENDAR_TOKEN}"},
                    }
                ]
            )
            context = self.new_context()
            await agent.run("use the calendar tools", self.env, context)

        mcp_config = json.loads(
            self.env.files["/logs/agent/kiana/mcp.json"].decode("utf-8")
        )
        self.assertEqual(
            mcp_config,
            {
                "mcpServers": {
                    "calendar": {
                        "type": "streamable-http",
                        "url": "http://calendar.test:8765/mcp",
                        "exposure": "direct",
                        "headers": {"Authorization": "${MCP_AUTH_TEST_0_0}"},
                    }
                }
            },
        )
        self.assertEqual(self.env.kiana_envs[0]["MCP_AUTH_TEST_0_0"], "tok-123")

        first_request = self.env.requests[0]
        visible = [
            "mcp__calendar__create_event",
            "mcp__calendar__list_events",
            "mcp__calendar__delete_event",
        ]
        for name in visible:
            self.assertIn(name, first_request["tools"])
        self.assertEqual(self.env.tool_calls, ["mcp__calendar__create_event"])
        self.assertEqual(context.metadata["mcp_exposure"], "direct")
        self.assertEqual(context.metadata["mcp_tool_count"], 3)
        self.assertEqual(context.metadata["mcp_servers"][0]["state"], "connected")

    async def test_server_failure_is_infrastructure_error_without_model_request(self):
        self.env.server_tools["broken"] = []
        self.env.mcp_reports["broken"] = {
            "state": "error",
            "error": "connection refused",
            "tools": [],
            "enabled": True,
            "exposure": "direct",
            "toolExposure": {},
        }
        self.env.mcp_list_return_code = 0
        agent = self.new_agent(
            [
                {
                    "name": "broken",
                    "transport": "stdio",
                    "command": "python3",
                    "args": ["missing.py"],
                }
            ]
        )
        context = self.new_context()
        with self.assertRaises(kiana_agent.McpInfrastructureError) as raised:
            await agent.run("should not start", self.env, context)

        self.assertIn("broken", str(raised.exception))
        self.assertEqual(self.env.kiana_commands, [])
        self.assertEqual(self.env.requests, [])
        self.assertEqual(self.env.tool_calls, [])
        self.assertEqual(context.model_usage, {})
        self.assertEqual(context.metadata["mcp_exposure"], "direct")
        self.assertEqual(context.metadata["mcp_server_count"], 1)
        self.assertEqual(context.metadata["mcp_tool_count"], 0)
        self.assertIn("broken", context.metadata["mcp_error"])
        self.assertEqual(context.metadata["mcp_servers"][0]["state"], "error")
        self.assertEqual(
            harbor_receipts.terminal_status("McpInfrastructureError", None),
            "infra_error",
        )

    async def test_mcp_only_tools_flag_removes_builtin_tools(self):
        self.env.server_tools["office"] = ["read_doc", "write_doc"]
        with patch.dict(os.environ, {"KIANA_MCP_ONLY_TOOLS": "1"}):
            agent = self.new_agent(
                [
                    {
                        "name": "office",
                        "transport": "stdio",
                        "command": "python3",
                        "args": ["server.py"],
                    }
                ]
            )
            context = self.new_context()
            await agent.run("mcp only", self.env, context)

        command = self.env.kiana_commands[0]
        self.assertIn("--no-builtin-tools", command)
        tools = self.env.requests[0]["tools"]
        self.assertIn("mcp__office__read_doc", tools)
        self.assertIn("mcp__office__write_doc", tools)
        for builtin in ("bash", "read", "write", "edit", "grep", "find", "ls"):
            self.assertNotIn(builtin, tools)
        self.assertIs(context.metadata["mcp_only_tools"], True)

    async def test_offline_policy_request_has_no_web_search_tools(self):
        self.env.server_tools["office"] = ["read_doc", "write_doc", "list_docs"]
        agent = self.new_agent(
            [
                {
                    "name": "office",
                    "transport": "stdio",
                    "command": "python3",
                    "args": ["server.py"],
                }
            ]
        )
        await agent.set_web_tools_disabled(True, self.env)
        context = self.new_context()
        await agent.run("offline task", self.env, context)

        tools = self.env.requests[0]["tools"]
        self.assertNotIn("web_search", tools)
        self.assertNotIn("web_fetch", tools)
        self.assertIn("mcp__office__read_doc", tools)
        self.assertIs(context.metadata["web_tools_disabled_by_policy"], True)

    async def test_no_mcp_task_keeps_exact_legacy_launch_flags(self):
        agent = self.new_agent([])
        context = self.new_context()
        await agent.run("plain task", self.env, context)

        command = self.env.kiana_commands[0]
        session_id = re.search(r"--session-id\s+(\S+)", command).group(1)
        expected = (
            "KIANA_CODING_AGENT_DIR=/logs/agent/kiana /opt/kiana/kiana "
            "--provider harbor --model test-model --permission-mode bypass "
            "--no-extensions --no-mcp --no-skills --no-context-files --offline "
            "--mode json "
            f"--session-id {session_id} --session-dir /logs/agent/sessions "
            "--thinking low --max-turns 60 --max-wall-clock-ms 720000 "
            "--loop-guard-stop "
            '-p "$(cat /logs/agent/instruction.md)" < /dev/null '
            "> /logs/agent/kiana.jsonl 2> /logs/agent/kiana.stderr.log"
        )
        self.assertEqual(command, expected)
        self.assertNotIn("/logs/agent/kiana/mcp.json", self.env.files)
        self.assertNotIn("/logs/agent/kiana/settings.json", self.env.files)
        self.assertFalse(any(" mcp list --json" in cmd for cmd in self.env.commands))
        self.assertNotIn("mcp_exposure", context.metadata)
        # 旧路径仍然只有内建工具和联网工具。
        self.assertIn("bash", self.env.requests[0]["tools"])
        self.assertIn("web_search", self.env.requests[0]["tools"])

    async def test_legacy_sse_server_rejected_before_model_request(self):
        agent = self.new_agent(
            [
                {
                    "name": "old",
                    "transport": "sse",
                    "url": "http://old.test/sse",
                }
            ]
        )
        context = self.new_context()
        with self.assertRaises(kiana_agent.McpInfrastructureError):
            await agent.run("should not start", self.env, context)
        self.assertEqual(self.env.kiana_commands, [])
        self.assertEqual(self.env.requests, [])
        self.assertIn("sse", context.metadata["mcp_error"])

    def test_runner_reads_task_mcp_servers_and_records_manifest_fields(self):
        dataset = self.root / "dataset"
        task_dir = dataset / "office"
        task_dir.mkdir(parents=True)
        (task_dir / "task.toml").write_text(
            "schema_version = '1.1'\n"
            "\n"
            "[[environment.mcp_servers]]\n"
            'name = "office"\n'
            'transport = "stdio"\n'
            'command = "python3"\n'
            'args = ["server.py"]\n'
            "\n"
            "[[environment.mcp_servers]]\n"
            'name = "calendar"\n'
            'transport = "http"\n'
            'url = "http://calendar.test/mcp"\n',
            encoding="utf-8",
        )
        self.assertEqual(
            runner.read_task_mcp_servers(dataset, "office"),
            [
                {"name": "office", "transport": "stdio"},
                {"name": "calendar", "transport": "streamable-http"},
            ],
        )
        self.assertEqual(runner.read_task_mcp_servers(dataset, "missing"), [])

        binary = self.root / "kiana"
        binary.write_bytes(b"binary")
        _, env = runner.build_harbor_cmd(
            "kiana",
            dataset,
            ["office"],
            self.root / "job",
            "workbuddy/deepseek-v4.1-flash",
            "http://host.docker.internal:3426",
            1,
            1,
            "ANTHROPIC_AUTH_TOKEN",
            "OPENAI_API_KEY",
            "openai_responses",
            1.5,
            "low",
            60,
            "trial-1",
            mcp_only_tools=True,
        )
        self.assertEqual(env["KIANA_MCP_ONLY_TOOLS"], "1")
        with patch.dict(os.environ, {"KIANA_MCP_ONLY_TOOLS": "1"}):
            _, env = runner.build_harbor_cmd(
                "kiana",
                dataset,
                ["office"],
                self.root / "job",
                "workbuddy/deepseek-v4.1-flash",
                "http://host.docker.internal:3426",
                1,
                1,
                "ANTHROPIC_AUTH_TOKEN",
                "OPENAI_API_KEY",
                "openai_responses",
                1.5,
                "low",
                60,
                "trial-2",
            )
        self.assertNotIn("KIANA_MCP_ONLY_TOOLS", env)

        data_root = self.root / "data"
        argv = [
            "run_differential_harbor.py",
            "--dataset",
            str(dataset),
            "--data-root",
            str(data_root),
            "--run-id",
            "mcp-run",
            "--env-file",
            "",
            "--agents",
            "kiana",
            "--task",
            "office",
            "--k",
            "1",
            "--mcp-only-tools",
            "--dry-run",
        ]
        with patch.object(sys, "argv", argv), patch.dict(
            os.environ, {"KIANA_BINARY": str(binary)}
        ), redirect_stdout(io.StringIO()):
            self.assertEqual(runner.main(), 0)
        manifest = json.loads(
            (data_root / "runs" / "mcp-run" / "run_manifest.json").read_text()
        )
        self.assertEqual(manifest["mcp_exposure"], "direct")
        self.assertIs(manifest["mcp_only_tools"], True)
        self.assertEqual(
            manifest["task_mcp_servers"],
            {
                "office": [
                    {"name": "office", "transport": "stdio"},
                    {"name": "calendar", "transport": "streamable-http"},
                ]
            },
        )

    def test_receipt_maps_mcp_failure_to_infra_error_and_keeps_metadata(self):
        dataset = self.root / "dataset"
        (dataset / "office").mkdir(parents=True)
        trial = {"trial_id": "kiana__office", "product": "kiana", "task": "office"}
        job_dir = self.root / "job"
        result_path = job_dir / "timestamp" / "office__trial" / "result.json"
        result_path.parent.mkdir(parents=True)
        result_path.write_text(
            json.dumps(
                {
                    "task_id": {"path": str(dataset / "office")},
                    "trial_name": "office__trial",
                    "id": "abc",
                    "agent_info": {"name": "kiana"},
                    "config": {"agent": {"name": "kiana_agent:KianaAgent"}},
                    "agent_result": {
                        "cost_usd": None,
                        "metadata": {
                            "eval_tier": "short",
                            "mcp_exposure": "direct",
                            "mcp_server_count": 1,
                            "mcp_tool_count": 0,
                            "mcp_only_tools": False,
                            "mcp_servers": [{"name": "broken", "state": "error"}],
                            "mcp_error": "MCP server 'broken' did not connect",
                            "web_tools_disabled_by_policy": True,
                        },
                    },
                    "exception_info": {"exception_type": "McpInfrastructureError"},
                    "verifier_result": None,
                    "finished_at": "2026-12-26T00:00:00Z",
                }
            ),
            encoding="utf-8",
        )
        receipt = harbor_receipts.receipt_for(trial, job_dir, dataset)
        self.assertIsNotNone(receipt)
        self.assertEqual(receipt["status"], "infra_error")
        self.assertEqual(receipt["mcp_exposure"], "direct")
        self.assertEqual(receipt["mcp_server_count"], 1)
        self.assertEqual(receipt["mcp_tool_count"], 0)
        self.assertIs(receipt["mcp_only_tools"], False)
        self.assertIn("broken", receipt["mcp_error"])
        self.assertIs(receipt["web_tools_disabled_by_policy"], True)


if __name__ == "__main__":
    unittest.main()
