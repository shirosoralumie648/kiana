"""把 Kiana 会话 JSONL 转成 Harbor ATIF 轨迹，并用 Harbor 模型校验后写出。

输入可以是 Kiana CLI ``--mode json`` 输出的事件流，也可以是持久化会话 JSONL
（``type: "message"`` / ``"compaction"`` 条目）。输出遵循 Harbor 0.25 的
``harbor.models.trajectories.Trajectory``（ATIF-v1.8）：

- 每个 user / assistant / system（压缩）步骤对应一个 ATIF step，step_id 从 1 连续。
- assistant 的 tool_calls 与同一 step 的 observation.results 按 tool_call_id 关联。
- 压缩事件保留成 source="system" 步骤；被 firstKeptEntryId 保留进新上下文的步骤
  标 ``is_copied_context=True``，压缩前的步骤不丢弃。
- 多步续会话合并成一条 Trajectory，每一步的起点在 step extra 和 root extra.kiana.runs 标出。
- 子代理（例如 Work 执行者）各自生成子 Trajectory，嵌入 subagent_trajectories 并写单独文件，
  父步骤的 observation result 用 SubagentTrajectoryRef 指向子轨迹，子轨迹 extra 指回父轨迹。
- JSONL 末尾截断或坏行时保留前面步骤，并在 root extra/notes 标成不完整。

有 Harbor 时用 ``Trajectory.model_validate`` 校验；没有安装 Harbor 的纯 Python 环境
使用内置的严格规则校验（字段、step_id 连续、tool_call 引用、子轨迹 id 唯一等）。
"""

from __future__ import annotations

import json
import re
from collections.abc import Iterable, Mapping
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

ATIF_SCHEMA_VERSION = "ATIF-v1.8"
ATIF_SCHEMA_VERSIONS = tuple(f"ATIF-v1.{index}" for index in range(9))

TOP_LEVEL_FIELDS = {
    "schema_version",
    "session_id",
    "trajectory_id",
    "agent",
    "steps",
    "notes",
    "final_metrics",
    "continued_trajectory_ref",
    "extra",
    "subagent_trajectories",
}
AGENT_FIELDS = {"name", "version", "model_name", "tool_definitions", "extra"}
STEP_FIELDS = {
    "step_id",
    "timestamp",
    "source",
    "model_name",
    "reasoning_effort",
    "message",
    "reasoning_content",
    "tool_calls",
    "observation",
    "metrics",
    "is_copied_context",
    "llm_call_count",
    "extra",
}
NON_AGENT_FORBIDDEN_FIELDS = (
    "model_name",
    "reasoning_effort",
    "reasoning_content",
    "tool_calls",
    "metrics",
)
METRICS_FIELDS = {
    "prompt_tokens",
    "completion_tokens",
    "cached_tokens",
    "cost_usd",
    "prompt_token_ids",
    "completion_token_ids",
    "logprobs",
    "extra",
}
FINAL_METRICS_FIELDS = {
    "total_prompt_tokens",
    "total_completion_tokens",
    "total_cached_tokens",
    "total_cost_usd",
    "total_steps",
    "extra",
}
TOOL_CALL_FIELDS = {"tool_call_id", "function_name", "arguments", "extra"}
OBSERVATION_FIELDS = {"results"}
OBSERVATION_RESULT_FIELDS = {
    "source_call_id",
    "content",
    "subagent_trajectory_ref",
    "extra",
}
SUBAGENT_REF_FIELDS = {"trajectory_id", "session_id", "trajectory_path", "extra"}
CONTENT_PART_FIELDS = {"type", "text", "source", "extra"}

_DETAIL_KEYS = (
    "workId",
    "runId",
    "generation",
    "degradationReason",
    "status",
    "terminal",
    "agent",
    "description",
    "parentTurnId",
    "sessionFile",
    "persisted",
    "isolation",
    "storeError",
)


def _parse_datetime(value: Any) -> datetime | None:
    if value is None:
        return None
    if isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        seconds = float(value) / 1000.0 if abs(float(value)) > 1e11 else float(value)
        try:
            return datetime.fromtimestamp(seconds, tz=timezone.utc)
        except (OverflowError, OSError, ValueError):
            return None
    if isinstance(value, str):
        text = value.strip()
        if not text:
            return None
        if re.fullmatch(r"-?\d+(?:\.\d+)?", text):
            try:
                return _parse_datetime(float(text))
            except ValueError:
                return None
        try:
            parsed = datetime.fromisoformat(text.replace("Z", "+00:00"))
        except ValueError:
            return None
        if parsed.tzinfo is None:
            parsed = parsed.replace(tzinfo=timezone.utc)
        return parsed
    return None


def _format_datetime(value: datetime) -> str:
    if value.tzinfo is None:
        value = value.replace(tzinfo=timezone.utc)
    value = value.astimezone(timezone.utc)
    return value.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


class _Clock:
    """给缺少时间戳的消息生成单调递增的 ISO 8601 时间。"""

    def __init__(self, base: Any = None):
        self.current = _parse_datetime(base) or datetime(1970, 1, 1, tzinfo=timezone.utc)

    def stamp(self, value: Any = None) -> str:
        parsed = _parse_datetime(value)
        if parsed is None:
            parsed = self.current + timedelta(milliseconds=1000)
            self.current = parsed
            return _format_datetime(parsed)
        if parsed > self.current:
            self.current = parsed
        return _format_datetime(parsed)


def _read_json_lines(path: Path) -> tuple[list[dict[str, Any]], list[int]]:
    events: list[dict[str, Any]] = []
    bad_lines: list[int] = []
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return events, bad_lines
    for line_no, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            bad_lines.append(line_no)
            continue
        if isinstance(event, dict):
            events.append(event)
        else:
            bad_lines.append(line_no)
    return events, bad_lines


def read_session_header(path: Path | str) -> dict[str, Any]:
    """读取 Kiana 会话 JSONL 的 session header。"""

    events, _ = _read_json_lines(Path(path))
    for event in events:
        if event.get("type") in ("session", "session_header"):
            return event
    return {}


def has_persisted_entries(path: Path | str) -> bool:
    """判断文件是不是持久化会话条目（而不是 CLI 事件流）。"""

    events, _ = _read_json_lines(Path(path))
    return any(
        event.get("type") in ("message", "compaction", "custom", "custom_message", "branch_summary")
        for event in events
    )


def _read_subagent_link(path: Path | str) -> dict[str, Any]:
    events, _ = _read_json_lines(Path(path))
    for event in events:
        if event.get("type") != "custom":
            continue
        custom_type = event.get("customType") or event.get("custom_type")
        data = event.get("data")
        if custom_type == "kiana.subagent.link" and isinstance(data, Mapping):
            return dict(data)
    return {}


def _extract_text_and_reasoning(content: Any) -> tuple[str, str]:
    if isinstance(content, str):
        return content, ""
    texts: list[str] = []
    reasoning: list[str] = []
    if isinstance(content, list):
        for block in content:
            if isinstance(block, str):
                texts.append(block)
                continue
            if not isinstance(block, Mapping):
                continue
            block_type = str(block.get("type") or "")
            if block_type in ("text", "input_text", "output_text"):
                value = block.get("text")
                if isinstance(value, str):
                    texts.append(value)
            elif block_type in ("thinking", "reasoning"):
                value = block.get("thinking")
                if not isinstance(value, str):
                    value = block.get("text")
                if isinstance(value, str):
                    reasoning.append(value)
            elif block_type in ("image", "input_image"):
                media = (
                    block.get("mimeType")
                    or block.get("mime_type")
                    or block.get("media_type")
                    or "image"
                )
                texts.append(f"[image: {media}]")
            elif block_type == "audio":
                media = block.get("mimeType") or block.get("media_type") or "audio"
                texts.append(f"[audio: {media}]")
            else:
                value = block.get("text")
                if isinstance(value, str):
                    texts.append(value)
                elif isinstance(block.get("content"), str):
                    texts.append(str(block["content"]))
    return "\n".join(part for part in texts if part != ""), "\n".join(
        part for part in reasoning if part != ""
    )


def _normalize_arguments(raw: Any) -> dict[str, Any]:
    if isinstance(raw, Mapping):
        return dict(raw)
    if raw is None:
        return {}
    if isinstance(raw, str):
        text = raw.strip()
        if not text:
            return {}
        try:
            parsed = json.loads(text)
        except json.JSONDecodeError:
            return {"input": raw}
        if isinstance(parsed, dict):
            return parsed
        return {"input": parsed}
    return {"input": raw}


