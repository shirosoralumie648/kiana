#!/usr/bin/env python3
"""Transparent local HTTP wiretap proxy + deterministic trace diagnostics for Kiana evals.

Replaces manual `socat` forwarding for loopback-only gateways while capturing raw
request/response payloads (with credentials redacted) and computing wire-level
diagnostics:
  - KV-Cache prefix breakpoint detection (exact first differing path/index)
  - GoalContract / must_not constraint survival across turns
  - Cross-Work canary contamination & required-canary recall
  - Token breakdown (uncached input / cache read / cache write / thinking / output)
  - Tool call pathology & online MAST loop/error probes

Usage:
  # Serve as reverse proxy for Docker containers -> loopback gateway
  python3 evals/tools/wiretap_proxy.py serve \
    --bind 172.17.0.1:3426 \
    --upstream http://127.0.0.1:3425 \
    --out-dir /data/kiana-evals/wiretap

  # Clients can optionally prefix paths with /trial/<trial_id>/v1/messages
  # (or pass X-Kiana-Trial-Id header) to isolate logs per trial.

  # Analyze a captured trial directory offline:
  python3 evals/tools/wiretap_proxy.py analyze \
    --trial-dir /data/kiana-evals/wiretap/<trial_id> \
    [--must-not "do not modify tests"] \
    [--forbidden-canary "SECRET_WORK_B"] \
    [--required-canary "FACT_WORK_A"]

  # Recompute prefix breaks from recorded turn-*.req.json under normalized rules
  # without touching the original wiretap_summary.json:
  python3 evals/tools/wiretap_proxy.py recompute-prefix \
    --trial-dir /data/kiana-evals/wiretap/<trial_id> \
    [--trial-dir /data/kiana-evals/wiretap/<trial_id_2> ...] \
    [--output /path/to/prefix-recompute.json]

  # Keep real upstream credentials on the host (containers only see a placeholder):
  python3 evals/tools/wiretap_proxy.py serve \
    --bind 172.17.0.1:3426 --upstream https://gateway.example.com \
    --out-dir /data/kiana-evals/wiretap \
    --inject-auth-env OPENAI_API_KEY
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
import re
import signal
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

SENSITIVE_HEADER_KEYS = {
    "authorization",
    "x-api-key",
    "api-key",
    "proxy-authorization",
    "cookie",
    "set-cookie",
}

TRIAL_PREFIX_RE = re.compile(r"^/trial/([^/]+)(/.*)$")

# Non-secret value placed inside evaluation containers when the host proxy injects auth.
PROXY_PLACEHOLDER_KEY = "eval-proxy-injected"
AUTH_HEADER_NAMES = ("authorization", "x-api-key")


def redact_headers(headers: list[tuple[str, str]]) -> dict[str, str]:
    out: dict[str, str] = {}
    for key, value in headers:
        if key.lower() in SENSITIVE_HEADER_KEYS:
            out[key] = "<REDACTED>"
        else:
            out[key] = value
    return out


def canonical_json_bytes(obj: Any) -> bytes:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def sha256_obj(obj: Any) -> str:
    return hashlib.sha256(canonical_json_bytes(obj)).hexdigest()


def token_count(value: Any) -> int | None:
    return value if type(value) is int and value >= 0 else None


def usage_summary(raw: dict, protocol: str, final: bool) -> dict:
    """Normalize one cumulative provider snapshot. Reasoning is included in output."""
    anthropic = protocol == "messages"
    chat = protocol == "chat"
    input_count = token_count(raw.get("prompt_tokens" if chat else "input_tokens"))
    output_count = token_count(raw.get("completion_tokens" if chat else "output_tokens"))
    total = token_count(raw.get("total_tokens"))
    cached = token_count(raw.get("cache_read_input_tokens"))
    written = token_count(raw.get("cache_creation_input_tokens"))
    thinking = None
    uncached = input_count
    unclassified = None
    consistent = True
    if not anthropic:
        in_details = raw.get("prompt_tokens_details" if chat else "input_tokens_details") or {}
        out_details = raw.get("completion_tokens_details" if chat else "output_tokens_details") or {}
        cached = token_count(in_details.get("cached_tokens")) if isinstance(in_details, dict) else None
        if cached is None and chat:
            cached = token_count(raw.get("prompt_cache_hit_tokens"))
        thinking = token_count(out_details.get("reasoning_tokens")) if isinstance(out_details, dict) else None
        if cached is None:
            uncached, unclassified = None, input_count
        elif input_count is not None:
            consistent = cached <= input_count
            uncached = max(0, input_count - cached)
        if thinking is not None and output_count is not None and thinking > output_count:
            consistent = False

    usage = {
        "input_tokens": uncached, "cache_read_tokens": cached, "cache_write_tokens": written,
        "unclassified_input_tokens": unclassified, "output_tokens": output_count,
        "thinking_tokens": thinking,
    }
    if anthropic:
        known_input = sum(x or 0 for x in (input_count, cached, written))
    else:
        known_input = input_count if input_count is not None else (cached or 0)
    known = known_input + (output_count if output_count is not None else (thinking or 0))
    if total is not None and input_count is not None and output_count is not None:
        consistent = consistent and total == known
    status = "partial" if total is not None or any(v is not None for v in usage.values()) else "missing"
    if final and consistent and input_count is not None and output_count is not None:
        status = "complete"
    return {
        "usage": usage, "usage_status": status, "reported_usage": raw,
        "logical_tokens_observed": max(known, total or 0) if consistent else known,
    }


def merge_usage(raw: dict, update: Any) -> None:
    """Providers send cumulative snapshots. Preserve details across sparse deltas."""
    if isinstance(update, dict):
        for key, value in update.items():
            if isinstance(value, dict) and isinstance(raw.get(key), dict):
                raw[key].update(value)
            elif value is not None:
                raw[key] = value


def parse_sse_events(raw_bytes: bytes) -> dict[str, Any]:
    """Assemble Anthropic or OpenAI SSE response into a normalized summary dict."""
    text = raw_bytes.decode("utf-8", errors="replace")
    events: list[dict[str, Any]] = []
    current_event_name: str | None = None
    has_error = False
    data_lines: list[str] = []

    def flush() -> None:
        nonlocal current_event_name, data_lines, has_error
        if current_event_name in ("error", "response.failed"):
            has_error = True
        if not data_lines:
            current_event_name = None
            return
        payload_str = "\n".join(data_lines).strip()
        data_lines = []
        if payload_str == "[DONE]":
            current_event_name = None
            return
        try:
            payload = json.loads(payload_str)
        except json.JSONDecodeError:
            payload = {"raw": payload_str[:500]}
        if current_event_name and isinstance(payload, dict) and "event" not in payload:
            payload["_sse_event"] = current_event_name
        events.append(payload)
        current_event_name = None

    for line in text.splitlines():
        if line == "":
            flush()
        elif line.startswith("event:"):
            current_event_name = line[6:].strip()
        elif line.startswith("data:"):
            data_lines.append(line[5:].lstrip())
    flush()

    raw_usage: dict = {}
    protocol = "messages"
    final_usage = False
    tool_calls: list[dict[str, Any]] = []
    stop_reason: str | None = None
    model: str | None = None
    text_chars = 0
    thinking_chars = 0

    # Anthropic block accumulator
    active_blocks: dict[int, dict[str, Any]] = {}
    # OpenAI tool call accumulator
    oai_tools: dict[int, dict[str, Any]] = {}

    for ev in events:
        if not isinstance(ev, dict):
            continue
        ev_type = ev.get("type") or ev.get("_sse_event")
        if (ev_type in ("error", "response.failed") or ev.get("event") == "error"
                or ev.get("error") is not None):
            has_error = True

        # Anthropic Messages SSE format
        if ev_type == "message_start":
            msg = ev.get("message") or {}
            model = msg.get("model") or model
            merge_usage(raw_usage, msg.get("usage"))
        elif ev_type == "content_block_start":
            idx = int(ev.get("index") or 0)
            block = ev.get("content_block") or {}
            active_blocks[idx] = {
                "type": block.get("type"),
                "name": block.get("name"),
                "id": block.get("id"),
                "input_chunks": [],
            }
        elif ev_type == "content_block_delta":
            idx = int(ev.get("index") or 0)
            delta = ev.get("delta") or {}
            dtype = delta.get("type")
            if dtype == "text_delta":
                text_chars += len(delta.get("text") or "")
            elif dtype == "thinking_delta":
                thinking_chars += len(delta.get("thinking") or "")
            elif dtype == "input_json_delta" and idx in active_blocks:
                active_blocks[idx]["input_chunks"].append(delta.get("partial_json") or "")
        elif ev_type == "content_block_stop":
            idx = int(ev.get("index") or 0)
            blk = active_blocks.pop(idx, None)
            if blk and blk.get("type") == "tool_use":
                raw_args = "".join(blk["input_chunks"])
                try:
                    parsed_args = json.loads(raw_args) if raw_args else {}
                except json.JSONDecodeError:
                    parsed_args = {"_malformed_json": raw_args[:500]}
                tool_calls.append({"id": blk.get("id"), "name": blk.get("name"), "input": parsed_args})
        elif ev_type == "message_delta":
            delta = ev.get("delta") or {}
            if delta.get("stop_reason"):
                stop_reason = delta["stop_reason"]
            update = ev.get("usage")
            merge_usage(raw_usage, update)
            if isinstance(update, dict) and token_count(update.get("output_tokens")) is not None and stop_reason:
                final_usage = True

        # OpenAI Responses SSE format (used by Codex)
        if ev_type == "response.output_text.delta":
            text_chars += len(ev.get("delta") or "")
        elif ev_type == "response.reasoning_summary_text.delta":
            thinking_chars += len(ev.get("delta") or "")
        elif ev_type in ("response.created", "response.in_progress", "response.completed", "response.incomplete", "response.failed"):
            protocol = "responses"
            resp_obj = ev.get("response") or {}
            model = resp_obj.get("model") or model
            stop_reason = resp_obj.get("status") or stop_reason
            update = resp_obj.get("usage")
            merge_usage(raw_usage, update)
            if ev_type in ("response.completed", "response.incomplete", "response.failed"):
                final_usage = isinstance(update, dict) and token_count(update.get("output_tokens")) is not None
            else:
                continue
            for item in resp_obj.get("output") or []:
                if isinstance(item, dict) and item.get("type") in ("function_call", "custom_tool_call"):
                    raw_args = item.get("arguments") or ""
                    try:
                        parsed_args = json.loads(raw_args) if isinstance(raw_args, str) and raw_args else {}
                    except json.JSONDecodeError:
                        parsed_args = {"_malformed_json": str(raw_args)[:500]}
                    tool_calls.append({"id": item.get("call_id") or item.get("id"), "name": item.get("name"), "input": parsed_args})

        # OpenAI Chat Completions SSE format
        if "choices" in ev:
            model = ev.get("model") or model
            for choice in ev.get("choices") or []:
                if choice.get("finish_reason"):
                    stop_reason = choice["finish_reason"]
                delta = choice.get("delta") or {}
                if delta.get("content"):
                    text_chars += len(delta["content"])
                if delta.get("reasoning_content"):
                    thinking_chars += len(delta["reasoning_content"])
                for tc in delta.get("tool_calls") or []:
                    idx = int(tc.get("index") or 0)
                    entry = oai_tools.setdefault(idx, {"id": None, "name": "", "args": []})
                    if tc.get("id"):
                        entry["id"] = tc["id"]
                    fn = tc.get("function") or {}
                    if fn.get("name"):
                        entry["name"] += fn["name"]
                    if fn.get("arguments"):
                        entry["args"].append(fn["arguments"])
        if "choices" in ev and isinstance(ev.get("usage"), dict):
            protocol = "chat"
            merge_usage(raw_usage, ev["usage"])
            # Chat Completions delivers final usage in a trailing empty-choices chunk.
            final_usage = bool(stop_reason) or ev["choices"] == []

    for idx in sorted(oai_tools):
        entry = oai_tools[idx]
        raw_args = "".join(entry["args"])
        try:
            parsed_args = json.loads(raw_args) if raw_args else {}
        except json.JSONDecodeError:
            parsed_args = {"_malformed_json": raw_args[:500]}
        tool_calls.append({"id": entry["id"], "name": entry["name"], "input": parsed_args})

    return {
        "model": model,
        "stop_reason": stop_reason,
        **usage_summary(raw_usage, protocol, final_usage),
        "tool_calls": tool_calls,
        "text_chars": text_chars,
        "thinking_chars": thinking_chars,
        "sse_event_count": len(events),
        **({"error": True} if has_error else {}),
    }


def parse_json_response(raw_bytes: bytes) -> dict[str, Any]:
    try:
        data = json.loads(raw_bytes.decode("utf-8", errors="replace"))
    except json.JSONDecodeError:
        return {"raw_preview": raw_bytes[:500].decode("utf-8", errors="replace"), **usage_summary({}, "", False)}
    if not isinstance(data, dict):
        return {"raw_type": type(data).__name__, **usage_summary({}, "", False)}

    raw_usage = data.get("usage")
    raw_usage = raw_usage if isinstance(raw_usage, dict) else {}
    if "choices" in data or "prompt_tokens" in raw_usage:
        protocol = "chat"
    elif (data.get("object") == "response" or "output" in data
          or "input_tokens_details" in raw_usage or "output_tokens_details" in raw_usage):
        protocol = "responses"
    else:
        protocol = "messages"

    tool_calls: list[dict[str, Any]] = []
    text_chars = 0
    thinking_chars = 0
    stop_reason = data.get("stop_reason")
    for blk in data.get("content") or []:
        if not isinstance(blk, dict):
            continue
        btype = blk.get("type")
        if btype == "tool_use":
            tool_calls.append({"id": blk.get("id"), "name": blk.get("name"), "input": blk.get("input")})
        elif btype == "text":
            text_chars += len(blk.get("text") or "")
        elif btype == "thinking":
            thinking_chars += len(blk.get("thinking") or "")

    for choice in data.get("choices") or []:
        if not isinstance(choice, dict):
            continue
        stop_reason = choice.get("finish_reason") or stop_reason
        msg = choice.get("message") or {}
        if msg.get("content"):
            text_chars += len(msg["content"])
        if msg.get("reasoning_content"):
            thinking_chars += len(msg["reasoning_content"])
        for tc in msg.get("tool_calls") or []:
            fn = tc.get("function") or {}
            raw_args = fn.get("arguments") or ""
            try:
                parsed = json.loads(raw_args) if isinstance(raw_args, str) and raw_args else {}
            except json.JSONDecodeError:
                parsed = {"_malformed_json": str(raw_args)[:500]}
            tool_calls.append({"id": tc.get("id"), "name": fn.get("name"), "input": parsed})

    return {
        "model": data.get("model"),
        "stop_reason": stop_reason,
        **usage_summary(raw_usage, protocol, data.get("status") not in ("in_progress", "queued")),
        "tool_calls": tool_calls,
        "text_chars": text_chars,
        "thinking_chars": thinking_chars,
        "error": data.get("error"),
    }


_TEXT_BLOCK_TYPES = ("text", "input_text", "output_text")


def _without_cache_control(obj: Any) -> Any:
    """Drop provider cache_control metadata from an object's own level only.

    Only provider-defined metadata positions (content blocks, message/system
    objects, tool entries) carry `cache_control`. Arbitrary nested payloads such
    as tool arguments, tool results and tool schemas may legitimately contain a
    data field with the same name and must stay intact.
    """
    if isinstance(obj, dict):
        return {k: v for k, v in obj.items() if k != "cache_control"}
    return obj


def _normalize_content_value(value: Any) -> Any:
    """Normalize a message/system content value without collapsing non-text arrays.

    Only a content array holding a single plain text block is equivalent to the
    bare string. Arrays of tool_result, tool_use or multiple blocks stay arrays.
    Only block-level `cache_control` metadata is stripped; nested data stays as-is.
    """
    if isinstance(value, list):
        blocks = [_without_cache_control(b) for b in value]
        if (
            len(blocks) == 1
            and isinstance(blocks[0], dict)
            and blocks[0].get("type") in _TEXT_BLOCK_TYPES
            and isinstance(blocks[0].get("text"), str)
            and set(blocks[0].keys()) <= {"type", "text"}
        ):
            return blocks[0]["text"]
        return blocks
    return _without_cache_control(value)


def _normalize_message(msg: Any) -> Any:
    if not isinstance(msg, dict):
        return msg
    norm = _without_cache_control(msg)
    if "content" in norm:
        norm["content"] = _normalize_content_value(norm["content"])
    return norm


def _normalize_system_value(value: Any) -> Any:
    """Normalize a system payload or a leading system message dict."""
    if isinstance(value, dict) and "content" in value:
        return _normalize_message(value)
    return _normalize_content_value(value)


def _normalize_tools(tools: Any) -> Any:
    """Strip cache_control metadata attached to tool definitions only.

    Tool descriptions and schemas (`input_schema` / `parameters` / `function.parameters`)
    are prompt data and stay untouched even when they define a property named
    `cache_control`.
    """
    if not isinstance(tools, list):
        return tools
    normalized = []
    for tool in tools:
        if isinstance(tool, dict):
            entry = _without_cache_control(tool)
            fn = entry.get("function")
            if isinstance(fn, dict):
                entry = {**entry, "function": _without_cache_control(fn)}
            normalized.append(entry)
        else:
            normalized.append(tool)
    return normalized


def extract_prefix_parts(req: dict[str, Any]) -> tuple[str, str, list[str]]:
    """Extract normalized (system_hash, tools_hash, [message_hashes]) for KV-cache diffing.

    Normalization ignores cache_control breakpoint placement and single text-block
    arrays vs strings, without touching tool arguments or schema properties.
    Responses API requests (`instructions` / `input`) fold `instructions` into the
    system hash and keep every `input` item (including `developer` / `system`
    roles) in its original order as the message sequence. OpenAI chat leading
    `system` messages keep their existing handling.
    """
    system_val = req.get("system")
    tools_val = _normalize_tools(req.get("tools") or [])
    if "input" in req or "instructions" in req:
        raw_items = req.get("input")
        if isinstance(raw_items, list):
            items: list[Any] = list(raw_items)
        elif raw_items is not None:
            items = [{"role": "user", "content": raw_items}]
        else:
            items = []
        extra_messages = req.get("messages")
        if not items and isinstance(extra_messages, list):
            items = list(extra_messages)

        system_payload: dict[str, Any] = {
            "instructions": _normalize_content_value(req.get("instructions")),
        }
        if req.get("instructions") is None and system_val is not None:
            system_payload["system"] = _normalize_system_value(system_val)
        # Keep all input items in their original positions: splitting developer /
        # system items into a separate sequence would hide reordering and turn a
        # trailing developer append into a false system break.
        return (
            sha256_obj(system_payload),
            sha256_obj(tools_val),
            [sha256_obj(_normalize_message(item)) for item in items],
        )

    messages = req.get("messages") or []
    # OpenAI embeds system messages at the front of messages
    if system_val is None and messages and isinstance(messages[0], dict) and messages[0].get("role") in ("system", "developer"):
        system_val = messages[0]
        msg_list = messages[1:]
    else:
        msg_list = messages
    return (
        sha256_obj(_normalize_system_value(system_val)),
        sha256_obj(tools_val),
        [sha256_obj(_normalize_message(m)) for m in msg_list],
    )


def _extract_prefix_parts_legacy(req: dict[str, Any]) -> tuple[str, str, list[str]]:
    """Previous unnormalized rule, kept only for offline recompute baselines."""
    system_val = req.get("system")
    tools_val = req.get("tools") or []
    messages = req.get("messages") or []
    if system_val is None and messages and isinstance(messages[0], dict) and messages[0].get("role") == "system":
        system_val = messages[0]
        msg_list = messages[1:]
    else:
        msg_list = messages
    return sha256_obj(system_val), sha256_obj(tools_val), [sha256_obj(m) for m in msg_list]


def _compare_prefix(
    prev_prefix: tuple[str, str, list[str]],
    cur_prefix: tuple[str, str, list[str]],
) -> tuple[str, dict[str, Any] | None]:
    """Compare adjacent prefix tuples; return (prefix_status, kv_break_entry_or_None)."""
    p_sys, p_tools, p_msgs = prev_prefix
    c_sys, c_tools, c_msgs = cur_prefix
    if c_sys != p_sys:
        return "system_changed", {
            "where": "system", "prev_msgs": len(p_msgs), "cur_msgs": len(c_msgs),
        }
    if c_tools != p_tools:
        return "tools_changed", {
            "where": "tools", "prev_msgs": len(p_msgs), "cur_msgs": len(c_msgs),
        }
    common = min(len(p_msgs), len(c_msgs))
    first_diff = None
    for i in range(common):
        if p_msgs[i] != c_msgs[i]:
            first_diff = i
            break
    if len(c_msgs) < len(p_msgs):
        return "history_compacted_or_truncated", {
            "where": "messages_shrunk",
            "first_diff_index": first_diff if first_diff is not None else len(c_msgs),
            "prev_msgs": len(p_msgs),
            "cur_msgs": len(c_msgs),
        }
    if first_diff is not None:
        return f"message_mutated_at_{first_diff}", {
            "where": f"messages[{first_diff}]",
            "first_diff_index": first_diff,
            "prev_msgs": len(p_msgs),
            "cur_msgs": len(c_msgs),
        }
    return "prefix_preserved", None


def _is_c3_bust_break(entry: dict[str, Any]) -> bool:
    """Match triage_engine's C3_KV_CACHE_BUST filter on kv_breaks entries."""
    where = str(entry.get("where", ""))
    return where in ("system", "tools") or where.startswith("messages[")


