"""Protocol data models aligned with kiana-protocol v1.0."""

from __future__ import annotations

import base64
from dataclasses import dataclass, field
from typing import Any, Optional, Union

from .errors import CiExitCode, to_ci_exit_code


@dataclass(frozen=True)
class ErrorInfo:
    """Protocol failure details and optional retry guidance.

    The retry delay is measured in milliseconds. HTTP status and details
    are present when Kiana supplies upstream context.
    """
    code: str
    message: str
    retryable: bool = False
    retry_after_ms: Optional[int] = None
    http_status: Optional[int] = None
    details: Any = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ErrorInfo:
        """Decode an error payload, using the internal-error code when absent."""
        return cls(
            code=str(data.get("code", "internal_error")),
            message=str(data.get("message", "")),
            retryable=bool(data.get("retryable", False)),
            retry_after_ms=data.get("retry_after_ms"),
            http_status=data.get("http_status"),
            details=data.get("details"),
        )


@dataclass(frozen=True)
class ResultUsage:
    """Reported token usage, cache activity, and cost in US dollars."""
    input: int = 0
    output: int = 0
    cache_read: int = 0
    cache_write: int = 0
    total_tokens: int = 0
    cost: float = 0.0

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ResultUsage:
        """Decode wire usage fields, defaulting absent counters and cost to zero."""
        return cls(
            input=int(data.get("input", 0)),
            output=int(data.get("output", 0)),
            cache_read=int(data.get("cacheRead", 0)),
            cache_write=int(data.get("cacheWrite", 0)),
            total_tokens=int(data.get("totalTokens", 0)),
            cost=float(data.get("cost", 0.0)),
        )


@dataclass(frozen=True)
class PermissionDenial:
    """A tool invocation denied by the session permission policy."""
    tool_name: str
    reason: str
    target: str = ""

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> PermissionDenial:
        """Decode the tool, reason, and target from a wire denial record."""
        return cls(
            tool_name=str(data.get("tool_name", "")),
            reason=str(data.get("reason", "")),
            target=str(data.get("target", "")),
        )


@dataclass(frozen=True)
class ResultBudget:
    """The budget dimension that constrained a turn, with its limit and usage."""
    kind: str
    limit: float
    used: float

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ResultBudget:
        """Decode a wire budget record and its numeric limit and usage."""
        return cls(
            kind=str(data.get("kind", "")),
            limit=float(data.get("limit", 0.0)),
            used=float(data.get("used", 0.0)),
        )


@dataclass(frozen=True)
class ResultContentBlock:
    """Visible text channel and display text in a response containing a refusal."""
    kind: str
    text: str


@dataclass(frozen=True)
class ResultObject:
    """Terminal result for a turn, including usage, structured output, and failure details."""
    subtype: str
    is_error: bool
    result: str
    session_id: str
    num_turns: int
    total_cost_usd: float
    usage: ResultUsage
    stop_reason: Optional[str] = None
    permission_denials: list[PermissionDenial] = field(default_factory=list)
    structured_output: Any = None
    budget: Optional[ResultBudget] = None
    error_code: Optional[str] = None
    error_category: Optional[str] = None
    exit_code: Optional[CiExitCode] = None
    duration_ms: Optional[int] = None
    query_id: Optional[str] = None
    content_blocks: Optional[list[ResultContentBlock]] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ResultObject:
        """Decode a wire result, including nested usage, denials, and budget data."""
        raw_denials = data.get("permission_denials") or []
        raw_budget = data.get("budget")
        raw_exit = data.get("exit_code")
        return cls(
            subtype=str(data.get("subtype", "error_during_execution")),
            is_error=bool(data.get("is_error", False)),
            result=str(data.get("result", "")),
            session_id=str(data.get("session_id", "")),
            num_turns=int(data.get("num_turns", 0)),
            total_cost_usd=float(data.get("total_cost_usd", 0.0)),
            usage=ResultUsage.from_dict(data.get("usage") or {}),
            stop_reason=data.get("stop_reason"),
            permission_denials=[PermissionDenial.from_dict(d) for d in raw_denials],
            structured_output=data.get("structured_output"),
            budget=ResultBudget.from_dict(raw_budget) if isinstance(raw_budget, dict) else None,
            error_code=data.get("error_code"),
            error_category=data.get("error_category"),
            exit_code=(
                to_ci_exit_code(raw_exit)
                if isinstance(raw_exit, int) and not isinstance(raw_exit, bool)
                else None
            ),
            duration_ms=data.get("duration_ms"),
            query_id=data.get("query_id"),
            content_blocks=(
                [ResultContentBlock(kind=block["kind"], text=block["text"])
                 for block in data["content_blocks"]]
                if data.get("content_blocks") is not None else None
            ),
        )