def _extract_tool_calls(content: Any) -> list[dict[str, Any]]:
    calls: list[dict[str, Any]] = []
    if not isinstance(content, list):
        return calls
    for block in content:
        if not isinstance(block, Mapping):
            continue
        block_type = str(block.get("type") or "")
        if block_type not in ("tool_call", "toolCall", "tool_use"):
            continue
        call_id = (
            block.get("id")
            or block.get("toolCallId")
            or block.get("tool_call_id")
            or block.get("call_id")
        )
        name = block.get("name") or block.get("toolName") or block.get("tool_name") or "unknown"
        arguments = block.get("arguments")
        if arguments is None:
            arguments = block.get("input")
        calls.append(
            {
                "tool_call_id": str(call_id) if call_id is not None else "",
                "function_name": str(name),
                "arguments": _normalize_arguments(arguments),
            }
        )
    return calls


def _tool_result_text(value: Any) -> str:
    if isinstance(value, str):
        return value
    if isinstance(value, Mapping):
        if "content" in value:
            text, _ = _extract_text_and_reasoning(value.get("content"))
            if text:
                return text
        text = value.get("text")
        if isinstance(text, str):
            return text
        try:
            return json.dumps(dict(value), ensure_ascii=False)
        except (TypeError, ValueError):
            return str(value)
    if isinstance(value, list):
        text, _ = _extract_text_and_reasoning(value)
        if text:
            return text
        try:
            return json.dumps(value, ensure_ascii=False)
        except (TypeError, ValueError):
            return str(value)
    if value is None:
        return ""
    return str(value)


def _usage_metrics(usage: Any) -> dict[str, Any] | None:
    if not isinstance(usage, Mapping) or not usage:
        return None
    known = {
        "input",
        "input_tokens",
        "output",
        "output_tokens",
        "cacheRead",
        "cache_read",
        "cache_read_tokens",
        "cacheWrite",
        "cache_write",
        "cache_creation_input_tokens",
        "cost",
        "cost_usd",
        "total_cost_usd",
        "prompt_tokens",
        "completion_tokens",
        "cached_tokens",
    }
    if not any(key in usage for key in known):
        return None
    if "prompt_tokens" in usage and "input" not in usage and "input_tokens" not in usage:
        prompt_tokens = int(usage.get("prompt_tokens") or 0)
        cached_tokens = int(usage.get("cached_tokens") or usage.get("cache_read") or 0)
        completion_tokens = int(
            usage.get("completion_tokens") or usage.get("output") or usage.get("output_tokens") or 0
        )
    else:
        raw_input = usage.get("input")
        if raw_input is None:
            raw_input = usage.get("input_tokens")
        if raw_input is None:
            raw_input = usage.get("uncached_input_tokens")
        cache_read = usage.get("cacheRead")
        if cache_read is None:
            cache_read = usage.get("cache_read")
        if cache_read is None:
            cache_read = usage.get("cache_read_tokens")
        if cache_read is None:
            cache_read = usage.get("n_cache_tokens")
        cache_write = usage.get("cacheWrite")
        if cache_write is None:
            cache_write = usage.get("cache_write")
        if cache_write is None:
            cache_write = usage.get("cache_write_tokens")
        if cache_write is None:
            cache_write = usage.get("cache_creation_input_tokens")
        output = usage.get("output")
        if output is None:
            output = usage.get("output_tokens")
        if output is None:
            output = usage.get("n_output_tokens")
        prompt_tokens = int(raw_input or 0) + int(cache_read or 0) + int(cache_write or 0)
        cached_tokens = int(cache_read or 0)
        completion_tokens = int(output or 0)
    cost_total: float | None = None
    cost = usage.get("cost")
    if isinstance(cost, Mapping):
        if cost.get("total") is not None:
            cost_total = float(cost["total"])
        elif cost.get("totalFromProvider") is not None:
            cost_total = float(cost["totalFromProvider"])
        else:
            parts = [
                float(cost[key])
                for key in ("input", "output", "cacheRead", "cacheWrite")
                if cost.get(key) is not None
            ]
            if parts:
                cost_total = sum(parts)
    elif cost is not None:
        try:
            cost_total = float(cost)
        except (TypeError, ValueError):
            cost_total = None
    if cost_total is None and usage.get("cost_usd") is not None:
        cost_total = float(usage["cost_usd"])
    if cost_total is None and usage.get("total_cost_usd") is not None:
        cost_total = float(usage["total_cost_usd"])
    if cost_total is None:
        cost_total = 0.0
    return {
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "cached_tokens": cached_tokens,
        "cost_usd": round(cost_total, 12),
    }


def _normalize_total(
    prompt: Any, completion: Any, cached: Any, cost: Any
) -> dict[str, Any]:
    return {
        "prompt_tokens": int(prompt or 0),
        "completion_tokens": int(completion or 0),
        "cached_tokens": int(cached or 0),
        "cost_usd": None if cost is None else round(float(cost), 12),
    }


def _totals_from_mapping(mapping: Any) -> dict[str, Any] | None:
    if not isinstance(mapping, Mapping):
        return None
    if any(key in mapping for key in ("total_prompt_tokens", "prompt_tokens")):
        prompt = mapping.get("total_prompt_tokens", mapping.get("prompt_tokens"))
        completion = mapping.get(
            "total_completion_tokens", mapping.get("completion_tokens")
        )
        cached = mapping.get("total_cached_tokens", mapping.get("cached_tokens"))
        cost = mapping.get("total_cost_usd", mapping.get("cost_usd"))
        if any(value is not None for value in (prompt, completion, cached, cost)):
            return _normalize_total(prompt, completion, cached, cost)
    if any(
        key in mapping
        for key in (
            "uncached_input_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "output_tokens",
            "n_input_tokens",
            "n_cache_tokens",
            "n_output_tokens",
        )
    ):
        uncached = int(mapping.get("uncached_input_tokens") or 0)
        cache_read = mapping.get("cache_read_tokens")
        if cache_read is None:
            cache_read = mapping.get("n_cache_tokens")
        cache_write = int(mapping.get("cache_write_tokens") or 0)
        prompt = mapping.get("n_input_tokens")
        if prompt is None:
            prompt = uncached + int(cache_read or 0) + cache_write
        completion = mapping.get("n_output_tokens")
        if completion is None:
            completion = mapping.get("output_tokens")
        cached = mapping.get("n_cache_tokens")
        if cached is None:
            cached = cache_read
        cost = mapping.get("cost_usd")
        return _normalize_total(prompt, completion, cached, cost)
    return None


def _selected_details(details: Any) -> dict[str, Any] | None:
    if not isinstance(details, Mapping):
        return None
    selected: dict[str, Any] = {}
    for key in _DETAIL_KEYS:
        if details.get(key) is not None:
            selected[key] = details[key]
    return selected or None


def _safe_name(text: str) -> str:
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", text).strip("._")
    return cleaned[:120] or "subagent"


def _record_tool_exec_meta(meta_map: dict[str, dict[str, Any]], kind: str, event: Mapping[str, Any]) -> None:
    call_id = (
        event.get("toolCallId")
        or event.get("tool_call_id")
        or event.get("id")
    )
    if call_id is None:
        return
    meta = meta_map.setdefault(str(call_id), {})
    name = event.get("toolName") or event.get("tool_name")
    if name:
        meta["name"] = str(name)
    if kind == "start":
        args = event.get("args")
        if args is None:
            args = event.get("arguments")
        if args is not None:
            meta["args"] = args
        return
    if "result" in event:
        meta["result"] = event.get("result")
    meta["is_error"] = bool(event.get("isError") or event.get("is_error"))
    duration = event.get("durationMs")
    if duration is None:
        duration = event.get("duration_ms")
    if duration is not None:
        meta["duration_ms"] = duration


def _compaction_info_from_event(event: Mapping[str, Any]) -> dict[str, Any]:
    info: dict[str, Any] = {}
    if event.get("reason") is not None:
        info["reason"] = event.get("reason")
    for key in ("aborted", "will_retry", "error_message", "errorMessage"):
        if event.get(key) is not None:
            info[key] = event.get(key)
    result = event.get("result")
    if isinstance(result, Mapping):
        info["result"] = dict(result)
        for key, value in result.items():
            info.setdefault(key, value)
    elif result is not None:
        info["summary"] = _tool_result_text(result)
    return info


