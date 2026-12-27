"""Harbor 多步续会话适配器测试。

用假的 harbor 模块和假容器驱动 KianaAgent，不依赖真实 Harbor、Docker 或模型服务。
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import sys
import tempfile
import types
import unittest
from enum import Enum
from pathlib import Path, PurePosixPath
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
ADAPTER_PATH = ROOT / "evals" / "adapters" / "harbor" / "kiana_agent.py"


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
            "test_harbor_resume_kiana_agent", ADAPTER_PATH
        )
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


kiana_agent = _load_adapter()

# 每步假模型用量：(未缓存 input, cacheRead, cacheWrite, output, cost_usd)
STEP_USAGE = [
    (100, 10, 5, 20, 0.01),
    (200, 20, 0, 40, 0.02),
    (300, 30, 0, 60, 0.03),
]


class FakeExecResult:
    def __init__(self, return_code=0, stdout="", stderr=""):
        self.return_code = return_code
        self.stdout = stdout
        self.stderr = stderr


class FakeEnvironment:
    """模拟容器文件系统和 Kiana CLI；会话状态保存在 session-dir 的 JSONL 里。"""

    def __init__(self):
        self.os = kiana_agent.TaskOS.LINUX
        self.files: dict[str, bytes] = {
            "/logs/agent/ca-certificates.crt": b"ca",
        }
        self.dirs = {"/logs/agent", "/logs/agent/kiana", "/logs/agent/sessions"}
        self.commands: list[str] = []
        self.kiana_commands: list[str] = []
        self.requests: list[dict] = []
        self.probe_unknown = False
        self.mismatch_result_session_id: str | None = None
        self.omit_result_session_id = False
        self._run_count = 0

    async def upload_file(self, source_path: str, target_path: str) -> None:
        self.files[target_path] = Path(source_path).read_bytes()

    async def download_file(self, source_path: str, target_path: str) -> None:
        if source_path not in self.files:
            raise FileNotFoundError(source_path)
        target = Path(target_path)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(self.files[source_path])

    def wipe_agent_dir(self) -> None:
        """模拟 Harbor 非续会话步骤前清空容器 /logs/agent。"""
        for path in list(self.files):
            if path.startswith("/logs/agent/"):
                self.files.pop(path)
        self.dirs = {"/logs/agent"}

    def find_session_files(self, session_id: str | None = None) -> list[str]:
        prefix = "/logs/agent/sessions/"
        found = []
        for path, data in self.files.items():
            if not path.startswith(prefix) or not path.endswith(".jsonl"):
                continue
            text = data.decode("utf-8", errors="replace")
            if session_id is None or session_id in path or session_id in text:
                found.append(path)
        return sorted(found)

    def _load_history(self, path: str) -> list[dict]:
        history: list[dict] = []
        text = self.files[path].decode("utf-8", errors="replace")
        for line in text.splitlines():
            if not line.strip():
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if event.get("type") == "message_end":
                message = event.get("message") or {}
                if message.get("role") in ("user", "assistant"):
                    history.append(message)
        return history

    async def exec(self, command: str, env=None, timeout_sec=None) -> FakeExecResult:
        self.commands.append(command)

        if command.startswith("mkdir -p "):
            for raw in command[len("mkdir -p ") :].split():
                path = raw.strip("'\"")
                self.dirs.add(path)
                parent = path
                while parent not in ("", "/"):
                    parent = parent.rsplit("/", 1)[0] or "/"
                    self.dirs.add(parent)
            return FakeExecResult()

        if "KIANA_SESSION_PRESENT" in command:
            if self.probe_unknown:
                return FakeExecResult()
            match = re.search(r"grep -qF -- (\S+) (\S+)/\*\.jsonl", command)
            if not match:
                return FakeExecResult()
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
            return FakeExecResult(
                stdout="KIANA_SESSION_PRESENT\n"
                if present
                else "KIANA_SESSION_MISSING\n"
            )

        if "--list-models harbor" in command:
            return FakeExecResult(stdout="harbor/test-model\n")

        if "--version" in command:
            return FakeExecResult(stdout="kiana test 0.1\n")

        if "--mode json" in command and "--session-id" in command:
            return self._run_kiana(command)

        return FakeExecResult()

    def _run_kiana(self, command: str) -> FakeExecResult:
        self.kiana_commands.append(command)
        session_id = re.search(r"--session-id\s+(\S+)", command).group(1)
        session_dir = re.search(r"--session-dir\s+(\S+)", command).group(1)
        out_match = re.search(r">\s+(\S+)\s+2>\s+(\S+)", command)
        assert out_match is not None, command
        remote_jsonl, remote_stderr = out_match.groups()

        instruction = self.files["/logs/agent/instruction.md"].decode("utf-8")
        existing = self.find_session_files(session_id)
        stderr = ""
        if existing:
            session_path = existing[0]
            history = self._load_history(session_path)
            session_lines = self.files[session_path].decode("utf-8").splitlines()
        else:
            history = []
            session_path = f"{session_dir.rstrip('/')}/2026-01-01T00-00-00-000Z_{session_id}.jsonl"
            header = {
                "type": "session",
                "version": 3,
                "id": session_id,
                "timestamp": "2026-01-01T00:00:00.000Z",
                "cwd": "/app",
            }
            session_lines = [json.dumps(header, separators=(",", ":"))]
            stderr = (
                f"Warning: No project session found with id '{session_id}'; "
                "creating a new session with that id.\n"
            )

        self._run_count += 1
        run_no = self._run_count
        input_tokens, cache_read, cache_write, output_tokens, cost = STEP_USAGE[
            (run_no - 1) % len(STEP_USAGE)
        ]

        user_event = {
            "type": "message_end",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": instruction}],
            },
        }
        reply = f"reply-{run_no} to {instruction}"
        assistant_message = {
            "role": "assistant",
            "content": [{"type": "text", "text": reply}],
            "usage": {
                "input": input_tokens,
                "cacheRead": cache_read,
                "cacheWrite": cache_write,
                "output": output_tokens,
                "cost": {"total": cost},
            },
        }
        assistant_event = {
            "type": "message_end",
            "message": assistant_message,
        }

        request_history = history + [user_event["message"]]
        self.requests.append(
            {
                "session_id": session_id,
                "session_dir": session_dir,
                "instruction": instruction,
                "messages": request_history,
            }
        )

        result_session_id = (
            self.mismatch_result_session_id
            if self.mismatch_result_session_id is not None
            else session_id
        )
        result_event = {
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "result": reply,
            "session_id": result_session_id,
            "num_turns": 1,
            "total_cost_usd": cost,
            "usage": {
                "input_tokens": input_tokens,
                "cache_read_input_tokens": cache_read,
                "cache_creation_input_tokens": cache_write,
                "output_tokens": output_tokens,
            },
            "stop_reason": "end_turn",
        }
        if self.omit_result_session_id:
            result_event.pop("session_id")

        jsonl_lines = [
            session_lines[0],
            json.dumps(user_event),
            json.dumps(assistant_event),
            json.dumps(result_event),
        ]
        self.files[remote_jsonl] = ("\n".join(jsonl_lines) + "\n").encode("utf-8")
        self.files[remote_stderr] = stderr.encode("utf-8")
        session_lines.extend([json.dumps(user_event), json.dumps(assistant_event)])
        self.files[session_path] = ("\n".join(session_lines) + "\n").encode("utf-8")
        return FakeExecResult()


def _read_events(path: Path) -> list[dict]:
    events = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip():
            events.append(json.loads(line))
    return events


def _usage_from_events(events: list[dict]) -> dict:
    usage = {
        "n_input_tokens": 0,
        "n_cache_tokens": 0,
        "uncached_input_tokens": 0,
        "cache_write_tokens": 0,
        "n_output_tokens": 0,
        "cost_usd": 0.0,
    }
    for event in events:
        if event.get("type") != "message_end":
            continue
        message = event.get("message") or {}
        if message.get("role") != "assistant":
            continue
        raw = message.get("usage") or {}
        uncached = int(raw.get("input") or 0)
        cache_read = int(raw.get("cacheRead") or 0)
        cache_write = int(raw.get("cacheWrite") or 0)
        usage["uncached_input_tokens"] += uncached
        usage["n_cache_tokens"] += cache_read
        usage["cache_write_tokens"] += cache_write
        usage["n_input_tokens"] += uncached + cache_read + cache_write
        usage["n_output_tokens"] += int(raw.get("output") or 0)
        usage["cost_usd"] += float((raw.get("cost") or {}).get("total") or 0.0)
    usage["cost_usd"] = round(usage["cost_usd"], 12)
    return usage


class HarborResumeTests(unittest.IsolatedAsyncioTestCase):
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
            },
        )
        env_patcher.start()
        self.addCleanup(env_patcher.stop)
        self.agent = kiana_agent.KianaAgent(
            logs_dir=self.logs_dir, model_name="test-model"
        )

    def new_context(self):
        return kiana_agent.AgentContext()

    def session_ids_from_commands(self) -> list[str]:
        return [
            re.search(r"--session-id\s+(\S+)", command).group(1)
            for command in self.env.kiana_commands
        ]

    def test_capabilities_declare_resume(self):
        self.assertTrue(kiana_agent.KianaAgent.capabilities.resume)
        self.assertTrue(kiana_agent.KianaAgent.capabilities.base_url)

    async def test_three_step_resume_shares_session_and_conversation(self):
        contexts = [self.new_context() for _ in range(3)]
        await self.agent.run("step one", self.env, contexts[0])
        await self.agent.resume("step two", self.env, contexts[1])
        await self.agent.resume("step three", self.env, contexts[2])

        session_ids = self.session_ids_from_commands()
        self.assertEqual(len(session_ids), 3)
        self.assertEqual(len(set(session_ids)), 1)
        self.assertTrue(re.fullmatch(r"[0-9a-f-]{36}", session_ids[0]))
        session_dirs = [
            re.search(r"--session-dir\s+(\S+)", command).group(1)
            for command in self.env.kiana_commands
        ]
        self.assertEqual(set(session_dirs), {"/logs/agent/sessions"})
        self.assertTrue(session_dirs[0].startswith("/logs/agent/"))

        # 假模型收到的第三次请求必须带上前两步的对话。
        self.assertEqual(len(self.env.requests), 3)
        third_messages = self.env.requests[2]["messages"]
        texts = [
            part.get("text")
            for message in third_messages
            for part in (message.get("content") or [])
            if isinstance(part, dict)
        ]
        self.assertIn("step one", texts)
        self.assertIn("reply-1 to step one", texts)
        self.assertIn("step two", texts)
        self.assertIn("reply-2 to step two", texts)
        self.assertIn("step three", texts)
        self.assertEqual(self.env.requests[2]["session_id"], session_ids[0])

        # 三步各写一份 JSONL，每份只统计本步用量。
        jsonl_paths = [
            self.logs_dir / "kiana.jsonl",
            self.logs_dir / "kiana.step-02.jsonl",
            self.logs_dir / "kiana.step-03.jsonl",
        ]
        for path in jsonl_paths:
            self.assertTrue(path.is_file(), path)
        self.assertEqual(
            sorted(self.logs_dir.glob("kiana*.jsonl")),
            sorted(jsonl_paths),
        )

        step_usages = []
        for path in jsonl_paths:
            events = _read_events(path)
            self.assertEqual(events[0]["type"], "session")
            self.assertEqual(events[0]["id"], session_ids[0])
            result_events = [event for event in events if event.get("type") == "result"]
            self.assertEqual(len(result_events), 1)
            self.assertEqual(result_events[0]["session_id"], session_ids[0])
            step_usages.append(_usage_from_events(events))

        for index, context in enumerate(contexts):
            expected = step_usages[index]
            self.assertEqual(context.n_input_tokens, expected["n_input_tokens"])
            self.assertEqual(context.n_cache_tokens, expected["n_cache_tokens"])
            self.assertEqual(context.n_output_tokens, expected["n_output_tokens"])
            self.assertAlmostEqual(context.cost_usd, expected["cost_usd"])
            self.assertNotIn(
                "step one",
                " ".join(
                    str(event)
                    for event in _read_events(jsonl_paths[index])
                )
                if index > 0
                else "",
            )

        # Harbor 按步汇总：总和等于三份 JSONL 相加，没有把旧对话重复算进来。
        total_input = sum(item["n_input_tokens"] for item in step_usages)
        total_cache = sum(item["n_cache_tokens"] for item in step_usages)
        total_output = sum(item["n_output_tokens"] for item in step_usages)
        total_cost = round(sum(item["cost_usd"] for item in step_usages), 12)
        self.assertEqual(sum(ctx.n_input_tokens for ctx in contexts), total_input)
        self.assertEqual(sum(ctx.n_cache_tokens for ctx in contexts), total_cache)
        self.assertEqual(sum(ctx.n_output_tokens for ctx in contexts), total_output)
        self.assertAlmostEqual(sum(ctx.cost_usd for ctx in contexts), total_cost)

        state = json.loads((self.logs_dir / "session.json").read_text())
        self.assertEqual(state["session_id"], session_ids[0])
        self.assertEqual([step["step"] for step in state["steps"]], [1, 2, 3])
        self.assertEqual(
            [step["session_id"] for step in state["steps"]],
            [session_ids[0]] * 3,
        )
        self.assertEqual(state["total_usage"]["n_input_tokens"], total_input)
        self.assertEqual(state["total_usage"]["n_cache_tokens"], total_cache)
        self.assertEqual(state["total_usage"]["n_output_tokens"], total_output)
        self.assertAlmostEqual(state["total_usage"]["cost_usd"], total_cost)

        # 会话文件一直放在 agent 目录下，续会话时被保留并追加内容。
        session_files = self.env.find_session_files(session_ids[0])
        self.assertEqual(len(session_files), 1)
        self.assertTrue(session_files[0].startswith("/logs/agent/sessions/"))
        self.assertIn("step three", self.env.files[session_files[0]].decode("utf-8"))

    async def test_missing_session_file_is_infrastructure_error(self):
        first = self.new_context()
        await self.agent.run("step one", self.env, first)
        session_id = self.session_ids_from_commands()[0]
        session_files = self.env.find_session_files(session_id)
        self.assertEqual(len(session_files), 1)
        self.env.files.pop(session_files[0])

        second = self.new_context()
        with self.assertRaisesRegex(RuntimeError, "infrastructure error.*missing"):
            await self.agent.resume("step two", self.env, second)
        self.assertEqual(len(self.env.kiana_commands), 1)
        self.assertEqual(second.n_input_tokens, 0)
        # Harbor 在失败步骤后会调用 populate_context_post_run；不能回填上一步用量。
        self.agent.populate_context_post_run(second)
        self.assertEqual(second.model_usage, {})

    async def test_missing_session_without_probe_still_detected_from_warning(self):
        first = self.new_context()
        await self.agent.run("step one", self.env, first)
        session_id = self.session_ids_from_commands()[0]
        self.env.files.pop(self.env.find_session_files(session_id)[0])
        self.env.probe_unknown = True

        second = self.new_context()
        with self.assertRaisesRegex(RuntimeError, "infrastructure error.*not found"):
            await self.agent.resume("step two", self.env, second)
        self.assertEqual(len(self.env.kiana_commands), 2)

    async def test_resume_verifies_returned_session_id(self):
        first = self.new_context()
        await self.agent.run("step one", self.env, first)
        expected = self.session_ids_from_commands()[0]
        self.env.mismatch_result_session_id = "00000000-0000-4000-8000-000000000000"

        second = self.new_context()
        with self.assertRaisesRegex(RuntimeError, "returned session id.*expected"):
            await self.agent.resume("step two", self.env, second)
        self.assertEqual(len(self.env.kiana_commands), 2)
        self.assertIn(expected, self.env.kiana_commands[1])

    async def test_resume_verifies_header_session_id_too(self):
        first = self.new_context()
        await self.agent.run("step one", self.env, first)
        session_id = self.session_ids_from_commands()[0]
        session_file = self.env.find_session_files(session_id)[0]
        data = self.env.files[session_file].decode("utf-8")
        self.env.files[session_file] = data.replace(
            f'"id":"{session_id}"', '"id":"11111111-1111-4111-8111-111111111111"'
        ).encode("utf-8")

        second = self.new_context()
        with self.assertRaisesRegex(RuntimeError, "returned session id.*expected"):
            await self.agent.resume("step two", self.env, second)

    async def test_without_resume_each_step_starts_a_new_session(self):
        contexts = [self.new_context() for _ in range(3)]
        instructions = ["step one", "step two", "step three"]
        for index, instruction in enumerate(instructions):
            if index > 0:
                self.env.wipe_agent_dir()
            await self.agent.run(instruction, self.env, contexts[index])

        session_ids = self.session_ids_from_commands()
        self.assertEqual(len(session_ids), 3)
        self.assertEqual(len(set(session_ids)), 3)
        for index, (request, instruction) in enumerate(
            zip(self.env.requests, instructions)
        ):
            texts = [
                part.get("text")
                for message in request["messages"]
                for part in (message.get("content") or [])
                if isinstance(part, dict)
            ]
            self.assertEqual(texts, [instruction])
            self.assertEqual(request["session_id"], session_ids[index])

        jsonl_paths = [
            self.logs_dir / "kiana.jsonl",
            self.logs_dir / "kiana.step-02.jsonl",
            self.logs_dir / "kiana.step-03.jsonl",
        ]
        for path, session_id in zip(jsonl_paths, session_ids):
            events = _read_events(path)
            self.assertEqual(events[0]["id"], session_id)
            result = [event for event in events if event.get("type") == "result"][0]
            self.assertEqual(result["session_id"], session_id)

        state = json.loads((self.logs_dir / "session.json").read_text())
        self.assertEqual([step["step"] for step in state["steps"]], [1, 2, 3])
        self.assertEqual(
            [step["session_id"] for step in state["steps"]],
            session_ids,
        )
        self.assertEqual(
            state["total_usage"]["n_input_tokens"],
            sum(ctx.n_input_tokens for ctx in contexts),
        )

    async def test_single_step_outputs_keep_legacy_names_and_shape(self):
        context = self.new_context()
        await self.agent.run("single step", self.env, context)

        self.assertTrue((self.logs_dir / "kiana.jsonl").is_file())
        self.assertTrue((self.logs_dir / "kiana.stderr.log").is_file())
        self.assertTrue((self.logs_dir / "diagnostics.json").is_file())
        self.assertTrue((self.logs_dir / "trajectory.json").is_file())
        self.assertEqual(list(self.logs_dir.glob("kiana.step-*.jsonl")), [])

        diagnostics = json.loads((self.logs_dir / "diagnostics.json").read_text())
        expected_keys = {
            "kiana_version",
            "kiana_binary",
            "kiana_binary_sha256",
            "adapter_checkout_head",
            "model_id",
            "api_format",
            "gateway",
            "permission_mode",
            "thinking",
            "max_turns",
            "max_wall_clock_ms",
            "loop_guard_stop",
            "latency_sec",
            "exit_code",
            "jsonl",
            "stderr",
            "assistant_messages",
            "tool_calls",
            "tool_calls_by_name",
            "tool_errors",
            "compactions",
            "loop_guard_triggered",
            "termination_reason",
            "uncached_input_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "output_tokens",
            "cache_hit_ratio",
            "last_result_event",
        }
        self.assertEqual(set(diagnostics), expected_keys)
        self.assertEqual(diagnostics["jsonl"], str(self.logs_dir / "kiana.jsonl"))
        self.assertEqual(diagnostics["stderr"], str(self.logs_dir / "kiana.stderr.log"))
        self.assertEqual(diagnostics["assistant_messages"], 1)
        self.assertEqual(diagnostics["termination_reason"], "success")

        trajectory = json.loads((self.logs_dir / "trajectory.json").read_text())
        self.assertEqual(set(trajectory), {"agent", "model", "metadata", "messages"})
        self.assertEqual(trajectory["agent"], "kiana")
        self.assertEqual(trajectory["model"], "test-model")
        self.assertEqual(len(trajectory["messages"]), 2)

        self.assertEqual(context.n_input_tokens, 115)
        self.assertEqual(context.n_cache_tokens, 10)
        self.assertEqual(context.n_output_tokens, 20)
        self.assertAlmostEqual(context.cost_usd, 0.01)

        state = json.loads((self.logs_dir / "session.json").read_text())
        self.assertEqual(len(state["steps"]), 1)
        self.assertEqual(state["total_usage"]["n_input_tokens"], 115)

    async def test_resume_without_prior_session_is_infrastructure_error(self):
        with self.assertRaisesRegex(RuntimeError, "no prior session id"):
            await self.agent.resume("step two", self.env, self.new_context())

    async def test_resume_restores_session_state_in_new_adapter_instance(self):
        first = self.new_context()
        await self.agent.run("step one", self.env, first)
        session_id = self.session_ids_from_commands()[0]

        restarted = kiana_agent.KianaAgent(
            logs_dir=self.logs_dir, model_name="test-model"
        )
        second = self.new_context()
        await restarted.resume("step two", self.env, second)

        self.assertEqual(self.session_ids_from_commands(), [session_id, session_id])
        third_messages = self.env.requests[-1]["messages"]
        texts = [
            part.get("text")
            for message in third_messages
            for part in (message.get("content") or [])
            if isinstance(part, dict)
        ]
        self.assertIn("step one", texts)
        self.assertIn("reply-1 to step one", texts)
        self.assertTrue((self.logs_dir / "kiana.step-02.jsonl").is_file())
        state = json.loads((self.logs_dir / "session.json").read_text())
        self.assertEqual([step["step"] for step in state["steps"]], [1, 2])
        self.assertEqual(
            state["total_usage"]["n_input_tokens"],
            first.n_input_tokens + second.n_input_tokens,
        )


if __name__ == "__main__":
    unittest.main()