@dataclass(frozen=True)
class VersionRange:
    """Inclusive range of protocol versions, defaulting to version 1.0."""
    min: str = "1.0"
    max: str = "1.0"

    def to_dict(self) -> dict[str, str]:
        """Return the minimum and maximum version fields for initialization."""
        return {"min": self.min, "max": self.max}


@dataclass(frozen=True)
class ClientInfo:
    """Host application identity advertised during the handshake."""
    name: str
    version: Optional[str] = None

    def to_dict(self) -> dict[str, Any]:
        """Return the wire identity, including the version when supplied."""
        out: dict[str, Any] = {"name": self.name}
        if self.version is not None:
            out["version"] = self.version
        return out


@dataclass(frozen=True)
class ToolDefinition:
    """Host tool name, model-facing description, and JSON Schema for its arguments."""
    name: str
    description: str
    input_schema: dict[str, Any]

    def to_dict(self) -> dict[str, Any]:
        """Serialize the host tool registration for initialization."""
        return {
            "name": self.name,
            "description": self.description,
            "input_schema": self.input_schema,
        }


@dataclass(frozen=True)
class InitializeRequest:
    """Protocol negotiation settings, event controls, and optional host tool registrations."""
    protocol_version: VersionRange = field(default_factory=VersionRange)
    client_info: Optional[ClientInfo] = None
    opt_out_events: list[str] = field(default_factory=list)
    max_line_bytes: Optional[int] = None
    event_profile: Optional[str] = None
    host_tools: list[ToolDefinition] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        """Serialize the version range and supplied options for the initialize request."""
        out: dict[str, Any] = {"protocol_version": self.protocol_version.to_dict()}
        if self.client_info is not None:
            out["client_info"] = self.client_info.to_dict()
        if self.opt_out_events:
            out["opt_out_events"] = list(self.opt_out_events)
        if self.max_line_bytes is not None:
            out["max_line_bytes"] = self.max_line_bytes
        if self.event_profile is not None:
            out["event_profile"] = self.event_profile
        if self.host_tools:
            out["host_tools"] = [tool.to_dict() for tool in self.host_tools]
        return out


@dataclass(frozen=True)
class InitializeResponse:
    """Negotiated protocol version, advertised capabilities, and event settings."""
    protocol_version: str
    supported_versions: dict[str, str]
    capabilities: dict[str, Any]
    max_line_bytes: int
    opt_out_events: list[str] = field(default_factory=list)
    event_profile: Optional[str] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> InitializeResponse:
        """Decode selected initialization settings and apply defaults for absent fields."""
        return cls(
            protocol_version=str(data.get("protocol_version", "1.0")),
            supported_versions=dict(data.get("supported_versions") or {}),
            capabilities=dict(data.get("capabilities") or {}),
            max_line_bytes=int(data.get("max_line_bytes", 1048576)),
            opt_out_events=list(data.get("opt_out_events") or []),
            event_profile=data.get("event_profile"),
        )


@dataclass(frozen=True)
class PermissionPromptRequest:
    """A pending tool invocation forwarded to the host for approval."""
    tool_name: str
    input: Any
    tool_use_id: Optional[str] = None
    permission_suggestions: list[Any] = field(default_factory=list)
    blocked_path: Optional[str] = None
    decision_reason: Optional[str] = None
    title: Optional[str] = None
    display_name: Optional[str] = None
    description: Optional[str] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> PermissionPromptRequest:
        """Decode the tool arguments, invocation ID, and available prompt metadata."""
        return cls(
            tool_name=str(data.get("tool_name", "")),
            input=data.get("input"),
            tool_use_id=data.get("tool_use_id"),
            permission_suggestions=list(data.get("permission_suggestions") or []),
            blocked_path=data.get("blocked_path"),
            decision_reason=data.get("decision_reason"),
            title=data.get("title"),
            display_name=data.get("display_name"),
            description=data.get("description"),
        )