def _trial_turn_ids(trial_dir: Path) -> list[str]:
    """Turn ids captured in a trial dir, covering meta, JSON and raw request files."""
    return sorted({
        path.name.split(".")[0]
        for pattern in ("turn-*.meta.json", "turn-*.req.json", "turn-*.req.raw")
        for path in trial_dir.glob(pattern)
    })


def analyze_trial_dir(
    trial_dir: Path,
    must_not: list[str] | None = None,
    forbidden_canaries: list[str] | None = None,
    required_canaries: list[str] | None = None,
) -> dict[str, Any]:
    """Run deterministic wire-level diagnostics across all captured turns in a trial."""
    must_not = must_not or []
    forbidden_canaries = forbidden_canaries or []
    required_canaries = required_canaries or []

    # A killed proxy can leave a request with no final meta. Include it in coverage.
    turn_ids = _trial_turn_ids(trial_dir)
    turns: list[dict[str, Any]] = []
    prev_prefix: tuple[str, str, list[str]] | None = None

    kv_breaks: list[dict[str, Any]] = []
    constraint_drops: list[dict[str, Any]] = []
    canary_leaks: list[dict[str, Any]] = []
    canary_omissions: list[dict[str, Any]] = []
    tool_call_counts: dict[str, int] = {}
    malformed_tool_calls = 0
    repeated_tool_loops: list[dict[str, Any]] = []
    recent_call_sigs: list[tuple[int, str]] = []
    http_errors: list[dict[str, Any]] = []
    thinking_explosions: list[int] = []

    totals = {
        "turns": 0,
        "input_tokens": 0,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "output_tokens": 0,
        "thinking_tokens": 0,
        "total_latency_ms": 0,
    }

    usage_counts = {status: 0 for status in ("complete", "partial", "missing", "legacy_unverified")}
    totals["unclassified_input_tokens"] = 0
    totals["logical_tokens_observed"] = 0

    for turn_id in turn_ids:
        meta_path = trial_dir / f"{turn_id}.meta.json"
        turn_num = int(turn_id.split("-")[1])
        meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
        req_path = trial_dir / f"{turn_id}.req.json"
        resp_summary = meta.get("response_summary") or {}
        req_obj: dict[str, Any] = {}
        req_text = ""
        if req_path.is_file():
            req_text = req_path.read_text(encoding="utf-8", errors="replace")
            try:
                parsed = json.loads(req_text)
                if isinstance(parsed, dict):
                    req_obj = parsed
            except json.JSONDecodeError:
                pass

        totals["turns"] += 1
        totals["total_latency_ms"] += int(meta.get("duration_ms") or 0)
        status_code = int(meta.get("status_code") or 0)
        if status_code >= 400 or status_code == 0:
            http_errors.append(
                {"turn": turn_num, "status_code": status_code, "error": meta.get("error")}
            )

        usage = resp_summary.get("usage") or {}
        for k in ("input_tokens", "cache_read_tokens", "cache_write_tokens", "unclassified_input_tokens", "output_tokens", "thinking_tokens"):
            totals[k] += int(usage.get(k) or 0)
        usage_status = resp_summary.get("usage_status", "legacy_unverified" if usage else "missing")
        usage_counts[usage_status] += 1
        logical = resp_summary.get("logical_tokens_observed")
        if logical is None:  # Historical recordings did not distinguish missing counters from zero.
            logical = sum(int(usage.get(k) or 0) for k in ("input_tokens", "cache_read_tokens", "cache_write_tokens", "output_tokens"))
        totals["logical_tokens_observed"] += logical

        # 1. KV-cache prefix stability check
        cur_prefix = extract_prefix_parts(req_obj) if req_obj else None
        prefix_status = "initial"
        if prev_prefix is not None and cur_prefix is not None:
            prefix_status, brk = _compare_prefix(prev_prefix, cur_prefix)
            if brk is not None:
                kv_breaks.append({"turn": turn_num, **brk})
        prev_prefix = cur_prefix

        # 2. Hard constraint survival probe
        for rule in must_not:
            if rule and rule not in req_text:
                constraint_drops.append({"turn": turn_num, "constraint": rule})

        # 3. Canary leakage & omission probe
        for canary in forbidden_canaries:
            if canary and canary in req_text:
                canary_leaks.append({"turn": turn_num, "canary": canary})
        for canary in required_canaries:
            if canary and canary not in req_text:
                canary_omissions.append({"turn": turn_num, "canary": canary})

        # 4. Thinking explosion probe
        t_chars = int(resp_summary.get("thinking_chars") or 0)
        v_chars = int(resp_summary.get("text_chars") or 0)
        t_toks = int(usage.get("thinking_tokens") or 0)
        o_toks = int(usage.get("output_tokens") or 0)
        if (t_chars > 12000 and v_chars < 200 and not resp_summary.get("tool_calls")) or (
            o_toks > 4000 and t_toks > 0.85 * o_toks and not resp_summary.get("tool_calls")
        ):
            thinking_explosions.append(turn_num)

        # 5. Tool call pathology & online MAST loop probe
        turn_calls = resp_summary.get("tool_calls") or []
        for tc in turn_calls:
            name = str(tc.get("name") or "unknown")
            tool_call_counts[name] = tool_call_counts.get(name, 0) + 1
            inp = tc.get("input")
            if isinstance(inp, dict) and "_malformed_json" in inp:
                malformed_tool_calls += 1
            sig = f"{name}:{sha256_obj(inp)[:16]}"
            recent_call_sigs.append((turn_num, sig))
            window = [s for _, s in recent_call_sigs[-6:]]
            if window.count(sig) >= 3:
                repeated_tool_loops.append({"turn": turn_num, "tool": name, "signature": sig})

        turns.append(
            {
                "turn": turn_num,
                "status_code": status_code,
                "duration_ms": meta.get("duration_ms"),
                "ttft_ms": meta.get("ttft_ms"),
                "prefix_status": prefix_status,
                "usage": usage,
                "usage_status": usage_status,
                "tool_calls": [tc.get("name") for tc in turn_calls],
                "stop_reason": resp_summary.get("stop_reason"),
            }
        )

    totals["logical_tokens"] = (
        totals["logical_tokens_observed"] if totals["turns"] and usage_counts["complete"] == totals["turns"]
        else None
    )
    total_prompt = totals["input_tokens"] + totals["cache_read_tokens"] + totals["cache_write_tokens"]
    cache_hit_ratio = (totals["cache_read_tokens"] / total_prompt) if total_prompt > 0 and not totals["unclassified_input_tokens"] else None

    summary = {
        "trial_dir": str(trial_dir),
        "totals": totals,
        "usage_coverage": {
            **usage_counts, "requests": totals["turns"],
            "complete_fraction": usage_counts["complete"] / totals["turns"] if totals["turns"] else None,
        },
        "cache_hit_ratio": cache_hit_ratio,
        "kv_breaks": kv_breaks,
        "constraint_drops": constraint_drops,
        "canary_leaks": canary_leaks,
        "canary_omissions": canary_omissions,
        "tool_call_counts": tool_call_counts,
        "malformed_tool_calls": malformed_tool_calls,
        "repeated_tool_loops": repeated_tool_loops,
        "thinking_explosions": thinking_explosions,
        "http_errors": http_errors,
        "turns": turns,
    }
    (trial_dir / "wiretap_summary.json").write_text(
        json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    return summary


def recompute_prefix_for_trial(
    trial_dir: Path,
    output: Path | None = None,
) -> dict[str, Any]:
    """Recompute KV prefix breaks from recorded turn requests without touching original files.

    Reads (and, when present, summarizes alongside) any existing `wiretap_summary.json`,
    computes the previous unnormalized baseline and the current normalized rule over the
    same turn set as `analyze_trial_dir` (meta-only, `.req.raw` and malformed turns are
    visited and reset the previous-prefix state instead of being skipped), and reports
    false positives cleared, newly detected breaks, and which downstream metrics
    (kv_break_count, turns[].prefix_status, C3_KV_CACHE_BUST) change. Writes the report
    to `output` (default `<trial_dir>/prefix-recompute.json`).
    """
    trial_dir = Path(trial_dir)
    summary_path = trial_dir / "wiretap_summary.json"
    recorded_summary = (
        json.loads(summary_path.read_text(encoding="utf-8")) if summary_path.is_file() else None
    )

    turn_paths: dict[int, Path] = {}
    for turn_id in _trial_turn_ids(trial_dir):
        parts = turn_id.split("-")
        if len(parts) < 2 or not parts[1].isdigit():
            continue
        turn_paths[int(parts[1])] = trial_dir / f"{turn_id}.req.json"

    prev_legacy: tuple[str, str, list[str]] | None = None
    prev_norm: tuple[str, str, list[str]] | None = None
    legacy_breaks: list[dict[str, Any]] = []
    new_breaks: list[dict[str, Any]] = []
    turn_diffs: list[dict[str, Any]] = []
    per_turn: list[dict[str, Any]] = []

    for turn_num in sorted(turn_paths):
        req_path = turn_paths[turn_num]
        req_obj: dict[str, Any] = {}
        if req_path.is_file():
            try:
                parsed = json.loads(req_path.read_text(encoding="utf-8", errors="replace"))
            except json.JSONDecodeError:
                parsed = None
            if isinstance(parsed, dict):
                req_obj = parsed
        # Match analyze_trial_dir: a missing/malformed turn has no prefix and resets
        # previous-prefix state so the next valid turn is not compared across it.
        cur_legacy = _extract_prefix_parts_legacy(req_obj) if req_obj else None
        cur_norm = extract_prefix_parts(req_obj) if req_obj else None

        old_status = "initial"
        if prev_legacy is not None and cur_legacy is not None:
            old_status, brk = _compare_prefix(prev_legacy, cur_legacy)
            if brk is not None:
                legacy_breaks.append({"turn": turn_num, **brk})
        new_status = "initial"
        if prev_norm is not None and cur_norm is not None:
            new_status, brk = _compare_prefix(prev_norm, cur_norm)
            if brk is not None:
                new_breaks.append({"turn": turn_num, **brk})

        if prev_legacy is not None and prev_norm is not None and (
            old_status != new_status
        ):
            turn_diffs.append({
                "turn": turn_num,
                "legacy_prefix_status": old_status,
                "new_prefix_status": new_status,
            })
        per_turn.append({"turn": turn_num, "prefix_status": new_status, "legacy_prefix_status": old_status})
        prev_legacy = cur_legacy
        prev_norm = cur_norm

    legacy_by_turn: dict[int, list[dict[str, Any]]] = {}
    for b in legacy_breaks:
        legacy_by_turn.setdefault(b["turn"], []).append(b)
    new_by_turn: dict[int, list[dict[str, Any]]] = {}
    for b in new_breaks:
        new_by_turn.setdefault(b["turn"], []).append(b)

    compared_turns = sorted(set(legacy_by_turn) | set(new_by_turn))
    false_positive_turns: list[int] = []
    newly_detected_turns: list[int] = []
    still_broken_turns: list[int] = []
    for t in compared_turns:
        old_here, new_here = legacy_by_turn.get(t, []), new_by_turn.get(t, [])
        if old_here and not new_here:
            false_positive_turns.append(t)
        elif new_here and not old_here:
            newly_detected_turns.append(t)
        elif old_here and new_here:
            still_broken_turns.append(t)

    old_c3_turns = sorted({b["turn"] for b in legacy_breaks if _is_c3_bust_break(b)})
    new_c3_turns = sorted({b["turn"] for b in new_breaks if _is_c3_bust_break(b)})
    changed_status_turns = [d["turn"] for d in turn_diffs]

    # Which metrics would change if derived from the recomputed break list.
    metrics_changed = {
        "kv_break_count": {"before": len(legacy_breaks), "after": len(new_breaks), "changed": len(legacy_breaks) != len(new_breaks)},
        "kv_break_turns": {
            "before": [b["turn"] for b in legacy_breaks],
            "after": [b["turn"] for b in new_breaks],
            "changed": [b["turn"] for b in legacy_breaks] != [b["turn"] for b in new_breaks],
        },
        "c3_kv_cache_bust": {
            "before": bool(old_c3_turns),
            "after": bool(new_c3_turns),
            "changed": bool(old_c3_turns) != bool(new_c3_turns),
        },
        "turns_prefix_status": {
            "changed_turns": changed_status_turns,
            "changed": bool(changed_status_turns),
        },
    }

    report = {
        "trial_dir": str(trial_dir),
        "source_wiretap_summary_present": recorded_summary is not None,
        "recorded_wiretap_summary_kv_break_count": (
            len(recorded_summary.get("kv_breaks") or []) if recorded_summary is not None else None
        ),
        "turns_examined": len(per_turn),
        "legacy_kv_break_count": len(legacy_breaks),
        "new_kv_break_count": len(new_breaks),
        "legacy_kv_breaks": legacy_breaks,
        "new_kv_breaks": new_breaks,
        "false_positive_turns": false_positive_turns,
        "false_positive_turn_count": len(false_positive_turns),
        "newly_detected_turns": newly_detected_turns,
        "newly_detected_turn_count": len(newly_detected_turns),
        "unchanged_break_turns": still_broken_turns,
        "metrics_changed": metrics_changed,
        "turns": per_turn,
    }
    out_path = Path(output) if output is not None else trial_dir / "prefix-recompute.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    _atomic_write_text(out_path, json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    return report


def _atomic_write_text(path: Path, text: str) -> None:
    tmp = path.with_name(f".{path.name}.{threading.get_ident()}.tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)


class TrialRecorder:
    def __init__(self, out_dir: Path) -> None:
        self.out_dir = out_dir
        self.out_dir.mkdir(parents=True, exist_ok=True)
        self._lock = threading.Lock()
        self._cond = threading.Condition(self._lock)
        self._counters: dict[str, int] = {}
        self._inflight = 0

    def begin_request(self) -> None:
        with self._cond:
            self._inflight += 1

    def end_request(self) -> None:
        with self._cond:
            self._inflight = max(0, self._inflight - 1)
            if self._inflight == 0:
                self._cond.notify_all()

    def wait_drained(self, timeout_sec: float = 10.0) -> bool:
        deadline = time.monotonic() + timeout_sec
        with self._cond:
            while self._inflight > 0:
                rem = deadline - time.monotonic()
                if rem <= 0:
                    return False
                self._cond.wait(timeout=rem)
            return True

    def next_turn(self, trial_id: str) -> tuple[Path, int]:
        safe_id = re.sub(r"[^A-Za-z0-9._-]", "_", trial_id or "default")
        if safe_id in (".", ".."):
            raise ValueError("invalid trial directory")
        with self._lock:
            tdir = self.out_dir / safe_id
            tdir.mkdir(parents=True, exist_ok=True)
            if safe_id not in self._counters:
                existing = (re.match(r"^\.?turn-(\d+)\.", path.name) for path in tdir.iterdir())
                self._counters[safe_id] = max((int(m[1]) for m in existing if m), default=0)
            n = self._counters[safe_id] + 1
            while True:
                try:
                    # Preserve sequence ownership across restarts and overlapping recorders.
                    (tdir / f".turn-{n:04d}.reserved").touch(mode=0o600, exist_ok=False)
                    break
                except FileExistsError:
                    n += 1
            self._counters[safe_id] = n
            return tdir, n


_HEADER_VALUE_ERROR_RE = re.compile(
    r"(Invalid header value\s+)(?:b)?(?:'(?:[^'\\]|\\.)*'|\"(?:[^\"\\]|\\.)*\")"
)


def _is_valid_header_value(value: Any) -> bool:
    """Return True for a non-empty, single-line, latin-1 HTTP header field value."""
    if not isinstance(value, str) or not value:
        return False
    return all(
        ch == "\t" or 0x20 <= ord(ch) <= 0x7E or 0x80 <= ord(ch) <= 0xFF
        for ch in value
    )


def _sanitize_transport_error(exc: BaseException, sensitive_values: tuple[str, ...] = ()) -> str:
    """Format a transport exception without echoing credentials or header values."""
    message = f"{type(exc).__name__}: {exc}"
    variants: set[str] = set()
    for value in sensitive_values:
        if not value:
            continue
        variants.add(value)
        quoted = repr(value)
        variants.add(quoted)
        variants.add(quoted[1:-1])
        raw_repr = repr(value.encode("latin-1", "backslashreplace"))
        variants.add(raw_repr)
        variants.add(raw_repr[1:])
        variants.add(raw_repr[2:-1])
    for variant in sorted((v for v in variants if v), key=len, reverse=True):
        message = message.replace(variant, "<REDACTED>")
    # http.client embeds the offending header value as a repr literal.
    return _HEADER_VALUE_ERROR_RE.sub(r"\1<REDACTED>", message)


def _apply_auth_injection(
    out_headers: dict[str, str],
    secret_value: str,
    header_name: str = "Authorization",
    auth_scheme: str = "Bearer",
) -> None:
    """Replace placeholder/client credentials with the host-held secret for upstream only.

    Only touches `out_headers` (never request bodies or recorded meta headers, which
    come from `self.headers` and are already redacted for sensitive keys). Raises
    ValueError without echoing the credential when the value cannot be sent as a
    legal HTTP header.
    """
    canonical = "x-api-key" if header_name.lower() == "x-api-key" else "Authorization"
    other = "x-api-key" if canonical.lower() == "authorization" else "Authorization"
    value = f"{auth_scheme} {secret_value}".strip() if canonical == "Authorization" else secret_value
    if not _is_valid_header_value(secret_value) or not _is_valid_header_value(value):
        raise ValueError("injected auth header contains invalid characters")
    for k in [k for k in out_headers if k.lower() in (canonical.lower(), other.lower())]:
        del out_headers[k]
    out_headers[canonical] = value


def make_handler(
    upstream_url: str,
    recorder: TrialRecorder,
    inject_auth_env: str | None = None,
    inject_auth_header: str = "Authorization",
    auth_scheme: str = "Bearer",
    inject_auth_value: str | None = None,
) -> type[BaseHTTPRequestHandler]:
    parsed_upstream = urllib.parse.urlparse(upstream_url)
    upstream_scheme = parsed_upstream.scheme or "http"
    upstream_host = parsed_upstream.hostname or "127.0.0.1"
    upstream_port = parsed_upstream.port or (443 if upstream_scheme == "https" else 80)
    upstream_base_path = parsed_upstream.path.rstrip("/")
    auth_header = inject_auth_header or "Authorization"

    def resolve_injected_secret() -> str | None:
        if inject_auth_env:
            return os.environ.get(inject_auth_env) or None
        return inject_auth_value or None

    class WiretapHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt: str, *args: Any) -> None:
            sys.stderr.write(f"[wiretap] {self.address_string()} - {fmt % args}\n")

        def _send_config_error(self, message: str) -> None:
            err = json.dumps({
                "error": {"type": "wiretap_config_error", "message": message}
            }).encode("utf-8")
            self.send_response(500)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(err)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(err)
            self.close_connection = True

        def _handle(self) -> None:
            started = time.monotonic()
            raw_path = self.path
            trial_id = self.headers.get("X-Kiana-Trial-Id") or "default"
            forward_path = raw_path
            match = TRIAL_PREFIX_RE.match(raw_path)
            if match:
                trial_id = urllib.parse.unquote(match.group(1))
                forward_path = match.group(2)

            if forward_path == "/_wiretap/health":
                body = json.dumps({"ok": True, "upstream": upstream_url, "pid": os.getpid()}).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return

            if forward_path == "/_wiretap/flush":
                drained = recorder.wait_drained(timeout_sec=10.0)
                body = json.dumps({"ok": drained}).encode("utf-8")
                self.send_response(200 if drained else 504)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return

            recorder.begin_request()
            try:
                self._proxy_request(started, trial_id, forward_path)
            finally:
                recorder.end_request()

        def _proxy_request(self, started: float, trial_id: str, forward_path: str) -> None:
            content_length = int(self.headers.get("Content-Length") or 0)
            req_body = self.rfile.read(content_length) if content_length > 0 else b""

            trial_dir, turn_num = recorder.next_turn(trial_id)
            turn_prefix = f"turn-{turn_num:04d}"

            # Save raw request JSON if JSON payload
            is_model_call = any(
                seg in forward_path for seg in ("/messages", "/chat/completions", "/responses")
            )
            if is_model_call and req_body:
                try:
                    req_json = json.loads(req_body.decode("utf-8", errors="replace"))
                    _atomic_write_text(
                        trial_dir / f"{turn_prefix}.req.json",
                        json.dumps(req_json, ensure_ascii=False),
                    )
                except json.JSONDecodeError:
                    (trial_dir / f"{turn_prefix}.req.raw").write_bytes(req_body)

            out_headers = {}
            for k, v in self.headers.items():
                lk = k.lower()
                if lk in ("host", "connection", "proxy-connection", "x-kiana-trial-id", "accept-encoding"):
                    continue
                out_headers[k] = v
            out_headers["Host"] = f"{upstream_host}:{upstream_port}"
            out_headers["Accept-Encoding"] = "identity"

            injected_secret: str | None = None
            if inject_auth_env or inject_auth_value:
                secret = resolve_injected_secret()
                if not secret:
                    self._send_config_error("upstream auth env is not set on host")
                    return
                try:
                    _apply_auth_injection(out_headers, secret, auth_header, auth_scheme)
                except ValueError:
                    self._send_config_error("upstream auth credential contains invalid header characters")
                    return
                injected_secret = secret

            sensitive_values = tuple(
                value for key, value in out_headers.items()
                if key.lower() in SENSITIVE_HEADER_KEYS and value
            ) + ((injected_secret,) if injected_secret else ())

            conn: http.client.HTTPConnection | None = None
            status_code = 0
            resp_headers: list[tuple[str, str]] = []
            resp_chunks: list[bytes] = []
            ttft_ms: int | None = None
            error_msg: str | None = None

            try:
                if upstream_scheme == "https":
                    conn = http.client.HTTPSConnection(upstream_host, upstream_port, timeout=600)
                else:
                    conn = http.client.HTTPConnection(upstream_host, upstream_port, timeout=600)
                full_target = f"{upstream_base_path}{forward_path}"
                conn.request(self.command, full_target, body=req_body, headers=out_headers)
                upstream_resp = conn.getresponse()
                status_code = upstream_resp.status
                resp_headers = list(upstream_resp.getheaders())

                self.send_response(status_code)
                is_chunked = False
                for hk, hv in resp_headers:
                    lhk = hk.lower()
                    if lhk in ("transfer-encoding", "connection", "keep-alive"):
                        if lhk == "transfer-encoding" and "chunked" in hv.lower():
                            is_chunked = True
                        continue
                    self.send_header(hk, hv)
                if is_chunked:
                    self.send_header("Transfer-Encoding", "chunked")
                self.send_header("Connection", "close")
                self.end_headers()

                while True:
                    try:
                        chunk = upstream_resp.read1(4096)
                    except http.client.IncompleteRead as exc:
                        resp_chunks.append(exc.partial)
                        raise
                    if not chunk:
                        if upstream_resp.length:
                            raise http.client.IncompleteRead(b"", upstream_resp.length)
                        break
                    if ttft_ms is None:
                        ttft_ms = int((time.monotonic() - started) * 1000)
                    resp_chunks.append(chunk)
                    if is_chunked:
                        self.wfile.write(f"{len(chunk):x}\r\n".encode("ascii"))
                        self.wfile.write(chunk)
                        self.wfile.write(b"\r\n")
                    else:
                        self.wfile.write(chunk)
                    self.wfile.flush()
                if is_chunked:
                    self.wfile.write(b"0\r\n\r\n")
                    self.wfile.flush()
            except Exception as exc:
                error_msg = _sanitize_transport_error(exc, sensitive_values)
                if status_code == 0:
                    err_body = json.dumps({"error": {"type": "wiretap_proxy_error", "message": error_msg}}).encode(
                        "utf-8"
                    )
                    try:
                        self.send_response(502)
                        self.send_header("Content-Type", "application/json")
                        self.send_header("Content-Length", str(len(err_body)))
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(err_body)
                    except OSError:
                        pass
            finally:
                if conn is not None:
                    conn.close()
                self.close_connection = True

            duration_ms = int((time.monotonic() - started) * 1000)
            resp_bytes = b"".join(resp_chunks)
            content_type = ""
            for hk, hv in resp_headers:
                if hk.lower() == "content-type":
                    content_type = hv.lower()
                    break

            response_summary: dict[str, Any] = {}
            if is_model_call:
                if "text/event-stream" in content_type or resp_bytes.lstrip().startswith((b"event:", b"data:")):
                    response_summary = parse_sse_events(resp_bytes)
                else:
                    response_summary = parse_json_response(resp_bytes)
                _atomic_write_text(
                    trial_dir / f"{turn_prefix}.resp.summary.json",
                    json.dumps(response_summary, indent=2, ensure_ascii=False) + "\n",
                )
                meta = {
                    "turn": turn_num,
                    "trial_id": trial_id,
                    "method": self.command,
                    "path": forward_path,
                    "status_code": status_code,
                    "duration_ms": duration_ms,
                    "ttft_ms": ttft_ms,
                    "request_bytes": len(req_body),
                    "response_bytes": len(resp_bytes),
                    "request_headers": redact_headers(list(self.headers.items())),
                    "response_headers": redact_headers(resp_headers),
                    "response_summary": response_summary,
                    "error": error_msg,
                    "timestamp_unix": time.time(),
                }
                _atomic_write_text(
                    trial_dir / f"{turn_prefix}.meta.json",
                    json.dumps(meta, indent=2, ensure_ascii=False) + "\n",
                )

        do_GET = _handle
        do_POST = _handle
        do_PUT = _handle
        do_DELETE = _handle
        do_PATCH = _handle
        do_OPTIONS = _handle

    return WiretapHandler


def main() -> int:
    parser = argparse.ArgumentParser(description="Kiana eval transparent HTTP wiretap proxy")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_serve = sub.add_parser("serve", help="Run transparent reverse proxy")
    p_serve.add_argument("--bind", default="172.17.0.1:3426", help="host:port to listen on")
    p_serve.add_argument("--upstream", default="http://127.0.0.1:3425", help="upstream gateway URL")
    p_serve.add_argument("--out-dir", required=True, help="directory to store captured trial logs")
    p_serve.add_argument(
        "--inject-auth-env",
        default=None,
        help="name of a host environment variable holding the real upstream key; "
             "containers only send a placeholder token",
    )
    p_serve.add_argument(
        "--inject-auth-header",
        default="Authorization",
        choices=["Authorization", "x-api-key"],
        help="header that carries the injected upstream credential",
    )
    p_serve.add_argument(
        "--inject-auth-scheme",
        default="Bearer",
        help="auth scheme prefix for Authorization header (empty string for raw token)",
    )

    p_analyze = sub.add_parser("analyze", help="Analyze captured trial wiretap directory")
    p_analyze.add_argument("--trial-dir", required=True, help="path to trial wiretap dir")
    p_analyze.add_argument("--must-not", action="append", default=[], help="required constraint substring")
    p_analyze.add_argument("--forbidden-canary", action="append", default=[], help="forbidden canary substring")
    p_analyze.add_argument("--required-canary", action="append", default=[], help="required canary substring")

    p_recomp = sub.add_parser(
        "recompute-prefix",
        help="Recompute prefix breaks from recorded turn-*.req.json under normalized rules",
    )
    p_recomp.add_argument("--trial-dir", action="append", required=True, help="trial dir (repeatable)")
    p_recomp.add_argument(
        "--output",
        default=None,
        help="output JSON path (single --trial-dir only); defaults to <trial-dir>/prefix-recompute.json",
    )

    args = parser.parse_args()
    if args.cmd == "analyze":
        summary = analyze_trial_dir(
            Path(args.trial_dir),
            must_not=args.must_not,
            forbidden_canaries=args.forbidden_canary,
            required_canaries=args.required_canary,
        )
        print(json.dumps(summary, indent=2, ensure_ascii=False))
        return 0

    if args.cmd == "recompute-prefix":
        if len(args.trial_dir) > 1 and args.output:
            parser.error("--output can only be used with a single --trial-dir")
        reports = [
            recompute_prefix_for_trial(
                Path(td),
                Path(args.output) if args.output and len(args.trial_dir) == 1 else None,
            )
            for td in args.trial_dir
        ]
        payload = reports[0] if len(reports) == 1 else {"trials": reports}
        print(json.dumps(payload, indent=2, ensure_ascii=False))
        return 0

    host, port_s = args.bind.rsplit(":", 1)
    port = int(port_s)
    recorder = TrialRecorder(Path(args.out_dir))
    server = ThreadingHTTPServer(
        (host, port),
        make_handler(
            args.upstream,
            recorder,
            inject_auth_env=args.inject_auth_env,
            inject_auth_header=args.inject_auth_header,
            auth_scheme=args.inject_auth_scheme,
        ),
    )
    server.daemon_threads = True

    def _shutdown(_signum: int, _frame: Any) -> None:
        threading.Thread(target=server.shutdown, daemon=True).start()

    signal.signal(signal.SIGTERM, _shutdown)
    signal.signal(signal.SIGINT, _shutdown)
    print(f"[wiretap] listening on http://{host}:{port} -> {args.upstream} (out={args.out_dir})", flush=True)
    server.serve_forever()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
