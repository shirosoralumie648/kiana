"""Native session transport for Work evaluations, with a disposable Docker run per turn."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time
import uuid


MODEL_CATALOG = Path(__file__).resolve().parents[1] / "adapters/harbor/gateway_models.json"
# Non-secret placeholder placed inside the container when the host proxy injects auth.
PROXY_KEY_PLACEHOLDER = "eval-proxy-injected"


def gateway_profile(model):
    return json.loads(MODEL_CATALOG.read_text()).get(model)


class NativeProtocolError(RuntimeError):
    pass


def events(text):
    try:
        data = json.loads(text)
    except ValueError:
        data = []
        for line in text.splitlines():
            try:
                data.append(json.loads(line))
            except ValueError:
                continue
    return [item for item in (data if isinstance(data, list) else [data]) if isinstance(item, dict)]


class NativeClient:
    def __init__(self, product, model, invoke, reasoning_effort="low"):
        if product not in ("codex", "kiana", "claude-code"):
            raise ValueError("unknown native product")
        self.product = product
        self.model = model
        self.invoke = invoke
        profile = gateway_profile(model)
        self.requested_effort = reasoning_effort
        self.effort = profile["ultraEffort"] if profile and reasoning_effort == "ultra" else reasoning_effort
        if profile and self.effort not in profile["reasoningLevels"]:
            raise ValueError(f"{model} does not advertise effort {reasoning_effort!r}")
        if profile and self.effort == "none" and product == "claude-code":
            raise ValueError("Claude Code --effort does not expose none")
        if self.effort == "none" and product == "kiana":
            self.effort = "off"
        self.sessions = {}
        self.work_ids = {}

    def turn(self, prompt, channel="main", *, work=None):
        previous = self.sessions.get(channel)
        session = previous or str(uuid.uuid4())
        work_id = None
        if work and self.product != "kiana":
            raise ValueError("native Work focus is available on Kiana")
        if self.product == "kiana":
            argv = ["kiana", "--session-id", session, "--provider", "eval", "--model", self.model,
                    "--thinking", self.effort, "--permission-mode", "bypass", "--no-extensions", "--no-mcp",
                    "--offline", "--output-format", "json", "-p"]
            if work is not None:
                if work not in ("A", "B"):
                    raise ValueError("unknown fixture Work name")
                key = (session, work)
                if key not in self.work_ids:
                    created = self.invoke([*argv, f"/work create Evaluation task {work}"], None)
                    replies = events(created.stdout)
                    reply = replies[-1] if replies else {}
                    match = re.match(r"Created work ([0-9]+) \(", reply.get("result", ""))
                    if (created.returncode or not match or reply.get("session_id") != session
                            or reply.get("num_turns") != 0 or reply.get("subtype") != "success"):
                        raise NativeProtocolError("Kiana did not attest Work creation")
                    self.work_ids[key] = int(match[1])
                work_id = self.work_ids[key]
                argv.extend([f"/work use {work_id}", "/work focus"])
            argv.append(prompt)
        elif self.product == "claude-code":
            argv = ["claude", "-p", "--output-format", "json", "--model", self.model, "--effort", self.effort,
                    "--permission-mode", "bypassPermissions", "--resume" if previous else "--session-id",
                    session, prompt]
        else:
            argv = ["codex", "exec"]
            if previous:
                argv.append("resume")
            argv.extend(["--json", "--skip-git-repo-check", "--dangerously-bypass-approvals-and-sandbox",
                         "-m", self.model, "-c", "model_reasoning_effort=" + json.dumps(self.effort)])
            if previous:
                argv.append(previous)
            argv.append(prompt)
        start = time.monotonic()
        process = self.invoke(argv, None)
        data = events(process.stdout)
        if process.returncode:
            raise NativeProtocolError(f"{self.product} exited {process.returncode}; inspect the trial logs")
        if self.product == "codex":
            starts = [e["thread_id"] for e in data if e.get("type") == "thread.started" and e.get("thread_id")]
            terminal = [e for e in data if e.get("type") in ("turn.completed", "turn.failed")]
            if len(starts) != 1 or len(terminal) != 1 or terminal[0]["type"] != "turn.completed":
                raise NativeProtocolError("Codex did not attest a completed turn and thread")
            actual = starts[0]
            result = terminal[0]
        else:
            terminal = [e for e in data if e.get("type") == "result"]
            if work_id is not None:
                prefix = terminal[:2]
                if len(prefix) != 2 or any(
                    e.get("result") != f"Active work: {work_id}" or e.get("num_turns") != 0
                    or e.get("session_id") != session or e.get("subtype") != "success" for e in prefix
                ):
                    raise NativeProtocolError("Kiana did not attest Work focus before the agent turn")
                terminal = terminal[2:]
            if len(terminal) != 1 or terminal[0].get("subtype") != "success" or terminal[0].get("is_error"):
                raise NativeProtocolError(f"{self.product} did not attest a successful result")
            result = terminal[0]
            actual = result.get("session_id")
        try:
            uuid.UUID(actual)
        except (AttributeError, ValueError, TypeError) as error:
            raise NativeProtocolError("missing native session UUID") from error
        if (self.product != "codex" and actual != session) or (previous and actual != previous):
            raise NativeProtocolError("native session identity changed during resume")
        self.sessions[channel] = actual
        return {"product": self.product, "channel": channel, "session_id": actual, "resumed": bool(previous),
                "work_id": work_id, "usage": result.get("usage"), "elapsed_seconds": round(time.monotonic() - start, 3)}


class DockerTrial:
    """The only host directories exposed to the actor are this trial's seed copy and fresh HOME."""

    def __init__(self, seed: Path, output: Path, product: str, model: str, image: str, base_url: str,
                 timeout: int = 600, network: str = "bridge", reasoning_effort: str = "low",
                 key_via_proxy: bool = False, proxy_key_placeholder: str = PROXY_KEY_PLACEHOLDER):
        if network in ("host", "none") or network.startswith("container:"):
            raise ValueError("the model network must be an isolated Docker bridge")
        if not base_url.startswith(("https://", "http://")):
            raise ValueError("expected model gateway URL")
        self.output = Path(output).resolve()
        self.output.mkdir(parents=True, exist_ok=True, mode=0o700)
        self.work = self.output / "workspace"
        self.home = self.output / "home"
        self.home.mkdir(mode=0o700)
        shutil.copytree(seed, self.work, symlinks=True)
        self.client = NativeClient(product, model, self.invoke, reasoning_effort)
        self.image = image
        self.network = network
        self.timeout = timeout
        self.deadline = None
        self.counter = 0
        self.extra_env = {}
        self.key_via_proxy = key_via_proxy
        self.key_placeholder = proxy_key_placeholder
        self.key = "OPENAI_API_KEY" if product == "codex" else "ANTHROPIC_AUTH_TOKEN"
        base_url = base_url.rstrip("/")
        if product == "kiana":
            config = self.home / ".kiana" / "agent"
            config.mkdir(parents=True)
            provider = {"name": "Evaluation gateway", "baseUrl": base_url, "api": "anthropic-messages",
                        "apiKey": "$ANTHROPIC_AUTH_TOKEN", "authHeader": True, "models": [
                            {"id": model, "name": model, "contextWindow": 1000000, "maxTokens": 128000,
                             "reasoning": True, "input": ["text"]}]}
            profile = gateway_profile(model)
            if profile:
                provider["models"] = [profile["model"]]
            (config / "models.json").write_text(json.dumps({"providers": {"eval": provider}}))
            self.extra_env = {"KIANA_CODING_AGENT_DIR": "/eval-home/.kiana/agent",
                              "KIANA_CONTINUITY_WORK": "1"}
        elif product == "claude-code":
            self.extra_env = {"ANTHROPIC_BASE_URL": base_url, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"}
        else:
            config = self.home / ".codex"
            config.mkdir()
            (config / "config.toml").write_text(
                'model_provider = "eval"\n[model_providers.eval]\nname = "Evaluation Gateway"\n'
                'wire_api = "responses"\nenv_key = "OPENAI_API_KEY"\nbase_url = ' + json.dumps(base_url + "/v1") + "\n"
            )

    def _run(self, command, data, *, agent, timeout=None):
        if agent and not self.key_via_proxy and not os.environ.get(self.key):
            raise ValueError(f"missing {self.key} in runner environment")
        uid, gid = os.getuid(), os.getgid()
        if not uid:
            raise ValueError("start the runner under a non-root user for writable per-trial mounts")
        name = "kiana-native-" + uuid.uuid4().hex
        argv = ["docker", "run", "--pull=never", "--rm", "--name", name, "--read-only", "--cap-drop", "ALL",
                "--security-opt", "no-new-privileges", "--user", f"{uid}:{gid}", "--pids-limit", "256",
                "--memory", "2g", "--cpus", "2", "--tmpfs", "/tmp:rw,exec,nosuid,nodev,size=768m,mode=1777",
                "--network", self.network if agent else "none", "--workdir", "/workspace", "--entrypoint", command[0]]
        if data is not None:
            argv.append("-i")
        argv.extend(["--mount", f"type=bind,src={self.work},dst=/workspace" + ("" if agent else ",readonly")])
        if agent:
            # In proxy-injected mode pass the literal placeholder (`--env KEY=value`) so
            # Docker never copies the host's real secret env var into the container.
            key_arg = f"{self.key}={self.key_placeholder}" if self.key_via_proxy else self.key
            argv.extend(["--mount", f"type=bind,src={self.home},dst=/eval-home", "--env", "HOME=/eval-home",
                         "--add-host", "host.docker.internal:host-gateway", "--env", key_arg])
            for key, value in self.extra_env.items():
                argv.extend(["--env", f"{key}={value}"])
        argv.extend([self.image, *command[1:]])
        limit = timeout or self.timeout
        if self.deadline is not None:
            limit = min(limit, self.deadline - time.monotonic())
            if limit <= 0:
                raise subprocess.TimeoutExpired(command[0], self.timeout)
        try:
            return subprocess.run(argv, input=data, capture_output=True, text=True, errors="replace",
                                  timeout=limit)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            subprocess.run(["docker", "rm", "-f", name], capture_output=True, check=False)
            raise

    def invoke(self, argv, stdin=None):
        self.counter += 1
        try:
            result = self._run(argv, stdin, agent=True)
        except subprocess.TimeoutExpired as error:
            self._write_turn_logs(error.stdout, error.stderr)
            raise
        self._write_turn_logs(result.stdout, result.stderr)
        return result

    def _write_turn_logs(self, stdout, stderr):
        for extension, content in (("stdout", stdout), ("stderr", stderr)):
            path = self.output / f"turn-{self.counter:03d}.{extension}"
            with path.open("x", encoding="utf-8") as log:
                log.write(content.decode("utf-8", errors="replace") if isinstance(content, bytes) else content or "")

    def grade(self, suite: Path, phase: str | None = None):
        # Stream the protected grader via stdin. After Python has read the script,
        # candidate subprocesses have neither grader files nor model credentials.
        cmd = ["python3", "-IB", "-", "--workspace", "/workspace"]
        if phase is not None:
            cmd.extend(["--phase", phase])
        try:
            result = self._run(cmd, (Path(suite) / "grader.py").read_text(), agent=False, timeout=120)
        except subprocess.TimeoutExpired as error:
            if self.deadline is not None and self.deadline <= time.monotonic():
                raise
            raise RuntimeError("isolated verifier timed out") from error
        if result.returncode not in (0, 1):
            raise RuntimeError(f"isolated verifier exited {result.returncode}")
        report = json.loads(result.stdout)
        if type(report.get("passed")) is not bool or (result.returncode == 0) != report["passed"]:
            raise ValueError("inconsistent verifier exit and result")
        return report