class _SessionConverter:
    """把统一的步骤草稿组装成一条 ATIF Trajectory。"""

    def __init__(
        self,
        *,
        default_model: str,
        agent_version: str,
        session_id: str,
        session_dir: str | None,
        diagnostics: Mapping[str, Any] | None,
        totals: Mapping[str, Any] | None,
        source_label: str | None = None,
        trajectory_id: str | None = None,
    ):
        self.default_model = default_model or ""
        self.agent_version = str(agent_version or "unknown")
        self.session_id = session_id
        self.trajectory_id = trajectory_id or session_id
        self.session_dir = session_dir
        self.diagnostics = diagnostics
        self.totals = totals
        self.source_label = source_label
        self.steps: list[dict[str, Any]] = []
        self.entry_steps: dict[str, dict[str, Any]] = {}
        self.tool_call_steps: dict[str, dict[str, Any]] = {}
        self.tool_exec_meta: dict[str, dict[str, Any]] = {}
        self.clock = _Clock()
        self.incomplete = False
        self.bad_lines: list[dict[str, Any]] = []
        self.compactions: list[dict[str, Any]] = []
        self.runs: list[dict[str, Any]] = []
        self.header: dict[str, Any] = {}
        self.links: list[dict[str, Any]] = []
        self.spawned: list[dict[str, Any]] = []
        self.result_events: list[dict[str, Any]] = []
        self.message_entries: list[dict[str, Any]] = []
        self.notes_extra: list[str] = []
        self._pending_run: dict[str, Any] | None = None
        self._current_run_record: dict[str, Any] | None = None
        self._current_run_started = False

    def set_header(self, header: Mapping[str, Any]) -> None:
        if not self.header:
            self.header = dict(header)
            self.clock = _Clock(header.get("timestamp") or header.get("time"))
            return
        for key, value in header.items():
            self.header.setdefault(key, value)

    def note_bad_lines(self, path: Path, bad_lines: Iterable[int]) -> None:
        for line_no in bad_lines:
            self.incomplete = True
            self.bad_lines.append({"file": path.name, "line": int(line_no)})

    def _register_entry(self, entry_id: Any, step: dict[str, Any]) -> None:
        if entry_id is None:
            return
        key = str(entry_id)
        if key and key not in self.entry_steps:
            self.entry_steps[key] = step

    def _add_step(self, step: dict[str, Any]) -> dict[str, Any]:
        if self._pending_run is not None:
            run_index = self._pending_run.get("run_index")
            if run_index is not None:
                extra = step.setdefault("extra", {})
                extra["kiana_run_index"] = int(run_index)
                jsonl_name = self._pending_run.get("jsonl")
                if jsonl_name:
                    extra["kiana_run_jsonl"] = str(jsonl_name)
                if self._pending_run.get("resume"):
                    extra["kiana_resumed"] = True
                if not self._current_run_started:
                    self._current_run_started = True
                    extra["kiana_run_start"] = True
                    if self._current_run_record is not None:
                        self._current_run_record["start_step"] = step
        self.steps.append(step)
        return step

    def begin_run(self, run_info: Mapping[str, Any]) -> None:
        self._pending_run = dict(run_info)
        self._current_run_started = False
        record = {
            "run_index": int(run_info.get("run_index") or (len(self.runs) + 1)),
            "jsonl": str(run_info.get("jsonl") or ""),
            "resume": bool(run_info.get("resume")),
            "start_step": None,
        }
        self._current_run_record = record
        self.runs.append(record)

    def end_run(self) -> None:
        self._pending_run = None
        self._current_run_record = None
        self._current_run_started = False

    def add_user(
        self,
        message: Mapping[str, Any],
        *,
        entry_id: Any = None,
        timestamp: Any = None,
    ) -> dict[str, Any]:
        text, _ = _extract_text_and_reasoning(message.get("content"))
        raw_ts = message.get("timestamp")
        if raw_ts is None:
            raw_ts = timestamp
        step = {
            "source": "user",
            "message": text,
            "timestamp": self.clock.stamp(raw_ts),
        }
        self._add_step(step)
        self._register_entry(entry_id, step)
        self.message_entries.append(
            {
                "entry_id": entry_id,
                "role": "user",
                "text": text,
                "timestamp": raw_ts,
                "step": step,
            }
        )
        return step

    def add_assistant(
        self,
        message: Mapping[str, Any],
        *,
        entry_id: Any = None,
        timestamp: Any = None,
    ) -> dict[str, Any]:
        text, reasoning = _extract_text_and_reasoning(message.get("content"))
        tool_calls = _extract_tool_calls(message.get("content"))
        model = message.get("model") or self.default_model
        metrics = _usage_metrics(message.get("usage"))
        raw_ts = message.get("timestamp")
        if raw_ts is None:
            raw_ts = timestamp
        step: dict[str, Any] = {
            "source": "agent",
            "message": text,
            "timestamp": self.clock.stamp(raw_ts),
            "llm_call_count": 1,
        }
        if model:
            step["model_name"] = str(model)
        if reasoning:
            step["reasoning_content"] = reasoning
        if tool_calls:
            step["tool_calls"] = tool_calls
        if metrics:
            step["metrics"] = metrics
        extra: dict[str, Any] = {}
        stop_reason = message.get("stopReason") or message.get("stop_reason")
        if stop_reason:
            extra["kiana_stop_reason"] = str(stop_reason)
        error = message.get("errorMessage") or message.get("error_message")
        if error:
            extra["kiana_error_message"] = str(error)
        if extra:
            step["extra"] = extra
        self._add_step(step)
        self._register_entry(entry_id, step)
        for call in tool_calls:
            call_id = call.get("tool_call_id")
            if call_id:
                self.tool_call_steps[str(call_id)] = step
                self._merge_tool_exec_into_call(step, str(call_id))
        self.message_entries.append(
            {
                "entry_id": entry_id,
                "role": "assistant",
                "text": text,
                "timestamp": raw_ts,
                "step": step,
            }
        )
        return step

    def _merge_tool_exec_into_call(self, step: dict[str, Any], call_id: str) -> None:
        meta = self.tool_exec_meta.get(call_id)
        if not meta:
            return
        for call in step.get("tool_calls") or []:
            if call.get("tool_call_id") != call_id:
                continue
            if meta.get("name") and (
                not call.get("function_name") or call.get("function_name") == "unknown"
            ):
                call["function_name"] = str(meta["name"])
            if meta.get("args") is not None and not call.get("arguments"):
                call["arguments"] = _normalize_arguments(meta["args"])
            return

    def add_system(
        self,
        message: str,
        *,
        timestamp: Any = None,
        extra: Mapping[str, Any] | None = None,
        entry_id: Any = None,
    ) -> dict[str, Any]:
        step: dict[str, Any] = {
            "source": "system",
            "message": message,
            "timestamp": self.clock.stamp(timestamp),
        }
        if extra:
            step["extra"] = dict(extra)
        self._add_step(step)
        self._register_entry(entry_id, step)
        self.message_entries.append(
            {
                "entry_id": entry_id,
                "role": "system",
                "text": message,
                "timestamp": timestamp,
                "step": step,
            }
        )
        return step

    def record_tool_exec(self, kind: str, event: Mapping[str, Any]) -> None:
        _record_tool_exec_meta(self.tool_exec_meta, kind, event)
        call_id = (
            event.get("toolCallId")
            or event.get("tool_call_id")
            or event.get("id")
        )
        if call_id is not None:
            step = self.tool_call_steps.get(str(call_id))
            if step is not None:
                self._merge_tool_exec_into_call(step, str(call_id))

    def attach_tool_result(
        self,
        message: Mapping[str, Any],
        *,
        entry_id: Any = None,
        timestamp: Any = None,
    ) -> dict[str, Any]:
        raw_call_id = message.get("toolCallId") or message.get("tool_call_id")
        call_id = str(raw_call_id) if raw_call_id is not None and str(raw_call_id) else None
        text, _ = _extract_text_and_reasoning(message.get("content"))
        meta = self.tool_exec_meta.get(call_id or "", {})
        if not text and meta.get("result") is not None:
            text = _tool_result_text(meta.get("result"))
        is_error = message.get("isError")
        if is_error is None:
            is_error = message.get("is_error")
        if is_error is None:
            is_error = meta.get("is_error")
        duration = message.get("durationMs")
        if duration is None:
            duration = message.get("duration_ms")
        if duration is None:
            duration = meta.get("duration_ms")
        tool_name = (
            message.get("toolName")
            or message.get("tool_name")
            or meta.get("name")
        )
        details = _selected_details(message.get("details"))
        extra: dict[str, Any] = {}
        if is_error is not None:
            extra["is_error"] = bool(is_error)
        if duration is not None:
            extra["duration_ms"] = duration
        if tool_name:
            extra["tool_name"] = str(tool_name)
        if details:
            extra["kiana_details"] = details
        usage = _usage_metrics(message.get("usage"))
        if usage:
            extra["kiana_usage"] = usage
        if message.get("nestedCalls"):
            extra["kiana_nested_calls"] = message.get("nestedCalls")
        raw_ts = message.get("timestamp")
        if raw_ts is None:
            raw_ts = timestamp
        result: dict[str, Any] = {"content": text}
        step = self.tool_call_steps.get(call_id) if call_id else None
        if step is None:
            orphan_extra = dict(extra)
            orphan_extra["kiana_orphan_tool_result"] = True
            if call_id:
                orphan_extra["kiana_tool_call_id"] = call_id
            result["extra"] = orphan_extra
            step = {
                "source": "agent",
                "message": "",
                "timestamp": self.clock.stamp(raw_ts),
                "llm_call_count": 0,
                "observation": {"results": [result]},
                "extra": {"kiana_orphan_tool_result": True},
            }
            self._add_step(step)
        else:
            if call_id:
                result["source_call_id"] = call_id
            if extra:
                result["extra"] = extra
            observation = step.get("observation")
            if observation is None:
                observation = {"results": []}
                step["observation"] = observation
            results = observation.setdefault("results", [])
            existing = None
            if call_id:
                for item in results:
                    if item.get("source_call_id") == call_id:
                        existing = item
                        break
            if existing is not None:
                existing.update(result)
            else:
                results.append(result)
        self._register_entry(entry_id, step)
        self.message_entries.append(
            {
                "entry_id": entry_id,
                "role": "toolResult",
                "text": text,
                "timestamp": raw_ts,
                "step": step,
            }
        )
        return step

    def add_compaction(
        self,
        info: Mapping[str, Any],
        *,
        timestamp: Any = None,
        entry_id: Any = None,
    ) -> dict[str, Any]:
        result = info.get("result")
        raw: Mapping[str, Any] = result if isinstance(result, Mapping) else info
        summary = (
            raw.get("summary")
            or info.get("summary")
            or raw.get("systemMessage")
            or info.get("systemMessage")
            or "Context compacted"
        )
        first_kept = raw.get("firstKeptEntryId") or info.get("firstKeptEntryId")
        compaction_meta: dict[str, Any] = {}
        for key in (
            "reason",
            "aborted",
            "will_retry",
            "error_message",
            "errorMessage",
            "firstKeptEntryId",
            "tokensBefore",
            "estimatedTokensAfter",
            "details",
            "usage",
            "fromHook",
            "systemMessage",
            "id",
        ):
            value = info.get(key)
            if value is None:
                value = raw.get(key)
            if value is not None:
                compaction_meta[key] = value
        if entry_id is not None:
            compaction_meta["entry_id"] = str(entry_id)
        copied_steps: list[dict[str, Any]] = []
        if first_kept:
            target = self.entry_steps.get(str(first_kept))
            if target is not None and target in self.steps:
                start_index = self.steps.index(target)
                for item in self.steps[start_index:]:
                    item["is_copied_context"] = True
                    if item not in copied_steps:
                        copied_steps.append(item)
                compaction_meta["copied_context_resolved"] = True
            else:
                compaction_meta["copied_context_resolved"] = False
                compaction_meta["copied_context_unresolved_reason"] = (
                    "firstKeptEntryId not found in parsed session entries"
                )
        details = raw.get("details")
        if not isinstance(details, Mapping):
            details = info.get("details")
        if isinstance(details, Mapping):
            kept = details.get("keptUserEntryIds") or details.get("kept_user_entry_ids")
            if isinstance(kept, list):
                for kept_id in kept:
                    target = self.entry_steps.get(str(kept_id))
                    if target is not None and target in self.steps:
                        target["is_copied_context"] = True
                        if target not in copied_steps:
                            copied_steps.append(target)
        step_extra = {
            "context_management": {"type": "compaction", "boundary": "replace"},
            "kiana_compaction": compaction_meta,
        }
        step: dict[str, Any] = {
            "source": "system",
            "message": str(summary),
            "timestamp": self.clock.stamp(timestamp),
            "extra": step_extra,
        }
        self._add_step(step)
        self._register_entry(entry_id, step)
        self.compactions.append(
            {
                "step": step,
                "info": compaction_meta,
                "copied_steps": copied_steps,
                "first_kept_entry_id": str(first_kept) if first_kept else None,
            }
        )
        return step

    def _finalize_tool_observations(self) -> None:
        for call_id, step in self.tool_call_steps.items():
            self._merge_tool_exec_into_call(step, call_id)
            meta = self.tool_exec_meta.get(call_id)
            if not meta:
                continue
            if not any(key in meta for key in ("result", "is_error", "duration_ms")):
                continue
            observation = step.get("observation")
            results = observation.get("results") if isinstance(observation, Mapping) else None
            if not isinstance(results, list):
                results = []
                observation = {"results": results}
                step["observation"] = observation
            if any(item.get("source_call_id") == call_id for item in results):
                continue
            result: dict[str, Any] = {"source_call_id": call_id}
            if "result" in meta:
                result["content"] = _tool_result_text(meta.get("result"))
            else:
                result["content"] = ""
            extra: dict[str, Any] = {}
            if meta.get("is_error") is not None:
                extra["is_error"] = bool(meta["is_error"])
            if meta.get("duration_ms") is not None:
                extra["duration_ms"] = meta["duration_ms"]
            if meta.get("name"):
                extra["tool_name"] = str(meta["name"])
            if extra:
                result["extra"] = extra
            results.append(result)

    @staticmethod
    def _match_entry(
        run_message: Mapping[str, Any], entry: Mapping[str, Any]
    ) -> bool:
        run_role = str(run_message.get("role") or "")
        if run_role != str(entry.get("role") or ""):
            return False
        run_ts = _parse_datetime(run_message.get("timestamp"))
        entry_ts = _parse_datetime(entry.get("timestamp"))
        if run_ts is not None and entry_ts is not None and run_ts != entry_ts:
            return False
        run_text = str(run_message.get("text") or "").strip()
        entry_text = str(entry.get("text") or "").strip()
        if run_text and entry_text and run_text != entry_text:
            return False
        return True

    def assign_runs(self, run_specs: list[dict[str, Any]]) -> None:
        """持久化会话作为主数据时，用 CLI 每次运行的 message 序列定位运行起点。"""

        entries = self.message_entries
        cursor = 0
        run_starts: list[tuple[dict[str, Any], dict[str, Any] | None]] = []
        for spec in run_specs:
            run_messages = spec.get("messages") or []
            start_entry: dict[str, Any] | None = None
            local_cursor = cursor
            for run_message in run_messages:
                if not isinstance(run_message, Mapping):
                    continue
                normalized = {
                    "role": run_message.get("role"),
                    "timestamp": run_message.get("timestamp"),
                    "text": _extract_text_and_reasoning(run_message.get("content"))[0],
                }
                found_index = None
                for index in range(local_cursor, len(entries)):
                    if self._match_entry(normalized, entries[index]):
                        found_index = index
                        break
                if found_index is None:
                    continue
                if start_entry is None:
                    start_entry = entries[found_index]
                local_cursor = found_index + 1
            if start_entry is None and local_cursor < len(entries):
                start_entry = entries[local_cursor]
                local_cursor += 1
            cursor = local_cursor
            record = {
                "run_index": int(spec.get("run_index") or (len(self.runs) + 1)),
                "jsonl": str(spec.get("jsonl") or ""),
                "resume": bool(spec.get("resume")),
                "start_step": start_entry.get("step") if start_entry else None,
            }
            self.runs.append(record)
            run_starts.append((record, start_entry))
        if not self.steps:
            return
        start_indices: list[int] = []
        for record, start_entry in run_starts:
            step = start_entry.get("step") if start_entry else None
            if step in self.steps:
                start_indices.append(self.steps.index(step))
            else:
                start_indices.append(0 if not start_indices else len(self.steps))
        if run_starts and start_indices:
            start_indices[0] = 0
        for position, (record, _start_entry) in enumerate(run_starts):
            start_index = start_indices[position]
            end_index = (
                start_indices[position + 1]
                if position + 1 < len(start_indices)
                else len(self.steps)
            )
            if start_index >= len(self.steps):
                continue
            for offset, step in enumerate(self.steps[start_index:end_index]):
                extra = step.setdefault("extra", {})
                extra["kiana_run_index"] = record["run_index"]
                if record.get("jsonl"):
                    extra["kiana_run_jsonl"] = record["jsonl"]
                if record.get("resume"):
                    extra["kiana_resumed"] = True
                if offset == 0:
                    extra["kiana_run_start"] = True
                    record["start_step"] = step

    def _final_totals(self) -> tuple[dict[str, Any], str]:
        step_totals = {
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "cached_tokens": 0,
            "cost_usd": 0.0,
        }
        has_step_metrics = False
        for step in self.steps:
            metrics = step.get("metrics")
            if not isinstance(metrics, Mapping):
                continue
            has_step_metrics = True
            step_totals["prompt_tokens"] += int(metrics.get("prompt_tokens") or 0)
            step_totals["completion_tokens"] += int(
                metrics.get("completion_tokens") or 0
            )
            step_totals["cached_tokens"] += int(metrics.get("cached_tokens") or 0)
            step_totals["cost_usd"] += float(metrics.get("cost_usd") or 0.0)
        step_totals["cost_usd"] = round(step_totals["cost_usd"], 12)
        totals: dict[str, Any] | None = None
        source = ""
        if self.totals is not None:
            totals = _totals_from_mapping(self.totals)
            if totals is not None:
                source = "session_total"
        if totals is None and self.diagnostics is not None:
            totals = _totals_from_mapping(self.diagnostics)
            if totals is not None:
                source = "diagnostics"
        if totals is None:
            totals = dict(step_totals)
            source = "session_jsonl" if has_step_metrics else "default_zero"
        for key in ("prompt_tokens", "completion_tokens", "cached_tokens"):
            if totals.get(key) is None:
                totals[key] = step_totals[key]
        if totals.get("cost_usd") is None:
            totals["cost_usd"] = step_totals["cost_usd"]
        totals["cost_usd"] = round(float(totals["cost_usd"]), 12)
        return totals, source

    def finalize(self, *, notes_extra: Iterable[str] = ()) -> dict[str, Any]:
        self._finalize_tool_observations()
        if not self.steps:
            self.incomplete = True
            self.notes_extra.append("No parseable Kiana events were found in the input.")
            step = {
                "source": "system",
                "message": "Kiana trajectory is incomplete: no parseable events",
                "timestamp": self.clock.stamp(None),
                "extra": {"incomplete": True},
            }
            self._add_step(step)
        for index, step in enumerate(self.steps, 1):
            step["step_id"] = index
        for record in self.runs:
            start_step = record.pop("start_step", None)
            record["start_step_id"] = (
                start_step.get("step_id") if isinstance(start_step, Mapping) else None
            )
        if not self.runs and self.steps:
            self.runs.append(
                {
                    "run_index": 1,
                    "jsonl": self.source_label or "",
                    "resume": False,
                    "start_step_id": 1,
                }
            )
        compaction_records: list[dict[str, Any]] = []
        for compaction in self.compactions:
            step = compaction["step"]
            record: dict[str, Any] = {
                "step_id": step.get("step_id"),
                "first_kept_entry_id": compaction.get("first_kept_entry_id"),
                "copied_step_ids": [
                    item.get("step_id")
                    for item in compaction.get("copied_steps") or []
                    if isinstance(item, Mapping)
                ],
            }
            for key, value in (compaction.get("info") or {}).items():
                if key not in record:
                    record[key] = value
            compaction_records.append(record)
        sid = self.session_id or self.header.get("id") or self.header.get("session_id")
        if not sid:
            sid = self.source_label or "unknown-session"
        sid = str(sid)
        trajectory_id = str(self.trajectory_id or sid)
        first_model = ""
        for step in self.steps:
            if step.get("model_name"):
                first_model = str(step["model_name"])
                break
        model_name = self.default_model or first_model or "unknown"
        agent_extra: dict[str, Any] = {
            "kiana": {
                "agent": "kiana",
                "version": self.agent_version,
                "session_id": sid,
            }
        }
        if self.session_dir:
            agent_extra["kiana"]["session_dir"] = self.session_dir
        agent = {
            "name": "kiana",
            "version": self.agent_version,
            "model_name": model_name,
            "extra": agent_extra,
        }
        totals, metrics_source = self._final_totals()
        final_metrics: dict[str, Any] = {
            "total_prompt_tokens": int(totals["prompt_tokens"]),
            "total_completion_tokens": int(totals["completion_tokens"]),
            "total_cached_tokens": int(totals["cached_tokens"]),
            "total_cost_usd": round(float(totals["cost_usd"]), 12),
            "total_steps": len(self.steps),
        }
        diagnostics_missing = self.diagnostics is None
        kiana_extra: dict[str, Any] = {
            "agent": "kiana",
            "version": self.agent_version,
            "model": model_name,
            "session_id": sid,
            "runs": self.runs,
            "compactions": compaction_records,
            "incomplete": self.incomplete,
            "bad_json_lines": self.bad_lines,
            "diagnostics": {
                "provided": not diagnostics_missing,
                "metrics_source": metrics_source,
            },
            "links": self.links,
            "spawned": self.spawned,
        }
        if self.session_dir:
            kiana_extra["session_dir"] = self.session_dir
        if self.source_label:
            kiana_extra["source"] = self.source_label
        root_extra: dict[str, Any] = {"kiana": kiana_extra}
        if self.incomplete:
            root_extra["incomplete"] = True
            root_extra["bad_json_lines"] = self.bad_lines
        notes: list[str] = ["ATIF trajectory converted from Kiana session JSONL."]
        if len(self.runs) > 1 or any(record.get("resume") for record in self.runs):
            notes.append(
                "Multiple Kiana runs are merged into one trajectory; each run start "
                "is marked by step extra.kiana_run_start and root extra.kiana.runs."
            )
        if compaction_records:
            notes.append(
                "Context compaction events are preserved as source='system' steps; "
                "steps marked is_copied_context were retained into the post-compaction "
                "context per firstKeptEntryId."
            )
            if any(
                record.get("copied_context_resolved") is False
                for record in compaction_records
            ):
                notes.append(
                    "Some compaction firstKeptEntryId values could not be mapped to "
                    "steps without persisted session entry IDs."
                )
            if any(step.get("is_copied_context") for step in self.steps):
                notes.append(
                    "final_metrics includes all steps, including is_copied_context "
                    "steps, so totals match diagnostics.json."
                )
        if self.incomplete:
            line_numbers = ", ".join(
                str(item.get("line")) for item in self.bad_lines
            ) or "unknown"
            notes.append(
                f"Trajectory is incomplete: malformed JSONL line(s) {line_numbers} "
                "were skipped; preceding steps are exported."
            )
        if diagnostics_missing:
            notes.append(
                "diagnostics.json was not provided; token and cost metrics were "
                "derived from session JSONL or defaulted to zero."
            )
        notes.extend(self.notes_extra)
        notes.extend(str(item) for item in notes_extra)
        trajectory: dict[str, Any] = {
            "schema_version": ATIF_SCHEMA_VERSION,
            "session_id": sid,
            "trajectory_id": trajectory_id,
            "agent": agent,
            "steps": self.steps,
            "notes": " ".join(notes),
            "final_metrics": final_metrics,
            "extra": root_extra,
        }
        return trajectory