@dataclass(frozen=True)
class PermissionOutcome:
    """A host permission decision with optional replacement input or interruption."""
    behavior: str
    updated_input: Optional[dict[str, Any]] = None
    updated_permissions: list[Any] = field(default_factory=list)
    message: str = ""
    interrupt: bool = False
    tool_use_id: Optional[str] = None

    @classmethod
    def allow(cls, updated_input: Optional[dict[str, Any]] = None) -> PermissionOutcome:
        """Allow the invocation with optional replacement arguments, defaulting to an empty dict."""
        return cls(behavior="allow", updated_input=updated_input or {})

    @classmethod
    def allow_with_input(cls, updated_input: dict[str, Any]) -> PermissionOutcome:
        """Allow the invocation with the supplied replacement arguments."""
        return cls(behavior="allow", updated_input=updated_input)

    @classmethod
    def deny(cls, message: str, *, interrupt: bool = False) -> PermissionOutcome:
        """Deny the invocation with a message and optionally interrupt the turn."""
        return cls(behavior="deny", message=message, interrupt=interrupt)

    @classmethod
    def deny_and_interrupt(cls, message: str) -> PermissionOutcome:
        """Deny the invocation with a message and request interruption of the turn."""
        return cls(behavior="deny", message=message, interrupt=True)

    def to_wire(self, fallback_tool_use_id: Optional[str]) -> dict[str, Any]:
        """Serialize the decision, using the fallback invocation ID when none is set."""
        tool_use_id = self.tool_use_id if self.tool_use_id is not None else fallback_tool_use_id
        if self.behavior == "allow":
            return {
                "behavior": "allow",
                "updatedInput": self.updated_input if self.updated_input is not None else {},
                "updatedPermissions": list(self.updated_permissions),
                "toolUseID": tool_use_id,
            }
        return {
            "behavior": "deny",
            "message": self.message,
            "interrupt": bool(self.interrupt),
            "toolUseID": tool_use_id,
        }


@dataclass(frozen=True)
class ToolCallRequest:
    """Arguments and optional correlation ID for a host tool invocation."""
    tool_name: str
    input: Any
    tool_use_id: Optional[str] = None


@dataclass(frozen=True)
class ToolCallOutput:
    """JSON-compatible output from a host tool, with an optional failure flag."""
    content: Any
    is_error: bool = False


@dataclass(frozen=True)
class TextBlock:
    """A text segment in a turn input."""
    text: str

    def to_wire(self) -> dict[str, Any]:
        """Encode the text as a stream-json input block."""
        return {"type": "text", "text": self.text}


@dataclass(frozen=True)
class ImageBlock:
    """An image input block with a media type and base64-encoded data."""
    media_type: str
    data: str

    @classmethod
    def from_bytes(cls, media_type: str, raw_bytes: bytes) -> ImageBlock:
        """Encode raw image bytes as base64 and attach the supplied media type."""
        return cls(
            media_type=media_type,
            data=base64.b64encode(raw_bytes).decode("ascii"),
        )

    def to_wire(self) -> dict[str, Any]:
        """Encode the media type and base64 data as a stream-json input block."""
        return {"type": "image", "media_type": self.media_type, "data": self.data}


InputBlock = Union[TextBlock, ImageBlock, dict[str, Any]]
QueryInput = Union[str, list[InputBlock]]


@dataclass
class ToolCallRecord:
    """Collected arguments, partial output, and completion data for one tool call."""
    tool_call_id: str
    tool_name: str
    args: Any
    parent_tool_call_id: Optional[str] = None
    partial_results: list[Any] = field(default_factory=list)
    result: Any = None
    is_error: bool = False
    duration_ms: Optional[float] = None
    completed: bool = False


@dataclass(frozen=True)
class PermissionEventRecord:
    """A permission request, decision, or denial observed while streaming a turn."""
    kind: str
    tool_name: str
    target: str = ""
    action: Optional[str] = None
    summary: Optional[str] = None
    decision: Optional[str] = None
    scope: Optional[str] = None
    reason: Optional[str] = None
    approval_id: Optional[str] = None


@dataclass(frozen=True)
class TurnSummary:
    """Collected assistant text, thinking, shell output, tool activity, and terminal result."""
    text: str
    thinking: str
    bash_output: str
    result: ResultObject
    tool_calls: list[ToolCallRecord]
    permission_events: list[PermissionEventRecord]


def extract_text_delta(event: dict[str, Any]) -> Optional[str]:
    """Return text from a top-level or nested assistant delta, or None for other events."""
    if event.get("type") == "text_delta" and isinstance(event.get("delta"), str):
        return event["delta"]
    if event.get("type") == "message_update":
        inner = event.get("assistantMessageEvent")
        if isinstance(inner, dict) and inner.get("type") == "text_delta" and isinstance(inner.get("delta"), str):
            return inner["delta"]
    return None


def extract_thinking_delta(event: dict[str, Any]) -> Optional[str]:
    """Return thinking from a top-level or nested assistant delta, or None for other events."""
    if event.get("type") == "thinking_delta" and isinstance(event.get("delta"), str):
        return event["delta"]
    if event.get("type") == "message_update":
        inner = event.get("assistantMessageEvent")
        if isinstance(inner, dict) and inner.get("type") == "thinking_delta" and isinstance(inner.get("delta"), str):
            return inner["delta"]
    return None


def extract_bash_output_delta(event: dict[str, Any]) -> Optional[str]:
    """Return the text delta from a shell execution update, or None for other events."""
    if event.get("type") == "bash_execution_update" and isinstance(event.get("delta"), str):
        return event["delta"]
    return None
