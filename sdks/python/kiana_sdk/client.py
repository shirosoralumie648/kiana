"""Subprocess stream-json client, session, and query abstractions for kiana-sdk."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field
from functools import partial
import json
import math
import os
import queue
import signal
import subprocess
import threading
import time
from typing import Any, Callable, Concatenate, Generic, Iterator, Literal, Optional, ParamSpec, TypeVar, overload

from .errors import (
    CiExitCode,
    KianaBinaryNotFoundError,
    KianaCancelledError,
    KianaConfigError,
    KianaProtocolError,
    KianaSdkError,
    KianaTimeoutError,
    assert_result_ok,
    classify_error_info,
    classify_exit_error,
)
from .protocol import (
    ErrorInfo,
    ImageBlock,
    InitializeRequest,
    InitializeResponse,
    InputBlock,
    PermissionEventRecord,
    PermissionOutcome,
    PermissionPromptRequest,
    QueryInput,
    ResultObject,
    TextBlock,
    ToolCallOutput,
    ToolCallRecord,
    ToolCallRequest,
    TurnSummary,
    extract_bash_output_delta,
    extract_text_delta,
    extract_thinking_delta,
)

PermissionHandler = Callable[[PermissionPromptRequest, threading.Event], PermissionOutcome]
ToolHandler = Callable[[ToolCallRequest, threading.Event], ToolCallOutput]
StderrLineCallback = Callable[[str], None]

_STDERR_LIMIT_BYTES = 64 * 1024
_NO_HEADER_PROBE_SECONDS = 0.05


def _dump_json(payload: Any, *, config_field: Optional[str] = None) -> str:
    try:
        return json.dumps(payload, separators=(",", ":"), allow_nan=False)
    except (TypeError, ValueError) as exc:
        message = f"Cannot encode outbound JSON: {exc}"
        if config_field is not None:
            raise KianaConfigError(config_field, message) from exc
        raise KianaProtocolError(message) from exc


@dataclass(frozen=True)
class CapabilitiesConfig:
    """Derive CLI permission and sandbox settings from requested capabilities.

    Write and execution grants select a writable sandbox when no sandbox
    is supplied. Read access is required and execution requires write access.
    Disabling network adds web_fetch and web_search denial rules. Process
    networking and read-only built-in commands are governed by the CLI.
    """

    read_workspace: bool = True
    write_workspace: bool = False
    execute: bool = False
    network: bool = False

    @classmethod
    def read_only(cls) -> CapabilitiesConfig:
        """Return the default read-only capability settings."""
        return cls()

    @classmethod
    def workspace_write(cls) -> CapabilitiesConfig:
        """Request workspace writes with command execution disabled."""
        return cls(write_workspace=True)

    @classmethod
    def workspace_execute(cls) -> CapabilitiesConfig:
        """Request workspace writes and command execution."""
        return cls(write_workspace=True, execute=True)


@dataclass
class KianaOptions:
    """Settings for launching a Kiana headless stream-json subprocess.

    Permissions default to read-only. Pass capabilities to derive the mode,
    or set permission_mode explicitly to override the derived mode.

    Args:
        executable: Binary path or name. Defaults to KIANA_BIN, then kiana.
        cwd: Subprocess working directory.
        env: Environment overrides merged with the parent environment.
        provider: CLI provider selection.
        model: CLI model selection.
        json_schema: Default JSON Schema for structured output.
        extra_args: Additional arguments appended to the generated command.
        capabilities: Declarative settings used to derive permissions and sandbox.
        permission_mode: Explicit CLI permission preset. None enables SDK defaults.
        sandbox: Explicit CLI sandbox mode.
        permission_allow: Rules that allow matching tool operations.
        permission_deny: Rules that deny matching tool operations.
        permission_ask: Rules that prompt for matching tool operations.
        auto_approve_ask: Automatically approve operations that would prompt.
        trust_project: Grant or deny project trust explicitly, or inherit with None.
        add_dirs: Additional directories made available to the CLI workspace.
        tools: Names of tools to expose.
        exclude_tools: Names of tools to exclude.
        no_tools: Disable tools. Incompatible with tools and exclude_tools.
        no_mcp: Disable MCP servers.
        no_extensions: Disable CLI extensions.
        system_prompt: Replacement for the CLI's default system prompt.
        append_system_prompt: Text segments appended to the system prompt.
        thinking: Requested model reasoning effort.
        offline: Pass the CLI's offline flag.
        session_mode: Continue, resume, fork, no-session, or ephemeral mode.
        session_target: Existing session for resume or fork.
        session_id: Explicit ID for a new, forked, or ephemeral session.
        session_dir: Directory for CLI session data.
        max_turns: Positive integer turn limit.
        max_tokens: Positive integer token limit.
        max_cost_usd: Finite positive cost limit in US dollars.
        max_wall_clock_ms: Positive integer wall-clock limit in milliseconds.
        on_permission: Callback for permission prompts forwarded over stdio.
        tool_handlers: Host tool callbacks keyed by their registered names.
        on_stderr_line: Optional callback for each line of subprocess stderr.
        initialize: Optional protocol handshake and host tool registrations.
        startup_timeout: Seconds to wait for startup or initialization.
        graceful_shutdown_timeout: Seconds to wait before terminating the process.
        termination_timeout: Seconds to wait before force-killing the process.
    """

    executable: Optional[str] = None
    cwd: Optional[str] = None
    env: dict[str, str] = field(default_factory=dict)
    provider: Optional[str] = None
    model: Optional[str] = None
    json_schema: Optional[dict[str, Any]] = None
    extra_args: list[str] = field(default_factory=list)
    capabilities: Optional[CapabilitiesConfig] = None
    permission_mode: Optional[str] = None
    sandbox: Optional[str] = None
    permission_allow: list[str] = field(default_factory=list)
    permission_deny: list[str] = field(default_factory=list)
    permission_ask: list[str] = field(default_factory=list)
    auto_approve_ask: bool = False
    trust_project: Optional[bool] = None
    add_dirs: list[str] = field(default_factory=list)
    tools: Optional[list[str]] = None
    exclude_tools: Optional[list[str]] = None
    no_tools: bool = False
    no_mcp: bool = False
    no_extensions: bool = False
    system_prompt: Optional[str] = None
    append_system_prompt: list[str] = field(default_factory=list)
    thinking: Optional[str] = None
    offline: bool = False
    session_mode: Optional[Literal["continue", "resume", "fork", "no-session", "ephemeral"]] = None
    session_target: Optional[str] = None
    session_id: Optional[str] = None
    session_dir: Optional[str] = None
    max_turns: Optional[int] = None
    max_tokens: Optional[int] = None
    max_cost_usd: Optional[float] = None
    max_wall_clock_ms: Optional[int] = None
    on_permission: Optional[PermissionHandler] = None
    tool_handlers: dict[str, ToolHandler] = field(default_factory=dict)
    on_stderr_line: Optional[StderrLineCallback] = None
    initialize: Optional[InitializeRequest] = None
    startup_timeout: float = 5.0
    graceful_shutdown_timeout: float = 5.0
    termination_timeout: float = 2.0


@dataclass(frozen=True)
class SessionDiagnostics:
    """Snapshot containing the bounded tail of subprocess stderr."""
    stderr: str = ""


@dataclass(frozen=True)
class PromptResult:
    """Collected text, terminal result, and subprocess diagnostics for a prompt."""
    text: str
    result: ResultObject
    diagnostics: SessionDiagnostics


@dataclass(frozen=True)
class StructuredPromptResult:
    """Structured JSON data, text, successful result, and subprocess diagnostics."""
    data: Any
    text: str
    result: ResultObject
    diagnostics: SessionDiagnostics


def _resolve_config(
    options: KianaOptions,
) -> tuple[str, Optional[str], Optional[str], list[str]]:
    if options.session_mode not in (None, "continue", "resume", "fork", "no-session", "ephemeral"):
        raise KianaConfigError("session_mode", "unsupported session mode")
    if options.session_mode in ("resume", "fork"):
        if not isinstance(options.session_target, str) or not options.session_target.strip():
            raise KianaConfigError("session_target", "resume and fork require a non-empty session target")
    elif options.session_target is not None:
        raise KianaConfigError("session_target", "a target is only valid for resume or fork")
    if options.executable is not None:
        executable = options.executable
    else:
        env_bin = os.environ.get("KIANA_BIN", "").strip()
        executable = env_bin if env_bin else "kiana"
    permission_mode = "read-only" if options.permission_mode is None else options.permission_mode
    sandbox = options.sandbox
    permission_deny = list(options.permission_deny)
    if options.capabilities is not None:
        caps = options.capabilities
        if not caps.read_workspace or (caps.execute and not caps.write_workspace):
            raise KianaConfigError(
                "capabilities", "workspace read access is required and execution requires workspace write access"
            )
        if options.permission_mode is None and (caps.write_workspace or caps.execute):
            permission_mode = "workspace" if caps.execute else "accept-edits"
        if sandbox is None:
            sandbox = (
                "workspace-write" if (caps.write_workspace or caps.execute) else "read-only"
            )
        if not caps.network:
            for rule in ("tool:web_fetch", "tool:web_search"):
                if rule not in permission_deny:
                    permission_deny.append(rule)
    return executable, permission_mode, sandbox, permission_deny


def validate_options(options: KianaOptions) -> None:
    """Check launch settings before spawning the CLI.

    Raises:
        KianaConfigError: An option was invalid or conflicts with another option.
    """
    executable, permission_mode, sandbox, _ = _resolve_config(options)
    if not executable.strip():
        raise KianaConfigError("executable", "executable path cannot be empty")
    if options.max_turns is not None and (
        isinstance(options.max_turns, bool) or options.max_turns <= 0
    ):
        raise KianaConfigError("max_turns", "max_turns must be at least 1")
    if options.max_tokens is not None and (
        isinstance(options.max_tokens, bool) or options.max_tokens <= 0
    ):
        raise KianaConfigError("max_tokens", "max_tokens must be at least 1")
    if options.max_wall_clock_ms is not None and (
        isinstance(options.max_wall_clock_ms, bool) or options.max_wall_clock_ms <= 0
    ):
        raise KianaConfigError("max_wall_clock_ms", "max_wall_clock_ms must be at least 1")
    if options.max_cost_usd is not None and (
        not math.isfinite(options.max_cost_usd) or options.max_cost_usd <= 0.0
    ):
        raise KianaConfigError(
            "max_cost_usd", "max_cost_usd must be a finite positive number"
        )
    if options.no_tools and (
        options.tools is not None or options.exclude_tools is not None
    ):
        raise KianaConfigError(
            "no_tools",
            "cannot combine `no_tools=True` with `tools` or `exclude_tools`",
            "Remove `tools`/`exclude_tools` or set `no_tools=False`.",
        )
    if options.tools is not None and options.exclude_tools is not None:
        overlap = set(options.tools).intersection(options.exclude_tools)
        if overlap:
            tool = sorted(overlap)[0]
            raise KianaConfigError(
                "tools", f"tool '{tool}' appears in both `tools` and `exclude_tools`"
            )
    if options.session_id is not None:
        if not options.session_id.strip():
            raise KianaConfigError("session_id", "session_id cannot be empty or whitespace")
        if options.session_mode in ("continue", "resume", "no-session"):
            raise KianaConfigError(
                "session_id",
                f"session_id conflicts with session_mode='{options.session_mode}'",
                "Use session_id only for new, fork, or ephemeral sessions.",
            )
    if permission_mode == "read-only" and sandbox == "danger-full-access":
        raise KianaConfigError(
            "sandbox",
            "`permission_mode='read-only'` conflicts with `sandbox='danger-full-access'`",
            "Explicitly grant write/execute permissions via `capabilities` or `permission_mode`.",
        )
    if permission_mode == "read-only" and options.auto_approve_ask:
        raise KianaConfigError(
            "auto_approve_ask",
            "`auto_approve_ask=True` (`--yes`) conflicts with the default `read-only` mode",
            "Pass `permission_mode='workspace'` or `capabilities=CapabilitiesConfig.workspace_execute()`.",
        )
    if permission_mode == "bypass" and options.on_permission is not None:
        raise KianaConfigError(
            "permission_mode",
            "`permission_mode='bypass'` conflicts with `on_permission` callback",
            "Use `permission_mode='default'` or `'workspace'` so `on_permission` is consulted.",
        )
    if options.json_schema is not None and not isinstance(options.json_schema, dict):
        raise KianaConfigError("json_schema", "json_schema must be a dict object")


def build_cli_args(options: KianaOptions) -> list[str]:
    """Build the ordered command list from launch options, with the executable first."""
    executable, permission_mode, sandbox, permission_deny = _resolve_config(options)
    argv = [
        executable,
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
    ]
    if options.provider:
        argv.extend(["--provider", options.provider])
    if options.model:
        argv.extend(["--model", options.model])
    if options.json_schema is not None:
        argv.extend(["--json-schema", _dump_json(options.json_schema, config_field="json_schema")])
    if options.on_permission is not None:
        argv.extend(["--permission-prompt-tool", "stdio"])
    if options.session_mode == "continue":
        argv.append("--continue")
    elif options.session_mode == "resume" and options.session_target:
        argv.extend(["--session", options.session_target])
    elif options.session_mode == "fork" and options.session_target:
        argv.extend(["--fork", options.session_target])
    elif options.session_mode == "no-session":
        argv.append("--no-session")
    elif options.session_mode == "ephemeral":
        argv.append("--ephemeral")
    if options.session_id:
        argv.extend(["--session-id", options.session_id])
    if options.session_dir:
        argv.extend(["--session-dir", options.session_dir])
    if options.max_turns is not None:
        argv.extend(["--max-turns", str(options.max_turns)])
    if options.max_tokens is not None:
        argv.extend(["--max-tokens", str(options.max_tokens)])
    if options.max_cost_usd is not None:
        argv.extend(["--max-cost-usd", str(options.max_cost_usd)])
    if options.max_wall_clock_ms is not None:
        argv.extend(["--max-wall-clock-ms", str(options.max_wall_clock_ms)])
    if options.tools is not None:
        argv.extend(["--tools", ",".join(options.tools)])
    if options.exclude_tools is not None:
        argv.extend(["--exclude-tools", ",".join(options.exclude_tools)])
    if sandbox:
        argv.extend(["--sandbox", sandbox])
    if permission_mode:
        argv.extend(["--permission-mode", permission_mode])
    if options.system_prompt:
        argv.extend(["--system-prompt", options.system_prompt])
    if options.thinking:
        argv.extend(["--thinking", options.thinking])
    for rule in options.permission_allow:
        argv.append(f"--allow={rule}")
    for rule in permission_deny:
        argv.append(f"--deny={rule}")
    for rule in options.permission_ask:
        argv.append(f"--ask={rule}")
    for directory in options.add_dirs:
        argv.extend(["--add-dir", directory])
    for prompt in options.append_system_prompt:
        argv.extend(["--append-system-prompt", prompt])
    if options.no_tools:
        argv.append("--no-tools")
    if options.no_mcp:
        argv.append("--no-mcp")
    if options.no_extensions:
        argv.append("--no-extensions")
    if options.auto_approve_ask:
        argv.append("--yes")
    if options.trust_project is True:
        argv.append("--approve")
    elif options.trust_project is False:
        argv.append("--no-approve")
    if options.offline:
        argv.append("--offline")
    argv.extend(options.extra_args)
    return argv


class _StderrTailBuffer:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._buf = bytearray()
        self._truncated = False

    def append(self, data: bytes) -> None:
        with self._lock:
            self._buf.extend(data)
            overflow = len(self._buf) - _STDERR_LIMIT_BYTES
            if overflow > 0:
                del self._buf[:overflow]
                self._truncated = True

    def snapshot(self) -> str:
        with self._lock:
            text = self._buf.decode("utf-8", errors="replace")
            return f"[stderr truncated]\n{text}" if self._truncated else text


_END_OF_STREAM = object()


class _PendingControl:
    def __init__(self, is_end_session: bool) -> None:
        self.event = threading.Event()
        self.is_end_session = is_end_session
        self.value: Any = None
        self.error: Optional[KianaSdkError] = None


class _AbandonedQuery:
    def __init__(self, grace: float, expire: Callable[[_AbandonedQuery], None]) -> None:
        self.completed = threading.Event()
        self.timer = threading.Timer(grace, expire, args=(self,))
        self.timer.daemon = True


class KianaQuery:
    """Streaming handle for a single turn returned by KianaSession.query.

    Iteration and collection methods consume the same event stream and reuse
    the cached terminal result once it arrives. Concurrent readers raise
    KianaSdkError before consuming an event. Close retained iterators when
    stopping early to release the reader.
    """

    def __init__(
        self,
        event_queue: queue.Queue[Any],
        on_cancel: Callable[[], None],
    ) -> None:
        """Wrap the session event queue and the callback used to interrupt the turn."""
        self._queue = event_queue
        self._on_cancel = on_cancel
        self._result: Optional[ResultObject] = None
        self._finished = False
        self._abandon_error: Optional[KianaSdkError] = None
        self._state_lock = threading.Lock()
        self._reader_lock = threading.Lock()
        self._owner: Optional[KianaSession] = None

    def cancel(self) -> None:
        """Interrupt the turn and abandon its event stream."""
        self._abandon(KianaCancelledError())

    def _abandon(self, error: KianaSdkError) -> None:
        with self._state_lock:
            if self._finished:
                return
            self._on_cancel()
            self._finished = True
            self._abandon_error = error
            self._queue.put(error)

    def __iter__(self) -> Iterator[dict[str, Any]]:
        """Iterate over remaining events in delivery order."""
        return self.iter_events()

    def iter_events(self, *, timeout: Optional[float] = None) -> Iterator[dict[str, Any]]:
        """Yield remaining protocol events, including the terminal result.

        The optional timeout is measured in seconds for the entire iteration.
        Expiry interrupts the turn and raises KianaTimeoutError.
        """
        if not self._reader_lock.acquire(blocking=False):
            raise KianaSdkError("This query already has an active event reader")
        try:
            deadline = time.monotonic() + timeout if timeout is not None else None
            while True:
                with self._state_lock:
                    if self._abandon_error is not None:
                        raise self._abandon_error
                    if self._finished:
                        return
                remaining = None
                if deadline is not None:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        error = KianaTimeoutError()
                        self._abandon(error)
                        raise error
                try:
                    item = self._queue.get(timeout=remaining)
                except queue.Empty:
                    error = KianaTimeoutError()
                    self._abandon(error)
                    raise error from None
                with self._state_lock:
                    if self._abandon_error is not None:
                        raise self._abandon_error
                    if item is _END_OF_STREAM:
                        self._finished = True
                        return
                    if isinstance(item, KianaSdkError):
                        self._finished = True
                        raise item
                    if isinstance(item, dict) and item.get("type") == "result":
                        self._result = ResultObject.from_dict(item)
                        self._finished = True
                yield item

        finally:
            self._reader_lock.release()

    def iter_text_deltas(self, *, timeout: Optional[float] = None) -> Iterator[str]:
        """Yield assistant text fragments within the optional timeout in seconds."""
        for event in self.iter_events(timeout=timeout):
            delta = extract_text_delta(event)
            if delta is not None:
                yield delta

    def collect_text(
        self,
        on_delta: Optional[Callable[[str], None]] = None,
        *,
        timeout: Optional[float] = None,
    ) -> ResultObject:
        """Forward text fragments to on_delta and return the terminal result.

        The optional timeout in seconds applies to event collection. The result
        can describe a failed turn.
        """
        for event in self.iter_events(timeout=timeout):
            if event.get("type") == "result":
                break
            delta = extract_text_delta(event)
            if delta is not None and on_delta is not None:
                on_delta(delta)
        return self.result()

    def collect_turn(
        self,
        on_event: Optional[Callable[[dict[str, Any]], None]] = None,
        *,
        timeout: Optional[float] = None,
    ) -> TurnSummary:
        """Aggregate streamed activity and the terminal result into a turn summary.

        Pass on_event to observe each event as it arrives. The optional timeout
        is measured in seconds.
        """
        streamed_text: list[str] = []
        thinking: list[str] = []
        bash_output: list[str] = []
        tool_calls: list[ToolCallRecord] = []
        tool_indices: dict[str, int] = {}
        permission_events: list[PermissionEventRecord] = []

        def ensure_tool(
            call_id: str, name: str, args: Any, parent_id: Optional[str]
        ) -> ToolCallRecord:
            if call_id in tool_indices:
                return tool_calls[tool_indices[call_id]]
            rec = ToolCallRecord(
                tool_call_id=call_id,
                tool_name=name,
                args=args,
                parent_tool_call_id=parent_id,
            )
            tool_indices[call_id] = len(tool_calls)
            tool_calls.append(rec)
            return rec

        for event in self.iter_events(timeout=timeout):
            if on_event is not None:
                on_event(event)
            if event.get("type") == "result":
                break
            delta = extract_text_delta(event)
            if delta is not None:
                streamed_text.append(delta)
            think = extract_thinking_delta(event)
            if think is not None:
                thinking.append(think)
            bash = extract_bash_output_delta(event)
            if bash is not None:
                bash_output.append(bash)
            ev_type = event.get("type")
            if ev_type == "tool_execution_start" and isinstance(event.get("toolCallId"), str):
                rec = ensure_tool(
                    event["toolCallId"],
                    str(event.get("toolName", "")),
                    event.get("args"),
                    event.get("parentToolCallId"),
                )
                rec.args = event.get("args")
            elif ev_type == "tool_execution_update" and isinstance(event.get("toolCallId"), str):
                rec = ensure_tool(
                    event["toolCallId"],
                    str(event.get("toolName", "")),
                    event.get("args"),
                    event.get("parentToolCallId"),
                )
                rec.partial_results.append(event.get("partialResult"))
            elif ev_type == "tool_execution_end" and isinstance(event.get("toolCallId"), str):
                rec = ensure_tool(
                    event["toolCallId"],
                    str(event.get("toolName", "")),
                    None,
                    event.get("parentToolCallId"),
                )
                rec.result = event.get("result")
                rec.is_error = bool(event.get("isError", False))
                duration = event.get("durationMs")
                rec.duration_ms = float(duration) if isinstance(duration, (int, float)) else None
                rec.completed = True
            elif ev_type == "permission_requested":
                permission_events.append(
                    PermissionEventRecord(
                        kind="requested",
                        tool_name=str(event.get("toolName", "")),
                        target=str(event.get("target", "")),
                        action=event.get("action"),
                        summary=event.get("summary"),
                        reason=event.get("reason"),
                        approval_id=event.get("approvalId"),
                    )
                )
            elif ev_type == "permission_decided":
                permission_events.append(
                    PermissionEventRecord(
                        kind="decided",
                        tool_name=str(event.get("toolName", "")),
                        target=str(event.get("target", "")),
                        decision=event.get("decision"),
                        scope=event.get("scope"),
                        reason=event.get("reason"),
                        approval_id=event.get("approvalId"),
                    )
                )
            elif ev_type == "permission_denied":
                permission_events.append(
                    PermissionEventRecord(
                        kind="denied",
                        tool_name=str(event.get("toolName", "")),
                        target=str(event.get("target", "")),
                        reason=event.get("reason"),
                    )
                )

        res = self.result()
        return TurnSummary(
            text=res.result if res.result else "".join(streamed_text),
            thinking="".join(thinking),
            bash_output="".join(bash_output),
            result=res,
            tool_calls=tool_calls,
            permission_events=permission_events,
        )

    def result(self, *, timeout: Optional[float] = None) -> ResultObject:
        """Return the cached result or wait for it up to timeout seconds.

        Raises KianaProtocolError if the event stream ends before a result.
        """
        if self._result is not None:
            return self._result
        for event in self.iter_events(timeout=timeout):
            if event.get("type") == "result":
                assert self._result is not None
                return self._result
        if self._result is not None:
            return self._result
        raise KianaProtocolError("Kiana session closed before delivering a result")


class _SessionProcess:
    """Subprocess state shared by the session and its background readers."""

    def __init__(self, proc: subprocess.Popen[bytes], options: KianaOptions) -> None:
        """Wrap a piped subprocess and start the background stream readers."""
        self._proc = proc
        self._options = options
        self._lock = threading.Lock()
        self._write_lock = threading.Lock()
        self._stderr_tail = _StderrTailBuffer()
        self._startup_events: deque[dict[str, Any]] = deque()
        self._startup_delivered = False
        self._active_queue: Optional[queue.Queue[Any]] = None
        self._abandoned_query: Optional[_AbandonedQuery] = None
        self._pending_controls: dict[str, _PendingControl] = {}
        self._inbound_cancels: dict[str, threading.Event] = {}
        self._next_control_id = 0
        self._terminal_error: Optional[KianaSdkError] = None
        self._closing = False
        self._end_session_acked = False
        self._last_result_failed = False
        self._session_id: Optional[str] = None
        self._initialize_response: Optional[InitializeResponse] = None
        self._startup_ready = threading.Event()
        self._exited = threading.Event()
        self._exit_code: Optional[int] = None

        self._stdout_thread = threading.Thread(
            target=self._read_stdout_loop, name="kiana-stdout", daemon=True
        )
        self._stderr_thread = threading.Thread(
            target=self._read_stderr_loop, name="kiana-stderr", daemon=True
        )
        self._wait_thread = threading.Thread(
            target=self._wait_process_loop, name="kiana-wait", daemon=True
        )
        self._stdout_thread.start()
        self._stderr_thread.start()
        self._wait_thread.start()

    @property
    def session_id(self) -> Optional[str]:
        """Session identifier reported by Kiana, or None before it is available."""
        with self._lock:
            return self._session_id

    @property
    def initialize_response(self) -> Optional[InitializeResponse]:
        """Negotiated protocol settings, or None when no response was received."""
        with self._lock:
            return self._initialize_response

    def diagnostics(self) -> SessionDiagnostics:
        """Return the current bounded stderr snapshot."""
        return SessionDiagnostics(stderr=self._stderr_tail.snapshot())

    def query(
        self,
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        json_schema: Optional[dict[str, Any]] = None,
    ) -> KianaQuery:
        """Send plain text or input blocks and return the streaming query handle.

        Pass query_id to correlate the result and json_schema to request
        structured output for this turn. Only one query may be active.
        """
        blocks = _normalize_input_blocks(prompt)
        if not blocks:
            raise KianaConfigError("input", "query input must contain at least one content block")
        envelope: dict[str, Any] = {
            "type": "user",
            "message": {"role": "user", "content": blocks},
        }
        if query_id is not None:
            envelope["query_id"] = query_id
        if json_schema is not None:
            if not isinstance(json_schema, dict):
                raise KianaConfigError("json_schema", "per-turn json_schema must be a dict")
            envelope["json_schema"] = json_schema

        line = _dump_json(envelope, config_field="query")
        ev_queue: queue.Queue[Any] = queue.Queue()
        while True:
            with self._lock:
                if self._terminal_error is not None:
                    raise self._terminal_error
                if self._closing:
                    raise KianaSdkError("Kiana session is closed")
                if self._active_queue is not None:
                    raise KianaProtocolError("A query is already in progress")
                abandoned = self._abandoned_query
                if abandoned is None:
                    if not self._startup_delivered:
                        self._startup_delivered = True
                        while self._startup_events:
                            ev_queue.put(self._startup_events.popleft())
                    self._active_queue = ev_queue
                    break
            abandoned.completed.wait()

        self._write_line(line)
        return KianaQuery(ev_queue, lambda: self._abandon_query(ev_queue))

    def _abandon_query(self, ev_queue: queue.Queue[Any]) -> None:
        with self._lock:
            if self._active_queue is not ev_queue or self._closing:
                return
            self._active_queue = None
            abandoned = _AbandonedQuery(
                self._options.graceful_shutdown_timeout, self._expire_abandoned_query
            )
            self._abandoned_query = abandoned
            _, line, _ = self._register_control_locked("interrupt", None, track_reply=False)
            abandoned.timer.start()
        # A result can arrive while another thread is writing. Skip the interrupt if
        # the turn already finished, and hold the write lock so it cannot follow a new query.
        with self._write_lock:
            with self._lock:
                if self._abandoned_query is not abandoned or self._closing:
                    return
            self._write_line_locked(line)

    def _expire_abandoned_query(self, abandoned: _AbandonedQuery) -> None:
        error = KianaTimeoutError("Kiana did not finish the interrupted query")
        if self._fail_session(error, abandoned=abandoned):
            self._kill_only()

    def _release_abandoned_query_locked(self) -> None:
        abandoned = self._abandoned_query
        if abandoned is not None:
            self._abandoned_query = None
            abandoned.timer.cancel()
            abandoned.completed.set()

    def interrupt(self, *, timeout: Optional[float] = 5.0) -> None:
        """Interrupt the active turn and wait up to timeout seconds for acknowledgment.

        Pass None to wait without a deadline.
        """
        pending = self._send_control("interrupt", None, track_reply=True)
        assert pending is not None
        self._await_control(pending, timeout)

    def close(self) -> SessionDiagnostics:
        """End the session and return the final stderr diagnostics.

        The subprocess is terminated if graceful shutdown stalls. Escalation
        or an unexpected process exit raises a KianaSdkError.
        """
        pending: Optional[_PendingControl] = None
        with self._lock:
            if not self._closing and self._terminal_error is None:
                self._closing = True
                pending = self._register_control_locked("end_session", None, track_reply=True)
        if pending is not None:
            request_id, line, entry = pending
            self._write_line(line)
            pending_entry: Optional[_PendingControl] = entry
        else:
            pending_entry = None

        escalated = False
        if not self._exited.wait(timeout=self._options.graceful_shutdown_timeout):
            escalated = True
            self._terminate_process()
            if not self._exited.wait(timeout=self._options.termination_timeout):
                self._force_kill_and_wait()

        with self._lock:
            exit_code = self._exit_code
            expected_failed = (
                exit_code == 1 and self._end_session_acked and self._last_result_failed
            )
            terminal_error = self._terminal_error

        if terminal_error is not None:
            raise terminal_error
        if escalated or (exit_code != 0 and not expected_failed):
            raise classify_exit_error(exit_code, self._stderr_tail.snapshot())
        if pending_entry is not None:
            self._await_control(pending_entry, self._options.graceful_shutdown_timeout)
        return self.diagnostics()

    def _verify_startup(self) -> None:
        if self._options.initialize is not None:
            pending = self._send_control(
                "initialize", self._options.initialize.to_dict(), track_reply=True
            )
            assert pending is not None
            response = self._await_control(pending, self._options.startup_timeout)
            if isinstance(response, dict):
                with self._lock:
                    self._initialize_response = InitializeResponse.from_dict(response)
            return

        expect_header = self._options.session_mode != "no-session"
        if expect_header:
            if not self._startup_ready.wait(timeout=self._options.startup_timeout):
                raise KianaTimeoutError("Timed out waiting for Kiana startup")
            with self._lock:
                if self._terminal_error is not None:
                    raise self._terminal_error
        else:
            probe = min(self._options.startup_timeout, _NO_HEADER_PROBE_SECONDS)
            if self._startup_ready.wait(timeout=probe):
                with self._lock:
                    if self._terminal_error is not None:
                        raise self._terminal_error

    def _read_stdout_loop(self) -> None:
        assert self._proc.stdout is not None
        try:
            for raw_line in self._proc.stdout:
                line = raw_line.decode("utf-8", errors="replace").strip()
                if not line:
                    continue
                try:
                    frame = json.loads(line)
                    if isinstance(frame, dict):
                        self._handle_inbound_frame(frame)
                        continue
                    error = KianaProtocolError("Protocol frame must be a JSON object")
                except json.JSONDecodeError as exc:
                    error = KianaProtocolError(f"Invalid JSONL message: {exc}")
                except Exception as exc:
                    error = KianaProtocolError(f"Failed to process inbound frame: {exc}")
                self._fail_session(error)
                self._kill_only()
                return
        except OSError as exc:
            self._fail_session(KianaSdkError(f"Error reading Kiana stdout: {exc}"))

    def _read_stderr_loop(self) -> None:
        assert self._proc.stderr is not None
        remainder = bytearray()
        previous_cr = False
        try:
            while True:
                chunk = self._proc.stderr.read(4096)
                if not chunk:
                    break
                self._stderr_tail.append(chunk)
                if self._options.on_stderr_line is not None:
                    if previous_cr and chunk.startswith(b"\n"):
                        chunk = chunk[1:]
                    previous_cr = chunk.endswith(b"\r")
                    for part in chunk.splitlines(keepends=True):
                        segment = part.rstrip(b"\r\n")
                        remainder.extend(segment[:_STDERR_LIMIT_BYTES - len(remainder)])
                        if len(segment) < len(part):
                            self._invoke_stderr_callback(remainder.decode("utf-8", errors="replace"))
                            remainder.clear()
            if remainder:
                self._invoke_stderr_callback(remainder.decode("utf-8", errors="replace"))
        except OSError:
            pass

    def _invoke_stderr_callback(self, line: str) -> None:
        cb = self._options.on_stderr_line
        if cb is None:
            return
        try:
            cb(line)
        except Exception:
            pass

    def _wait_process_loop(self) -> None:
        code = self._proc.wait()
        self._stdout_thread.join(timeout=0.5)
        self._stderr_thread.join(timeout=0.5)
        self._close_pipes()
        with self._lock:
            self._exit_code = code
            self._closing = True
            expected_failed = code == 1 and self._end_session_acked and self._last_result_failed
        if code == 0 or expected_failed:
            self._startup_ready.set()
            with self._lock:
                self._release_abandoned_query_locked()
                if self._active_queue is not None:
                    self._active_queue.put(_END_OF_STREAM)
                    self._active_queue = None
                for pending in self._pending_controls.values():
                    pending.error = KianaProtocolError(
                        f"Kiana exited before acknowledging control request. Stderr: {self._stderr_tail.snapshot()}"
                    )
                    pending.event.set()
                self._pending_controls.clear()
        else:
            self._fail_session(classify_exit_error(code, self._stderr_tail.snapshot()))
        self._exited.set()

    def _close_pipes(self) -> None:
        with self._write_lock:
            for stream in (self._proc.stdin, self._proc.stdout, self._proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass

    def _handle_inbound_frame(self, frame: dict[str, Any]) -> None:
        msg_type = frame.get("type")
        if msg_type in ("session", "header"):
            sess_id = frame.get("id") or frame.get("session_id")
            with self._lock:
                if isinstance(sess_id, str) and sess_id:
                    self._session_id = sess_id
            self._startup_ready.set()
            self._dispatch_event(frame)
            return
        if msg_type == "system_init":
            with self._lock:
                if isinstance(frame.get("session_id"), str) and frame["session_id"]:
                    self._session_id = frame["session_id"]
                if isinstance(frame.get("protocol_version"), str):
                    self._initialize_response = InitializeResponse.from_dict(frame)
            self._startup_ready.set()
            self._dispatch_event(frame)
            return
        if msg_type == "result":
            res = ResultObject.from_dict(frame)
            with self._lock:
                if res.session_id:
                    self._session_id = res.session_id
                self._last_result_failed = bool(res.is_error or res.subtype != "success")
                self._release_abandoned_query_locked()
                active = self._active_queue
                self._active_queue = None
            if active is not None:
                active.put(frame)
                active.put(_END_OF_STREAM)
            return
        if msg_type == "control_response":
            self._handle_control_response(frame)
            return
        if msg_type == "control_cancel_request":
            req_id = frame.get("request_id") or frame.get("requestId")
            if isinstance(req_id, str):
                with self._lock:
                    cancel = self._inbound_cancels.pop(req_id, None)
                if cancel is not None:
                    cancel.set()
            return
        if msg_type == "control_request":
            self._handle_control_request(frame)
            self._dispatch_event(frame)
            return
        self._dispatch_event(frame)

    def _dispatch_event(self, frame: dict[str, Any]) -> None:
        with self._lock:
            if not self._startup_delivered:
                self._startup_events.append(frame)
            elif self._active_queue is not None:
                self._active_queue.put(frame)

    def _handle_control_response(self, frame: dict[str, Any]) -> None:
        resp = frame.get("response")
        if not isinstance(resp, dict):
            return
        request_id = resp.get("request_id") or resp.get("requestId")
        if not isinstance(request_id, str):
            return
        with self._lock:
            pending = self._pending_controls.get(request_id)
            if pending is not None:
                if resp.get("subtype") == "success":
                    pending.value = resp.get("response")
                    if pending.is_end_session:
                        self._end_session_acked = True
                else:
                    raw_info = resp.get("error_info")
                    if isinstance(raw_info, dict):
                        pending.error = classify_error_info(ErrorInfo.from_dict(raw_info))
                    else:
                        pending.error = KianaProtocolError(str(resp.get("error", "Control request failed")))
                del self._pending_controls[request_id]
                pending.event.set()
        if pending is None:
            if not request_id.startswith("sdk_cancel_"):
                self._dispatch_event(frame)
            return

    def _handle_control_request(self, frame: dict[str, Any]) -> None:
        request_id = frame.get("request_id") or frame.get("requestId")
        req = frame.get("request")
        if not isinstance(request_id, str) or not isinstance(req, dict):
            return
        subtype = req.get("subtype")
        if subtype == "can_use_tool":
            prompt = PermissionPromptRequest.from_dict(req)
            cancel = threading.Event()
            with self._lock:
                self._inbound_cancels[request_id] = cancel
            threading.Thread(
                target=self._run_permission_callback,
                args=(request_id, prompt, cancel),
                daemon=True,
            ).start()
        elif subtype in ("call_host_tool", "call_tool"):
            tool_name = str(req.get("tool_name") or req.get("toolName") or req.get("name") or "")
            tool_use_id = req.get("tool_use_id") or req.get("toolUseId") or req.get("toolUseID")
            call_req = ToolCallRequest(
                tool_name=tool_name,
                input=req.get("input", req.get("args", {})),
                tool_use_id=tool_use_id if isinstance(tool_use_id, str) else None,
            )
            cancel = threading.Event()
            with self._lock:
                self._inbound_cancels[request_id] = cancel
            threading.Thread(
                target=self._run_tool_callback,
                args=(request_id, call_req, cancel),
                daemon=True,
            ).start()

    def _run_permission_callback(
        self,
        request_id: str,
        prompt: PermissionPromptRequest,
        cancel: threading.Event,
    ) -> None:
        try:
            handler = self._options.on_permission
            if handler is None:
                self._send_control_error(request_id, "No permission handler is configured")
                return
            outcome = handler(prompt, cancel)
            if cancel.is_set():
                return
            self._send_control_success(request_id, outcome.to_wire(prompt.tool_use_id))
        except Exception as exc:
            if not cancel.is_set():
                self._send_control_error(request_id, str(exc))
        finally:
            with self._lock:
                self._inbound_cancels.pop(request_id, None)

    def _run_tool_callback(
        self,
        request_id: str,
        request: ToolCallRequest,
        cancel: threading.Event,
    ) -> None:
        try:
            if cancel.is_set():
                return
            handler = self._options.tool_handlers.get(request.tool_name)
            if handler is None:
                self._send_control_error(
                    request_id, f"No host tool registered with name '{request.tool_name}'"
                )
                return
            output = handler(request, cancel)
            if cancel.is_set():
                return
            payload: dict[str, Any] = {
                "content": output.content,
                "is_error": bool(output.is_error),
            }
            if request.tool_use_id is not None:
                payload["tool_use_id"] = request.tool_use_id
            self._send_control_success(request_id, payload)
        except Exception as exc:
            if not cancel.is_set():
                self._send_control_error(request_id, str(exc))
        finally:
            with self._lock:
                self._inbound_cancels.pop(request_id, None)

    def _register_control_locked(
        self,
        subtype: str,
        extra: Optional[dict[str, Any]],
        *,
        track_reply: bool,
    ) -> tuple[str, str, _PendingControl]:
        prefix = "sdk_" if track_reply else "sdk_cancel_"
        request_id = f"{prefix}{self._next_control_id}"
        self._next_control_id += 1
        req_body: dict[str, Any] = {"subtype": subtype}
        if extra:
            req_body.update(extra)
        line = _dump_json(
            {"type": "control_request", "request_id": request_id, "request": req_body},
        )
        entry = _PendingControl(is_end_session=(subtype == "end_session"))
        if track_reply:
            self._pending_controls[request_id] = entry
        return request_id, line, entry

    def _send_control(
        self,
        subtype: str,
        extra: Optional[dict[str, Any]],
        *,
        track_reply: bool,
    ) -> Optional[_PendingControl]:
        with self._lock:
            if self._terminal_error is not None:
                raise self._terminal_error
            if self._closing:
                raise KianaSdkError("Kiana session is closed")
            _, line, entry = self._register_control_locked(
                subtype, extra, track_reply=track_reply
            )
        self._write_line(line)
        return entry if track_reply else None

    def _await_control(self, pending: _PendingControl, timeout: Optional[float]) -> Any:
        if not pending.event.wait(timeout=timeout):
            raise KianaTimeoutError()
        if pending.error is not None:
            raise pending.error
        return pending.value

    def _send_control_success(self, request_id: str, response: Any) -> None:
        self._write_line(
            _dump_json(
                {
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": request_id,
                        "response": response,
                    },
                },
            )
        )

    def _send_control_error(self, request_id: str, error: str) -> None:
        self._write_line(
            _dump_json(
                {
                    "type": "control_response",
                    "response": {
                        "subtype": "error",
                        "request_id": request_id,
                        "error": error,
                    },
                },
            )
        )

    def _write_line(self, line: str) -> None:
        with self._write_lock:
            self._write_line_locked(line)

    def _write_line_locked(self, line: str) -> None:
        stdin = self._proc.stdin
        if stdin is None or stdin.closed:
            return
        try:
            stdin.write((line + "\n").encode("utf-8"))
            stdin.flush()
        except (OSError, ValueError):
            # BrokenPipe or closed pipe is handled via child process exit diagnostics.
            pass

    def _fail_session(
        self, error: KianaSdkError, *, abandoned: Optional[_AbandonedQuery] = None
    ) -> bool:
        with self._lock:
            if self._terminal_error is not None or (
                abandoned is not None and self._abandoned_query is not abandoned
            ):
                return False
            self._terminal_error = error
            self._release_abandoned_query_locked()
            active = self._active_queue
            self._active_queue = None
            controls = list(self._pending_controls.values())
            self._pending_controls.clear()
            cancels = list(self._inbound_cancels.values())
            self._inbound_cancels.clear()
        self._startup_ready.set()
        if active is not None:
            active.put(error)
        for pending in controls:
            pending.error = error
            pending.event.set()
        for cancel in cancels:
            cancel.set()
        return True

    def _terminate_process(self) -> None:
        try:
            if hasattr(signal, "SIGTERM"):
                self._proc.terminate()
            else:
                self._proc.kill()
        except OSError:
            pass

    def _kill_only(self) -> None:
        try:
            self._proc.kill()
        except OSError:
            pass

    def _force_kill_and_wait(self) -> None:
        self._kill_only()
        self._exited.wait(timeout=2.0)


class KianaSession:
    """Running Kiana subprocess that retains context across sequential turns.

    Open a session through KianaClient.connect. Use it as a context manager
    or call close when finished.
    """

    def __init__(self, proc: subprocess.Popen[bytes], options: KianaOptions) -> None:
        self._process = _SessionProcess(proc, options)

    @classmethod
    def spawn(cls, options: KianaOptions) -> KianaSession:
        """Validate the options, launch Kiana, and verify startup before returning."""
        validate_options(options)
        argv = build_cli_args(options)
        env = dict(os.environ)
        env.update(options.env)
        try:
            proc = subprocess.Popen(
                argv,
                cwd=options.cwd,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
        except FileNotFoundError:
            raise KianaBinaryNotFoundError(argv[0]) from None
        except OSError as exc:
            raise KianaSdkError(
                f"Failed to spawn Kiana binary at '{argv[0]}': {exc}",
                ci_exit_code=CiExitCode.USAGE_OR_CONFIG_ERROR,
            ) from exc

        session = cls(proc, options)
        try:
            session._process._verify_startup()
        except BaseException:
            session._process._force_kill_and_wait()
            raise
        return session

    def __enter__(self) -> KianaSession:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        try:
            self.close()
        except Exception:
            if exc_type is None:
                raise
            self._process._force_kill_and_wait()

    def __del__(self) -> None:
        # The independent waiter reaps the child. Finalization must not block.
        process = getattr(self, "_process", None)
        if process is not None and not process._exited.is_set():
            process._kill_only()

    @property
    def session_id(self) -> Optional[str]:
        """Session identifier reported by Kiana, or None before it is available."""
        return self._process.session_id

    @property
    def initialize_response(self) -> Optional[InitializeResponse]:
        """Negotiated protocol settings, or None when no response was received."""
        return self._process.initialize_response

    def diagnostics(self) -> SessionDiagnostics:
        """Return the current bounded stderr snapshot."""
        return self._process.diagnostics()

    def query(
        self,
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        json_schema: Optional[dict[str, Any]] = None,
    ) -> KianaQuery:
        """Send one turn and return its streaming handle.

        An abandoned turn is drained before this query is sent. Pass query_id
        to correlate the result and json_schema to request structured output.
        """
        query = self._process.query(prompt, query_id=query_id, json_schema=json_schema)
        query._owner = self
        return query

    def prompt(
        self,
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> PromptResult:
        """Submit a prompt and collect text, the terminal result, and diagnostics.

        Pass query_id to correlate the turn and timeout to limit collection in
        seconds. The result can describe a failed turn.
        """
        streamed: list[str] = []
        q = self.query(prompt, query_id=query_id)
        res = q.collect_text(streamed.append, timeout=timeout)
        return PromptResult(
            text=res.result if res.result else "".join(streamed),
            result=res,
            diagnostics=self.diagnostics(),
        )

    def prompt_structured(
        self,
        prompt: QueryInput,
        *,
        schema: Optional[dict[str, Any]] = None,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> StructuredPromptResult:
        """Collect non-null structured output from a successful turn.

        Pass schema to override the session schema, query_id to correlate the
        turn, and timeout to limit collection in seconds. A failed turn or a
        result without structured output raises KianaSdkError.
        """
        streamed: list[str] = []
        q = self.query(prompt, query_id=query_id, json_schema=schema)
        res = assert_result_ok(q.collect_text(streamed.append, timeout=timeout))
        if res.structured_output is None:
            raise KianaProtocolError("Result does not contain structured_output")
        return StructuredPromptResult(
            data=res.structured_output,
            text=res.result if res.result else "".join(streamed),
            result=res,
            diagnostics=self.diagnostics(),
        )

    def run_turn(
        self,
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> TurnSummary:
        """Run a prompt and collect a summary of events and the terminal result.

        Pass query_id to correlate the turn and timeout to limit collection in seconds.
        """
        return self.query(prompt, query_id=query_id).collect_turn(timeout=timeout)

    def interrupt(self, *, timeout: Optional[float] = 5.0) -> None:
        """Interrupt the active turn and wait for acknowledgment, in seconds."""
        self._process.interrupt(timeout=timeout)

    def close(self) -> SessionDiagnostics:
        """End the session and return the final stderr diagnostics."""
        return self._process.close()


def _normalize_input_blocks(prompt: QueryInput) -> list[dict[str, Any]]:
    if isinstance(prompt, str):
        return [{"type": "text", "text": prompt}]
    out: list[dict[str, Any]] = []
    for block in prompt:
        if isinstance(block, (TextBlock, ImageBlock)):
            out.append(block.to_wire())
        elif isinstance(block, dict):
            out.append(block)
        else:
            raise KianaConfigError("input", f"unsupported input block type: {type(block).__name__}")
    return out


_OperationArgs = ParamSpec("_OperationArgs")
_OperationResult = TypeVar("_OperationResult")
_ClassOperation = TypeVar("_ClassOperation", bound=Callable[..., object])


class _ClientOperation(Generic[_ClassOperation, _OperationArgs, _OperationResult]):
    """Expose an operation with explicit options on the class, bound on an instance."""

    def __init__(
        self,
        for_class: _ClassOperation,
        for_instance: Callable[Concatenate[KianaClient, _OperationArgs], _OperationResult],
    ) -> None:
        self._for_class = for_class
        self._for_instance = for_instance

    @overload
    def __get__(
        self, client: None, owner: type[KianaClient]
    ) -> _ClassOperation: ...

    @overload
    def __get__(
        self, client: KianaClient, owner: type[KianaClient]
    ) -> Callable[_OperationArgs, _OperationResult]: ...

    def __get__(
        self, client: Optional[KianaClient], owner: type[KianaClient]
    ) -> _ClassOperation | Callable[_OperationArgs, _OperationResult]:
        if client is None:
            return self._for_class
        return partial(self._for_instance, client)


class KianaClient:
    """Entry point for connecting to Kiana sessions or running one-shot prompts."""

    def __init__(self, options: Optional[KianaOptions] = None) -> None:
        """Store options for sessions opened through this client."""
        self._options = options or KianaOptions()

    @staticmethod
    def _connect(options: Optional[KianaOptions] = None) -> KianaSession:
        """Open a reusable session with the supplied options or SDK defaults."""
        return KianaSession.spawn(options or KianaOptions())

    @staticmethod
    def _prompt(
        options: Optional[KianaOptions],
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> PromptResult:
        """Run one prompt in a new session and close it before returning.

        Pass None for default launch options, query_id to correlate the turn,
        and timeout to limit event collection in seconds.
        """
        session = KianaClient.connect(options)
        answer: Optional[PromptResult] = None
        query_error: Optional[BaseException] = None
        try:
            answer = session.prompt(prompt, query_id=query_id, timeout=timeout)
        except BaseException as exc:
            query_error = exc
        if query_error is not None:
            try:
                session.close()
            except Exception:
                pass
            raise query_error
        diagnostics = session.close()
        assert answer is not None
        return PromptResult(
            text=answer.text,
            result=answer.result,
            diagnostics=diagnostics,
        )

    @staticmethod
    def _prompt_structured(
        options: Optional[KianaOptions],
        prompt: QueryInput,
        *,
        schema: Optional[dict[str, Any]] = None,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> StructuredPromptResult:
        """Collect structured output from a successful turn in a temporary session.

        Pass None for default launch options, schema for a per-turn JSON Schema,
        query_id for correlation, and timeout to limit collection in seconds.
        """
        opts = options or KianaOptions()
        if schema is not None and opts.json_schema is None:
            opts = KianaOptions(**{**opts.__dict__, "json_schema": schema})
        session = KianaClient.connect(opts)
        answer: Optional[StructuredPromptResult] = None
        query_error: Optional[BaseException] = None
        try:
            answer = session.prompt_structured(
                prompt, schema=schema, query_id=query_id, timeout=timeout
            )
        except BaseException as exc:
            query_error = exc
        if query_error is not None:
            try:
                session.close()
            except Exception:
                pass
            raise query_error
        diagnostics = session.close()
        assert answer is not None
        return StructuredPromptResult(
            data=answer.data,
            text=answer.text,
            result=answer.result,
            diagnostics=diagnostics,
        )

    def open_session(self, options: Optional[KianaOptions] = None) -> KianaSession:
        """Open a reusable session using the stored settings or an explicit override."""
        return self._connect(self._options if options is None else options)

    def _prompt_using_options(
        self,
        prompt: QueryInput,
        *,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> PromptResult:
        """Run one prompt in a temporary session using this client's settings."""
        return self._prompt(self._options, prompt, query_id=query_id, timeout=timeout)

    def _prompt_structured_using_options(
        self,
        prompt: QueryInput,
        *,
        schema: Optional[dict[str, Any]] = None,
        query_id: Optional[str] = None,
        timeout: Optional[float] = None,
    ) -> StructuredPromptResult:
        """Collect structured output in a temporary session using this client's settings."""
        return self._prompt_structured(self._options, prompt, schema=schema, query_id=query_id, timeout=timeout)

    connect = _ClientOperation(_connect, open_session)
    prompt = _ClientOperation(_prompt, _prompt_using_options)
    prompt_structured = _ClientOperation(_prompt_structured, _prompt_structured_using_options)