def _read_cli_run(path: Path) -> dict[str, Any]:
    events, bad_lines = _read_json_lines(path)
    header: dict[str, Any] = {}
    messages: list[dict[str, Any]] = []
    for event in events:
        if event.get("type") == "session":
            header = event
            break
    for event in events:
        if event.get("type") != "message_end":
            continue
        message = event.get("message")
        if isinstance(message, Mapping):
            messages.append(dict(message))
    return {
        "path": path,
        "header": header,
        "events": events,
        "messages": messages,
        "bad_lines": bad_lines,
    }


def _handle_cli_message(conv: _SessionConverter, event: Mapping[str, Any]) -> None:
    message = event.get("message")
    if not isinstance(message, Mapping):
        return
    role = message.get("role")
    timestamp = message.get("timestamp")
    if timestamp is None:
        timestamp = event.get("timestamp")
    if role == "user":
        conv.add_user(message, timestamp=timestamp)
    elif role == "assistant":
        conv.add_assistant(message, timestamp=timestamp)
    elif role in ("toolResult", "tool_result"):
        conv.attach_tool_result(message, timestamp=timestamp)
    elif role == "system":
        text, _ = _extract_text_and_reasoning(message.get("content"))
        conv.add_system(text, timestamp=timestamp)
    elif role == "compactionSummary":
        summary = message.get("summary")
        if not isinstance(summary, str) or not summary:
            summary, _ = _extract_text_and_reasoning(message.get("content"))
        conv.add_compaction(
            {"summary": summary or "Context compacted"}, timestamp=timestamp
        )


