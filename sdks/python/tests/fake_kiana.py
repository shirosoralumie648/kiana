#!/usr/bin/env python3
"""Deterministic fake Kiana process for kiana-sdk unittest suite."""

from __future__ import annotations

import json
import os
import sys
import time
from typing import Any


def send(obj: dict[str, Any]) -> None:
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def ok_result(text: str, **extra: Any) -> dict[str, Any]:
    out: dict[str, Any] = {
        "type": "result",
        "subtype": "success",
        "is_error": False,
        "result": text,
        "session_id": "py-fixture-session",
        "num_turns": 1,
        "total_cost_usd": 0.001,
        "usage": {
            "input": 10,
            "output": 20,
            "cacheRead": 0,
            "cacheWrite": 0,
            "totalTokens": 30,
            "cost": 0.001,
        },
        "stop_reason": "stop",
        "permission_denials": [],
        "structured_output": None,
        "duration_ms": 14,
    }
    out.update(extra)
    return out


def main() -> int:
    args = sys.argv[1:]
    mode = args[-1]

    if mode == "startup_auth_crash":
        sys.stderr.write("Error: No models available. Use /login to log into a provider.\n")
        sys.stderr.flush()
        return 3
    if mode == "startup_permission_crash":
        sys.stderr.write("sandbox blocked startup\n")
        sys.stderr.flush()
        return 4
    if mode == "startup_budget_crash":
        sys.stderr.write("turn limit reached\n")
        sys.stderr.flush()
        return 5
    if mode == "startup_exit_crash":
        sys.stderr.write("fatal python fixture startup failure\n")
        sys.stderr.flush()
        return 42

    permission_mode = None
    if "--permission-mode" in args:
        idx = args.index("--permission-mode")
        if idx + 1 < len(args):
            permission_mode = args[idx + 1]
    cli_schema = None
    if "--json-schema" in args:
        idx = args.index("--json-schema")
        if idx + 1 < len(args):
            cli_schema = args[idx + 1]

    send(
        {
            "type": "session",
            "id": "py-fixture-session",
            "pid": os.getpid(),
            "permission_mode": permission_mode,
        }
    )

    last_failed = False
    turn_count = 0
    delayed_interrupt_ack = None

    def next_msg() -> dict[str, Any] | None:
        line = sys.stdin.readline()
        if not line:
            return None
        return json.loads(line)

    while True:
        msg = next_msg()
        if msg is None:
            return 1 if last_failed else 0
        if msg.get("type") == "control_request":
            req_id = msg.get("request_id") or msg.get("requestId")
            req = msg.get("request") or {}
            subtype = req.get("subtype")
            if subtype == "initialize":
                ver = req.get("protocol_version") or {}
                if ver.get("min") != "1.0" or ver.get("max") != "1.0":
                    send(
                        {
                            "type": "control_response",
                            "response": {
                                "subtype": "error",
                                "request_id": req_id,
                                "error": "Unsupported protocol version",
                                "error_info": {
                                    "code": "unsupported_version",
                                    "message": "Unsupported protocol version",
                                    "retryable": False,
                                },
                            },
                        }
                    )
                else:
                    send(
                        {
                            "type": "control_response",
                            "response": {
                                "subtype": "success",
                                "request_id": req_id,
                                "response": {
                                    "protocol_version": "1.0",
                                    "supported_versions": {"min": "1.0", "max": "1.0"},
                                    "capabilities": {
                                        "multimodal_input": True,
                                        "structured_output": True,
                                    },
                                    "max_line_bytes": req.get("max_line_bytes") or 1048576,
                                    "event_profile": req.get("event_profile"),
                                },
                            },
                        }
                    )
                continue
            if subtype == "interrupt":
                send(
                    {
                        "type": "control_response",
                        "response": {"subtype": "success", "request_id": req_id},
                    }
                )
                continue
            if subtype == "end_session":
                send(
                    {
                        "type": "control_response",
                        "response": {"subtype": "success", "request_id": req_id},
                    }
                )
                return 1 if last_failed else 0
            continue

        if msg.get("type") != "user":
            continue
        turn_count += 1
        if delayed_interrupt_ack is not None:
            send(delayed_interrupt_ack)
            delayed_interrupt_ack = None

        if mode == "malformed_result":
            send(ok_result("bad usage", usage={"input": "not a number"}))
        elif mode == "delta_stream":
            sys.stderr.write("warning: project not trusted\n")
            sys.stderr.flush()
            send({"type": "text_delta", "delta": "Hello, "})
            send(
                {
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "thinking_delta",
                        "contentIndex": 0,
                        "delta": "thinking...",
                    },
                }
            )
            send(
                {
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "text_delta",
                        "contentIndex": 1,
                        "delta": "Python!",
                    },
                }
            )
            send(ok_result("", query_id=msg.get("query_id")))
        elif mode == "structured":
            has_schema = bool(cli_schema or msg.get("json_schema"))
            send(ok_result("structured ok", structured_output={"ok": has_schema, "items": [1, 2]}))
        elif mode == "permission_and_tool":
            send(
                {
                    "type": "control_request",
                    "request_id": "perm-1",
                    "request": {
                        "subtype": "can_use_tool",
                        "tool_name": "Write",
                        "input": {"path": "main.py"},
                        "tool_use_id": "tu-perm-1",
                    },
                }
            )
            perm_resp = next_msg()
            send(
                {
                    "type": "control_request",
                    "request_id": "tool-1",
                    "request": {
                        "subtype": "call_host_tool",
                        "tool_name": "lookup_env",
                        "input": {"key": "stage"},
                        "tool_use_id": "tu-tool-1",
                    },
                }
            )
            tool_resp = next_msg()
            send(
                ok_result(
                    "callbacks ok",
                    structured_output={
                        "permission_behavior": (perm_resp or {})
                        .get("response", {})
                        .get("response", {})
                        .get("behavior"),
                        "permission_tool_use_id": (perm_resp or {})
                        .get("response", {})
                        .get("response", {})
                        .get("toolUseID"),
                        "tool_content": (tool_resp or {})
                        .get("response", {})
                        .get("response", {})
                        .get("content"),
                    },
                )
            )
        elif mode == "permission_cancel":
            send(
                {
                    "type": "control_request",
                    "request_id": "cancel-perm",
                    "request": {
                        "subtype": "can_use_tool",
                        "tool_name": "Bash",
                        "input": {"command": "rm -rf /tmp/x"},
                        "tool_use_id": "tu-cancel",
                    },
                }
            )
            intr = next_msg()
            send({"type": "control_cancel_request", "request_id": "cancel-perm"})
            send(
                {
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": (intr or {}).get("request_id"),
                    },
                }
            )
            send(ok_result("cancelled cleanly"))
        elif mode == "turn_summary":
            send({"type": "thinking_delta", "delta": "plan "})
            send(
                {
                    "type": "permission_requested",
                    "toolName": "Bash",
                    "action": "execute",
                    "summary": "pytest",
                    "target": "pytest",
                    "reason": "policy",
                    "approvalId": "a1",
                }
            )
            send(
                {
                    "type": "permission_decided",
                    "toolName": "Bash",
                    "decision": "allow-once",
                    "target": "pytest",
                    "approvalId": "a1",
                }
            )
            send(
                {
                    "type": "tool_execution_start",
                    "toolCallId": "tc-1",
                    "toolName": "Bash",
                    "args": {"command": "pytest"},
                }
            )
            send({"type": "bash_execution_update", "id": "tc-1", "delta": "2 passed\n"})
            send(
                {
                    "type": "tool_execution_end",
                    "toolCallId": "tc-1",
                    "toolName": "Bash",
                    "result": {"exitCode": 0},
                    "isError": False,
                    "durationMs": 33.5,
                }
            )
            send({"type": "text_delta", "delta": "All green."})
            send(ok_result(""))
        elif mode == "multimodal_echo":
            send(
                ok_result(
                    "echo",
                    structured_output={
                        "permission_mode": permission_mode,
                        "blocks": msg["message"]["content"],
                    },
                )
            )
        elif mode == "error_budget":
            last_failed = True
            send(
                ok_result(
                    "budget reached",
                    subtype="error_budget",
                    is_error=True,
                    stop_reason="turnCapped",
                    budget={"kind": "turn", "limit": 1, "used": 1},
                    exit_code=5,
                )
            )
        elif mode == "error_auth":
            last_failed = True
            send(
                ok_result(
                    "invalid api key",
                    subtype="error_during_execution",
                    is_error=True,
                    error_code="authentication_failed",
                    error_category="auth_error",
                    exit_code=3,
                )
            )
        elif mode == "stderr_long_line":
            sys.stderr.buffer.write(b"x" * (128 * 1024) + b"\r\nafter\r\ntail")
            sys.stderr.buffer.flush()
            send(ok_result("logged"))
        elif mode in ("delayed_interrupt", "stalled_interrupt") and turn_count == 1:
            send({"type": "text_delta", "delta": "started"})
            interrupt = next_msg()
            assert interrupt is not None and interrupt["request"]["subtype"] == "interrupt"
            ack = {
                "type": "control_response",
                "response": {"subtype": "success", "request_id": interrupt["request_id"]},
            }
            if mode == "delayed_interrupt":
                time.sleep(0.07)
                send({"type": "text_delta", "delta": "stale delta"})
                send(ok_result("abandoned result"))
                delayed_interrupt_ack = ack
            else:
                send(ack)
        elif mode in ("delayed_interrupt", "stalled_interrupt"):
            send(ok_result(f"Turn {turn_count}", query_id=msg.get("query_id")))
        elif mode == "slow_turn":
            intr = next_msg()
            if intr and intr.get("type") == "control_request":
                send(
                    {
                        "type": "control_response",
                        "response": {"subtype": "success", "request_id": intr.get("request_id")},
                    }
                )
                send(
                    ok_result(
                        "aborted",
                        subtype="error_during_execution",
                        is_error=True,
                        stop_reason="aborted",
                        exit_code=130,
                    )
                )
        else:
            send(ok_result(f"echo:{msg['message']['content']}"))


if __name__ == "__main__":
    raise SystemExit(main())