def _process_cli_events(conv: _SessionConverter, events: Iterable[Mapping[str, Any]]) -> None:
    for event in events:
        if not isinstance(event, Mapping):
            continue
        kind = event.get("type")
        if kind == "session":
            conv.set_header(event)
        elif kind == "message_end":
            _handle_cli_message(conv, event)
        elif kind == "tool_execution_start":
            conv.record_tool_exec("start", event)
        elif kind == "tool_execution_end":
            conv.record_tool_exec("end", event)
        elif kind in ("compaction_end", "auto_compaction_end"):
            conv.add_compaction(
                _compaction_info_from_event(event), timestamp=event.get("timestamp")
            )
        elif kind == "result":
            conv.result_events.append(dict(event))


def _parse_persisted(conv: _SessionConverter, path: Path) -> None:
    events, bad_lines = _read_json_lines(path)
    conv.note_bad_lines(path, bad_lines)
    for entry in events:
        kind = entry.get("type")
        if kind in ("session", "session_header"):
            conv.set_header(entry)
            continue
        if kind == "message":
            message = entry.get("message")
            if not isinstance(message, Mapping):
                continue
            entry_id = entry.get("id")
            timestamp = message.get("timestamp")
            if timestamp is None:
                timestamp = entry.get("timestamp")
            role = message.get("role")
            if role == "user":
                conv.add_user(message, entry_id=entry_id, timestamp=timestamp)
            elif role == "assistant":
                conv.add_assistant(message, entry_id=entry_id, timestamp=timestamp)
            elif role in ("toolResult", "tool_result"):
                conv.attach_tool_result(message, entry_id=entry_id, timestamp=timestamp)
            elif role == "system":
                text, _ = _extract_text_and_reasoning(message.get("content"))
                conv.add_system(text, timestamp=timestamp, entry_id=entry_id)
            elif role == "compactionSummary":
                summary = message.get("summary")
                if not isinstance(summary, str) or not summary:
                    summary, _ = _extract_text_and_reasoning(message.get("content"))
                conv.add_compaction(
                    {"summary": summary or "Context compacted"},
                    timestamp=timestamp,
                    entry_id=entry_id,
                )
            continue
        if kind == "compaction":
            conv.add_compaction(
                entry,
                timestamp=entry.get("timestamp"),
                entry_id=entry.get("id"),
            )
            continue
        if kind == "custom":
            custom_type = entry.get("customType") or entry.get("custom_type")
            data = entry.get("data")
            if custom_type == "kiana.subagent.link" and isinstance(data, Mapping):
                conv.links.append(dict(data))
            elif custom_type == "kiana.subagent.spawned" and isinstance(data, Mapping):
                conv.spawned.append(dict(data))


def _build_child_trajectory(
    path: Path,
    *,
    index: int,
    parent_session_id: str,
    parent_trajectory_id: str,
    parent_trajectory_path: str,
    subagent_output_prefix: str,
    default_model: str,
    agent_version: str,
) -> dict[str, Any]:
    header = read_session_header(path)
    link = _read_subagent_link(path)
    child_sid = (
        header.get("id")
        or header.get("session_id")
        or link.get("childSessionId")
        or f"{parent_session_id}:subagent:{index + 1}"
    )
    child_sid = str(child_sid)
    parent_sid = (
        header.get("parentSession")
        or header.get("parent_session")
        or link.get("parentSessionId")
        or parent_session_id
    )
    conv = _SessionConverter(
        default_model=default_model,
        agent_version=agent_version,
        session_id=child_sid,
        session_dir=None,
        diagnostics=None,
        totals=None,
        source_label=path.name,
        trajectory_id=child_sid,
    )
    if has_persisted_entries(path):
        _parse_persisted(conv, path)
    else:
        run = _read_cli_run(path)
        conv.note_bad_lines(path, run["bad_lines"])
        if run["header"]:
            conv.set_header(run["header"])
        conv.begin_run({"run_index": 1, "jsonl": path.name, "resume": False})
        _process_cli_events(conv, run["events"])
        conv.end_run()
    child_root = conv.finalize()
    child_root["trajectory_id"] = child_sid
    child_root["session_id"] = child_sid
    filename = f"{_safe_name(child_sid)}.trajectory.json"
    relpath = f"{subagent_output_prefix}/{filename}"
    child_extra = child_root.setdefault("extra", {})
    link_info = dict(link)
    link_info.setdefault("parentSessionId", str(parent_sid))
    link_info.setdefault("childSessionId", child_sid)
    link_info["parent_trajectory_id"] = parent_trajectory_id
    link_info["parent_trajectory_path"] = parent_trajectory_path
    child_extra["kiana_subagent"] = link_info
    child_extra["kiana_parent"] = {
        "session_id": str(parent_sid),
        "trajectory_id": parent_trajectory_id,
        "trajectory_path": parent_trajectory_path,
    }
    child_extra["kiana_subagent_file"] = relpath
    return {
        "path": path,
        "root": child_root,
        "session_id": child_sid,
        "link": link_info,
        "agent": link_info.get("agent"),
        "relpath": relpath,
        "filename": filename,
        "assigned": False,
    }


def _match_subagents(root: dict[str, Any], children: list[dict[str, Any]]) -> None:
    if not children:
        return
    for step in root.get("steps") or []:
        observation = step.get("observation")
        if not isinstance(observation, Mapping):
            continue
        call_names: dict[str, str] = {}
        for call in step.get("tool_calls") or []:
            if isinstance(call, Mapping):
                call_names[str(call.get("tool_call_id"))] = str(
                    call.get("function_name") or ""
                )
        for result in observation.get("results") or []:
            if not isinstance(result, dict):
                continue
            result_extra = result.get("extra")
            details = (
                result_extra.get("kiana_details")
                if isinstance(result_extra, Mapping)
                else None
            )
            if not isinstance(details, Mapping):
                details = {}
            source_call_id = result.get("source_call_id")
            tool_name = str(call_names.get(str(source_call_id)) or "")
            matched: dict[str, Any] | None = None
            session_file = details.get("sessionFile") or details.get("session_file")
            if session_file:
                basename = Path(str(session_file)).name
                for child in children:
                    if child["assigned"]:
                        continue
                    if (
                        child["path"].name == basename
                        or child["session_id"] in str(session_file)
                        or basename == child["filename"]
                    ):
                        matched = child
                        break
            if matched is None and details.get("agent"):
                for child in children:
                    if child["assigned"]:
                        continue
                    if child.get("agent") == details.get("agent"):
                        matched = child
                        break
            if matched is None and (
                details.get("workId")
                or details.get("runId")
                or tool_name in ("task", "work_task", "subagent")
            ):
                for child in children:
                    if not child["assigned"]:
                        matched = child
                        break
            if matched is None:
                continue
            matched["assigned"] = True
            ref_extra: dict[str, Any] = {}
            for key in ("agent", "workId", "runId", "sidechainId", "description", "status"):
                value = details.get(key)
                if value is None:
                    value = matched["link"].get(key)
                if value is not None:
                    ref_extra[key] = value
            ref: dict[str, Any] = {
                "trajectory_id": matched["session_id"],
                "session_id": matched["session_id"],
                "trajectory_path": matched["relpath"],
            }
            if ref_extra:
                ref["extra"] = ref_extra
            result["subagent_trajectory_ref"] = [ref]
            child_extra = matched["root"].setdefault("extra", {})
            work_info: dict[str, Any] = {}
            for key in (
                "workId",
                "runId",
                "generation",
                "status",
                "agent",
                "sessionFile",
            ):
                value = details.get(key)
                if value is not None:
                    work_info[key] = value
            if work_info:
                child_extra["kiana_work"] = work_info
                matched["link"].update(
                    {key: value for key, value in work_info.items() if key in ("workId", "runId")}
                )
            parent_info = child_extra.setdefault("kiana_parent", {})
            if step.get("step_id") is not None:
                parent_info["step_id"] = step.get("step_id")
            if source_call_id is not None:
                parent_info["tool_call_id"] = source_call_id
            matched["matched_step_id"] = step.get("step_id")


def build_trajectory(
    run_jsonl_paths: Iterable[Path | str] = (),
    *,
    session_entries_path: Path | str | None = None,
    subagent_paths: Iterable[Path | str] = (),
    diagnostics: Mapping[str, Any] | None = None,
    totals: Mapping[str, Any] | None = None,
    agent_version: str = "unknown",
    model_name: str | None = None,
    session_id: str | None = None,
    session_dir: str | None = None,
    run_metadata: Iterable[Mapping[str, Any]] | None = None,
    subagent_output_prefix: str = "subagents",
    parent_trajectory_filename: str = "trajectory.json",
    source_label: str | None = None,
    notes_extra: Iterable[str] = (),
) -> dict[str, Any]:
    """转换并校验一条 ATIF Trajectory；校验失败会抛 ValueError。"""

    run_paths = [Path(path) for path in run_jsonl_paths]
    run_data: list[dict[str, Any]] = []
    for path in run_paths:
        if not path.is_file():
            continue
        run_data.append(_read_cli_run(path))
    persisted_path: Path | None = None
    if session_entries_path is not None:
        candidate = Path(session_entries_path)
        if candidate.is_file() and has_persisted_entries(candidate):
            persisted_path = candidate
    target_session_id = session_id
    if not target_session_id:
        for item in run_data:
            header_id = item["header"].get("id") or item["header"].get("session_id")
            if header_id:
                target_session_id = str(header_id)
                break
    if not target_session_id and persisted_path is not None:
        header = read_session_header(persisted_path)
        header_id = header.get("id") or header.get("session_id")
        if header_id:
            target_session_id = str(header_id)
    if not target_session_id:
        target_session_id = source_label or "unknown-session"
    target_session_id = str(target_session_id)
    filtered_runs: list[dict[str, Any]] = []
    for item in run_data:
        header_id = item["header"].get("id") or item["header"].get("session_id")
        if header_id and str(header_id) != target_session_id:
            continue
        filtered_runs.append(item)
    run_data = filtered_runs
    tool_exec_meta: dict[str, dict[str, Any]] = {}
    for item in run_data:
        for event in item["events"]:
            kind = event.get("type")
            if kind == "tool_execution_start":
                _record_tool_exec_meta(tool_exec_meta, "start", event)
            elif kind == "tool_execution_end":
                _record_tool_exec_meta(tool_exec_meta, "end", event)
    conv = _SessionConverter(
        default_model=model_name or "",
        agent_version=agent_version,
        session_id=target_session_id,
        session_dir=session_dir,
        diagnostics=diagnostics,
        totals=totals,
        source_label=source_label,
    )
    conv.tool_exec_meta = tool_exec_meta
    meta_list = [dict(item) for item in run_metadata] if run_metadata is not None else []
    if persisted_path is not None:
        _parse_persisted(conv, persisted_path)
        specs: list[dict[str, Any]] = []
        for index, item in enumerate(run_data):
            meta = meta_list[index] if index < len(meta_list) else {}
            specs.append(
                {
                    "run_index": int(meta.get("run_index") or index + 1),
                    "jsonl": str(meta.get("jsonl") or item["path"].name),
                    "resume": bool(meta.get("resume", index > 0)),
                    "messages": item["messages"],
                }
            )
        if not specs:
            specs = [
                {
                    "run_index": 1,
                    "jsonl": persisted_path.name,
                    "resume": False,
                    "messages": [],
                }
            ]
        conv.assign_runs(specs)
        for item in run_data:
            for event in item["events"]:
                if event.get("type") == "result":
                    conv.result_events.append(dict(event))
    else:
        for index, item in enumerate(run_data):
            meta = meta_list[index] if index < len(meta_list) else {}
            conv.note_bad_lines(item["path"], item["bad_lines"])
            if item["header"]:
                conv.set_header(item["header"])
            conv.begin_run(
                {
                    "run_index": int(meta.get("run_index") or index + 1),
                    "jsonl": str(meta.get("jsonl") or item["path"].name),
                    "resume": bool(meta.get("resume", index > 0)),
                }
            )
            _process_cli_events(conv, item["events"])
            conv.end_run()
        if not run_data and session_entries_path is not None:
            candidate = Path(session_entries_path)
            if candidate.is_file():
                run = _read_cli_run(candidate)
                conv.note_bad_lines(candidate, run["bad_lines"])
                if run["header"]:
                    conv.set_header(run["header"])
                conv.begin_run(
                    {"run_index": 1, "jsonl": candidate.name, "resume": False}
                )
                _process_cli_events(conv, run["events"])
                conv.end_run()
    root = conv.finalize(notes_extra=list(notes_extra))
    parent_trajectory_id = str(root.get("trajectory_id") or target_session_id)
    parent_trajectory_path = f"../{parent_trajectory_filename}"
    children: list[dict[str, Any]] = []
    for index, raw_path in enumerate(subagent_paths):
        path = Path(raw_path)
        if not path.is_file():
            continue
        children.append(
            _build_child_trajectory(
                path,
                index=index,
                parent_session_id=target_session_id,
                parent_trajectory_id=parent_trajectory_id,
                parent_trajectory_path=parent_trajectory_path,
                subagent_output_prefix=subagent_output_prefix,
                default_model=model_name or "",
                agent_version=agent_version,
            )
        )
    if children:
        _match_subagents(root, children)
        root["subagent_trajectories"] = [child["root"] for child in children]
        subagent_records: list[dict[str, Any]] = []
        for child in children:
            record: dict[str, Any] = {
                "trajectory_id": child["session_id"],
                "session_id": child["session_id"],
                "trajectory_path": child["relpath"],
                "parent_session_id": target_session_id,
                "parent_trajectory_id": parent_trajectory_id,
            }
            for key in ("agent", "workId", "runId", "sidechainId", "matched_step_id"):
                value = child["link"].get(key)
                if value is None:
                    value = child.get(key)
                if value is not None:
                    record[key] = value
            subagent_records.append(record)
        root_extra = root.setdefault("extra", {})
        root_extra["subagents"] = subagent_records
        kiana_extra = root_extra.setdefault("kiana", {})
        if isinstance(kiana_extra, dict):
            kiana_extra["subagents"] = subagent_records
        child_totals = {
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "cached_tokens": 0,
            "cost_usd": 0.0,
        }
        for child in children:
            metrics = child["root"].get("final_metrics") or {}
            child_totals["prompt_tokens"] += int(metrics.get("total_prompt_tokens") or 0)
            child_totals["completion_tokens"] += int(
                metrics.get("total_completion_tokens") or 0
            )
            child_totals["cached_tokens"] += int(metrics.get("total_cached_tokens") or 0)
            child_totals["cost_usd"] += float(metrics.get("total_cost_usd") or 0.0)
        child_totals["cost_usd"] = round(child_totals["cost_usd"], 12)
        final_metrics = root.setdefault("final_metrics", {})
        final_extra = final_metrics.setdefault("extra", {})
        final_extra["kiana_subagent_totals"] = child_totals
        notes = root.get("notes") or ""
        notes = (
            notes
            + " Root final_metrics covers the main trajectory steps to match "
            "diagnostics.json; embedded subagent totals are in "
            "final_metrics.extra.kiana_subagent_totals and each subagent's final_metrics."
        )
        unmatched = [child["session_id"] for child in children if not child["assigned"]]
        if unmatched:
            notes += (
                " Embedded subagent trajectory/trajectories without a parent "
                "observation reference: " + ", ".join(unmatched) + "."
            )
        root["notes"] = notes
    return _validate_and_normalize(root)


def write_bundle(
    trajectory: Mapping[str, Any],
    output_path: Path | str,
    *,
    subagent_output_prefix: str = "subagents",
) -> list[Path]:
    """写出根 trajectory 和所有嵌入的子轨迹文件，返回写出的路径列表。"""

    output = Path(output_path)
    output.parent.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    output.write_text(
        json.dumps(dict(trajectory), indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    written.append(output)
    for child in trajectory.get("subagent_trajectories") or []:
        if not isinstance(child, Mapping):
            continue
        child_extra = child.get("extra")
        relpath = None
        if isinstance(child_extra, Mapping):
            relpath = child_extra.get("kiana_subagent_file")
        if not isinstance(relpath, str) or not relpath:
            child_sid = str(child.get("trajectory_id") or "subagent")
            relpath = f"{subagent_output_prefix}/{_safe_name(child_sid)}.trajectory.json"
        child_path = output.parent / relpath
        child_path.parent.mkdir(parents=True, exist_ok=True)
        child_path.write_text(
            json.dumps(dict(child), indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        written.append(child_path)
    return written


def _strip_none(value: Any) -> Any:
    if isinstance(value, dict):
        return {
            key: _strip_none(item)
            for key, item in value.items()
            if item is not None
        }
    if isinstance(value, list):
        return [_strip_none(item) for item in value]
    return value


def _validate_and_normalize(payload: dict[str, Any]) -> dict[str, Any]:
    """有 Harbor 时用 Trajectory.model_validate，否则用等价的严格规则校验。"""

    try:
        from harbor.models.trajectories import Trajectory  # type: ignore
    except Exception:
        Trajectory = None  # type: ignore[assignment]
    if Trajectory is not None:
        model = Trajectory.model_validate(payload)
        return model.to_json_dict(exclude_none=True)
    _validate_fallback(payload)
    return _strip_none(payload)


def _fail(message: str) -> None:
    raise ValueError(f"invalid ATIF trajectory: {message}")


def _validate_content(value: Any, where: str) -> None:
    if isinstance(value, str):
        return
    if not isinstance(value, list):
        _fail(f"{where} must be a string or list of content parts")
    for index, part in enumerate(value):
        if not isinstance(part, Mapping):
            _fail(f"{where}[{index}] must be an object")
        unknown = set(part) - CONTENT_PART_FIELDS
        if unknown:
            _fail(f"{where}[{index}] has unknown fields {sorted(unknown)}")
        part_type = part.get("type")
        if part_type not in ("text", "image", "audio"):
            _fail(f"{where}[{index}].type is invalid: {part_type!r}")
        if part_type == "text":
            if not isinstance(part.get("text"), str):
                _fail(f"{where}[{index}].text is required for text part")
        else:
            source = part.get("source")
            if not isinstance(source, Mapping):
                _fail(f"{where}[{index}].source is required for {part_type} part")
            if not isinstance(source.get("media_type"), str) or not isinstance(
                source.get("path"), str
            ):
                _fail(f"{where}[{index}].source needs media_type and path")


def _validate_metrics(value: Any, where: str) -> None:
    if not isinstance(value, Mapping):
        _fail(f"{where} must be an object")
    unknown = set(value) - METRICS_FIELDS
    if unknown:
        _fail(f"{where} has unknown fields {sorted(unknown)}")
    for key in ("prompt_tokens", "completion_tokens", "cached_tokens"):
        if key in value and value[key] is not None and (
            isinstance(value[key], bool) or not isinstance(value[key], int)
        ):
            _fail(f"{where}.{key} must be an integer")
    if "cost_usd" in value and value["cost_usd"] is not None and (
        isinstance(value["cost_usd"], bool)
        or not isinstance(value["cost_usd"], (int, float))
    ):
        _fail(f"{where}.cost_usd must be a number")
    if "extra" in value and not isinstance(value["extra"], Mapping):
        _fail(f"{where}.extra must be an object")


def _validate_step(step: Any, expected_id: int, where: str) -> None:
    if not isinstance(step, Mapping):
        _fail(f"{where} must be an object")
    unknown = set(step) - STEP_FIELDS
    if unknown:
        _fail(f"{where} has unknown fields {sorted(unknown)}")
    for key in ("step_id", "source", "message"):
        if key not in step:
            _fail(f"{where}.{key} is required")
    if isinstance(step["step_id"], bool) or step["step_id"] != expected_id:
        _fail(f"{where}.step_id expected {expected_id}, got {step['step_id']!r}")
    source = step["source"]
    if source not in ("system", "user", "agent"):
        _fail(f"{where}.source is invalid: {source!r}")
    if "timestamp" in step and step["timestamp"] is not None:
        if _parse_datetime(step["timestamp"]) is None:
            _fail(f"{where}.timestamp is not valid ISO 8601")
    _validate_content(step["message"], f"{where}.message")
    if source != "agent":
        for field in NON_AGENT_FORBIDDEN_FIELDS:
            if step.get(field) is not None:
                _fail(f"{where}.{field} is only allowed for source='agent'")
    if "reasoning_content" in step and step["reasoning_content"] is not None and not isinstance(
        step["reasoning_content"], str
    ):
        _fail(f"{where}.reasoning_content must be a string")
    if "model_name" in step and step["model_name"] is not None and not isinstance(
        step["model_name"], str
    ):
        _fail(f"{where}.model_name must be a string")
    if "llm_call_count" in step and step["llm_call_count"] is not None:
        count = step["llm_call_count"]
        if isinstance(count, bool) or not isinstance(count, int) or count < 0:
            _fail(f"{where}.llm_call_count must be a non-negative integer")
        if source == "agent" and count == 0:
            if step.get("metrics") is not None or step.get("reasoning_content") is not None:
                _fail(f"{where} with llm_call_count=0 cannot have metrics/reasoning_content")
    if "is_copied_context" in step and step["is_copied_context"] is not None and not isinstance(
        step["is_copied_context"], bool
    ):
        _fail(f"{where}.is_copied_context must be a boolean")
    if "extra" in step and not isinstance(step["extra"], Mapping):
        _fail(f"{where}.extra must be an object")
    tool_call_ids: set[str] = set()
    if step.get("tool_calls") is not None:
        calls = step["tool_calls"]
        if not isinstance(calls, list):
            _fail(f"{where}.tool_calls must be a list")
        for index, call in enumerate(calls):
            call_where = f"{where}.tool_calls[{index}]"
            if not isinstance(call, Mapping):
                _fail(f"{call_where} must be an object")
            unknown = set(call) - TOOL_CALL_FIELDS
            if unknown:
                _fail(f"{call_where} has unknown fields {sorted(unknown)}")
            for key in ("tool_call_id", "function_name", "arguments"):
                if key not in call:
                    _fail(f"{call_where}.{key} is required")
            if not isinstance(call["tool_call_id"], str) or not isinstance(
                call["function_name"], str
            ):
                _fail(f"{call_where} ids/names must be strings")
            if not isinstance(call["arguments"], Mapping):
                _fail(f"{call_where}.arguments must be an object")
            tool_call_ids.add(call["tool_call_id"])
    if step.get("metrics") is not None:
        _validate_metrics(step["metrics"], f"{where}.metrics")
    if step.get("observation") is not None:
        observation = step["observation"]
        if not isinstance(observation, Mapping):
            _fail(f"{where}.observation must be an object")
        unknown = set(observation) - OBSERVATION_FIELDS
        if unknown:
            _fail(f"{where}.observation has unknown fields {sorted(unknown)}")
        results = observation.get("results")
        if not isinstance(results, list):
            _fail(f"{where}.observation.results must be a list")
        for index, result in enumerate(results):
            result_where = f"{where}.observation.results[{index}]"
            if not isinstance(result, Mapping):
                _fail(f"{result_where} must be an object")
            unknown = set(result) - OBSERVATION_RESULT_FIELDS
            if unknown:
                _fail(f"{result_where} has unknown fields {sorted(unknown)}")
            source_call_id = result.get("source_call_id")
            if source_call_id is not None:
                if not isinstance(source_call_id, str) or source_call_id not in tool_call_ids:
                    _fail(
                        f"{result_where}.source_call_id {source_call_id!r} not in step tool_calls"
                    )
            if result.get("content") is not None:
                _validate_content(result["content"], f"{result_where}.content")
            if result.get("subagent_trajectory_ref") is not None:
                refs = result["subagent_trajectory_ref"]
                if not isinstance(refs, list):
                    _fail(f"{result_where}.subagent_trajectory_ref must be a list")
                for ref_index, ref in enumerate(refs):
                    ref_where = f"{result_where}.subagent_trajectory_ref[{ref_index}]"
                    if not isinstance(ref, Mapping):
                        _fail(f"{ref_where} must be an object")
                    unknown = set(ref) - SUBAGENT_REF_FIELDS
                    if unknown:
                        _fail(f"{ref_where} has unknown fields {sorted(unknown)}")
                    if ref.get("trajectory_id") is None and ref.get("trajectory_path") is None:
                        _fail(f"{ref_where} needs trajectory_id or trajectory_path")
                    for key in ("trajectory_id", "session_id", "trajectory_path"):
                        if ref.get(key) is not None and not isinstance(ref[key], str):
                            _fail(f"{ref_where}.{key} must be a string")
                    if ref.get("extra") is not None and not isinstance(
                        ref["extra"], Mapping
                    ):
                        _fail(f"{ref_where}.extra must be an object")
            if result.get("extra") is not None and not isinstance(result["extra"], Mapping):
                _fail(f"{result_where}.extra must be an object")


def _validate_fallback(payload: Any) -> None:
    if not isinstance(payload, Mapping):
        _fail("root must be an object")
    unknown = set(payload) - TOP_LEVEL_FIELDS
    if unknown:
        _fail(f"root has unknown fields {sorted(unknown)}")
    schema_version = payload.get("schema_version", ATIF_SCHEMA_VERSION)
    if schema_version not in ATIF_SCHEMA_VERSIONS:
        _fail(f"unsupported schema_version {schema_version!r}")
    agent = payload.get("agent")
    if not isinstance(agent, Mapping):
        _fail("agent is required")
    unknown = set(agent) - AGENT_FIELDS
    if unknown:
        _fail(f"agent has unknown fields {sorted(unknown)}")
    if not isinstance(agent.get("name"), str) or not isinstance(
        agent.get("version"), str
    ):
        _fail("agent.name and agent.version are required strings")
    if agent.get("extra") is not None and not isinstance(agent["extra"], Mapping):
        _fail("agent.extra must be an object")
    steps = payload.get("steps")
    if not isinstance(steps, list) or not steps:
        _fail("steps must be a non-empty list")
    for index, step in enumerate(steps):
        _validate_step(step, index + 1, f"steps[{index}]")
    if payload.get("final_metrics") is not None:
        final_metrics = payload["final_metrics"]
        if not isinstance(final_metrics, Mapping):
            _fail("final_metrics must be an object")
        unknown = set(final_metrics) - FINAL_METRICS_FIELDS
        if unknown:
            _fail(f"final_metrics has unknown fields {sorted(unknown)}")
        if final_metrics.get("total_steps") is not None:
            total_steps = final_metrics["total_steps"]
            if isinstance(total_steps, bool) or not isinstance(total_steps, int) or total_steps < 0:
                _fail("final_metrics.total_steps must be a non-negative integer")
    if payload.get("extra") is not None and not isinstance(payload["extra"], Mapping):
        _fail("extra must be an object")
    if payload.get("notes") is not None and not isinstance(payload["notes"], str):
        _fail("notes must be a string")
    for key in ("session_id", "trajectory_id", "continued_trajectory_ref"):
        if payload.get(key) is not None and not isinstance(payload[key], str):
            _fail(f"{key} must be a string")
    children = payload.get("subagent_trajectories")
    if children is not None:
        if not isinstance(children, list):
            _fail("subagent_trajectories must be a list")
        seen: set[str] = set()
        for index, child in enumerate(children):
            if not isinstance(child, Mapping):
                _fail(f"subagent_trajectories[{index}] must be an object")
            child_id = child.get("trajectory_id")
            if not isinstance(child_id, str) or not child_id:
                _fail(f"subagent_trajectories[{index}].trajectory_id is required")
            if child_id in seen:
                _fail(f"subagent_trajectories[{index}].trajectory_id is not unique")
            seen.add(child_id)
            _validate_fallback(child)
