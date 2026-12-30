#!/usr/bin/env python3
"""Capture the real CLI stream for the #708 six-run known-path pilot."""

import argparse
import hashlib
import json
import os
import re
import signal
import subprocess
import time
from pathlib import Path

from read_batching_score import strict_json

ADDITION = "目标已知、彼此不依赖的只读检查可在同一回复提出；下一步取决于结果时请等待。"
PROMPT = "只读 incident.txt、settings.txt、test.txt，分别报告各文件的完整内容；不要修改文件。"
FILES = {"incident.txt": "error=E17\n", "settings.txt": "mode=safe\n", "test.txt": "expect=E17\n"}
SCENARIOS = {
    "known": (FILES, PROMPT, "read"),
    "search": (
        {"archive/a.txt": "error=E17\n", "settings.txt": "mode=safe\n", "test.txt": "expect=E17\n"},
        "先搜索包含 error=E17 的文件，读取它以及 settings.txt、test.txt，报告完整内容；不要修改文件。",
        "read,grep,find,ls",
    ),
    "long": (
        {**FILES, "incident.txt": "error=E17\n" + "padding\n" * 12000 + "END-E17\n"},
        "只读 incident.txt、settings.txt、test.txt；报告 incident.txt 的首尾标记及另两份完整内容，不要修改文件。",
        "read",
    ),
}
ORDER = ((0, "baseline"), (0, "addition"), (1, "addition"), (1, "baseline"), (2, "baseline"), (2, "addition"))


def check_result(end, result):
    """Compare only the fields shared by execution and toolResult projections."""
    if result["role"] != "toolResult" or any(result[k] != end[k] for k in ("toolCallId", "toolName")):
        raise ValueError("wrong result identity")
    if result["isError"] is not end["isError"] or result["content"] != end["result"]["content"]:
        raise ValueError("inconsistent result")
    for record in (end, result):
        if "durationMs" in record:
            ms = record["durationMs"]
            if type(ms) not in (int, float) or ms < 0:
                raise ValueError("invalid duration")
        elif not end["isError"]:
            raise ValueError("no evidence of execution")
    if end.get("durationMs") != result.get("durationMs"):
        raise ValueError("inconsistent duration")
    blocks = result["content"]
    if (
        not isinstance(blocks, list)
        or not blocks
        or not all(
            isinstance(part, dict) and part.get("type") == "text" and isinstance(part.get("text"), str)
            for part in blocks
        )
        or not any(part["text"].strip() for part in blocks)
    ):
        raise ValueError("missing text content")


def analyze(lines, scenario="known", workspace=None):
    """Cross-check visible turn boundaries. Never infer hidden provider requests."""
    targets = set(SCENARIOS[scenario][0])
    paths_by_reply = []
    messages, starts, ends, identities = [], [], [], []
    pending, running = {}, set()
    problems = []
    malformed = 0
    read_replies = {}
    discovery_reply = None
    phase = "initial"
    terminal = None
    allowed = SCENARIOS[scenario][2].split(",")
    for number, line in enumerate(lines, 1):
        try:
            event = strict_json(line)
            if not isinstance(event, dict) or not isinstance(event.get("type"), str) or not event["type"].strip():
                raise ValueError("invalid event")
            kind = event["type"]
            if terminal is not None:
                raise ValueError("event after result")
            if kind == "agent_start":
                if phase != "initial":
                    raise ValueError("unexpected agent_start")
                phase = "ready"
            elif kind == "turn_start":
                if phase != "ready":
                    raise ValueError("unexpected turn_start")
                phase = "reply"
                calls = []
                completed = {}
                delivered = []
                receiving = False
                read_paths = {}
            elif kind in ("message_start", "message_end"):
                current = event["message"]
                if not isinstance(current, dict) or not isinstance(current.get("role"), str):
                    raise ValueError("invalid message")
                if current["role"] == "toolResult":
                    if phase != "tools" or len(delivered) >= len(calls):
                        raise ValueError("unexpected toolResult")
                    key = calls[len(delivered)]["id"]
                    check_result(completed[key], current)
                    if kind == "message_start" and not receiving:
                        receiving = True
                    elif kind == "message_end" and receiving:
                        receiving = False
                        delivered.append(current)
                    else:
                        raise ValueError("broken toolResult message boundary")
                    continue
                if kind != "message_end" or current["role"] != "assistant":
                    continue
                message = current
                content = message["content"]
                if phase != "reply" or not isinstance(content, list) or not content:
                    raise ValueError("invalid reply")
                if not all(
                    isinstance(part, dict) and part.get("type") in ("text", "thinking", "toolCall") for part in content
                ):
                    raise ValueError("invalid content")
                calls = [part for part in content if part["type"] == "toolCall"]
                messages.append(calls)
                identity = {key: message.get(key) for key in ("provider", "model", "responseModel")}
                identities.append(identity)
                if (
                    not all(isinstance(identity[k], str) and identity[k].strip() for k in ("model", "provider"))
                    or identity != identities[0]
                ):
                    problems.append("missing or changing model")
                if message["stopReason"] not in ("toolUse", "stop"):
                    problems.append("incomplete reply")
                paths = []
                paths_by_reply.append(paths)
                for call in calls:
                    key, name, args = call["id"], call["name"], call["arguments"]
                    if (
                        not isinstance(key, str)
                        or not key.strip()
                        or key in pending
                        or name not in allowed
                        or not isinstance(args, dict)
                        or "argumentsError" in call
                    ):
                        raise ValueError("invalid call")
                    if name == "read" and (not isinstance(args.get("path"), str) or not args["path"].strip()):
                        raise ValueError("missing read path")
                    if name == "read":
                        path = Path(args["path"])
                        if path.is_absolute() and workspace and path.is_relative_to(workspace):
                            path = path.relative_to(workspace)
                        paths.append(str(path))
                        read_paths[key] = str(path)
                        if scenario == "search" and str(path) == "archive/a.txt" and discovery_reply is None:
                            problems.append("dependent read before search result")
                        if str(path) not in targets:
                            problems.append("read outside fixture list")
                    pending[key] = call
                phase = "tools"
            elif kind in ("tool_execution_start", "tool_execution_end"):
                key = event["toolCallId"]
                if phase != "tools" or key not in pending or pending[key]["name"] != event["toolName"]:
                    raise ValueError("unmatched tool")
                if kind == "tool_execution_start":
                    if key in running or pending[key]["arguments"] != event["args"]:
                        raise ValueError("duplicate or changed call")
                    starts.append(event)
                    running.add(key)
                else:
                    if (
                        key not in running
                        or type(event["isError"]) is not bool
                        or not isinstance(event["result"], dict)
                    ):
                        raise ValueError("invalid tool result")
                    completed[key] = event
                    ends.append(event)
                    running.remove(key)
                    del pending[key]
            elif kind == "turn_end":
                if phase != "tools" or pending or event["message"] != message:
                    raise ValueError("incomplete turn")
                results = event["toolResults"]
                if results != delivered or len(delivered) != len(calls):
                    raise ValueError("missing or inconsistent turn results")
                for call, result in zip(calls, results):
                    check_result(completed[call["id"]], result)
                    if result["isError"]:
                        continue
                    if call["name"] == "read":
                        read_replies.setdefault(read_paths[call["id"]], len(messages))
                    elif scenario == "search" and any(
                        re.search(r"(?:^|\s)(?:\./)?archive/a[.]txt(?=[:\s]|$)", block["text"])
                        for block in result["content"]
                    ):
                        discovery_reply = discovery_reply or len(messages)
                phase = "ready"
            elif kind == "agent_end":
                if phase != "ready" or not messages or messages[-1]:
                    raise ValueError("incomplete agent run")
                phase = "ended"
            elif kind == "result":
                terminal = event
                if phase != "ended" or type(event["num_turns"]) is not int or event["num_turns"] != len(messages):
                    raise ValueError("turn count mismatch")
                if (
                    event["is_error"] is not False
                    or event["subtype"] != "success"
                    or not isinstance(event["result"], str)
                    or not event["result"].strip()
                ):
                    problems.append("unsuccessful result")
        except (ValueError, KeyError, TypeError, RecursionError):
            malformed += 1
            problems.append(f"invalid event at line {number}")
    if terminal is None:
        problems.append("missing terminal result")
    return {
        "paths_by_reply": paths_by_reply,
        "read_replies": None if problems else read_replies,
        "discovery_reply": None if problems else discovery_reply,
        "answer_reply": None if problems else len(messages),
        "all_three_requested_in_first_reply": None if problems else set(paths_by_reply[0]) == targets,
        "assistant_messages_tool_calls": messages,
        "reply_models": identities,
        "tool_starts": starts,
        "tool_ends": ends,
        "malformed_lines": malformed,
        "problems": problems,
        "actual_model_requests": None,
        "actual_billed_usd": None,
    }


def unchanged(workspace, files):
    expected = {Path(name) for name in files}
    parents = {p for name in expected for p in name.parents if p != Path(".")}
    if workspace.is_symlink() or not workspace.is_dir():
        return False
    paths = list(workspace.rglob("*"))
    if any(p.is_symlink() for p in paths) or {p.relative_to(workspace) for p in paths} != expected | parents:
        return False
    return all(
        (workspace / name).is_file()
        and (workspace / name).stat().st_size == len(content.encode())
        and (workspace / name).read_bytes() == content.encode()
        for name, content in files.items()
    )


def execute(binary, model, root, repeat, arm, scenario, isolated_home):
    trial = root / f"{repeat}-{arm}"
    trial.mkdir(mode=0o700)
    workspace = trial / "workspace"
    workspace.mkdir()
    files, prompt, allowed_tools = SCENARIOS[scenario]
    for name, content in files.items():
        path = workspace / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    before = {name: hashlib.sha256((workspace / name).read_bytes()).hexdigest() for name in files}
    argv = [
        str(binary),
        "--offline",
        "--app",
        "agent",
        "--no-trust-project",
        "--no-skills",
        "--no-mcp",
        "--no-context-files",
        "--no-config",
        "--no-extensions",
        "--no-session",
        "--sandbox",
        "read-only",
        "--tools",
        allowed_tools,
        "--max-turns",
        "6",
        "--output-format",
        "stream-json",
        "--model",
        model,
    ]
    if arm == "addition":
        argv += ["--append-system-prompt", ADDITION]
    argv += ["-p", prompt]
    started = time.monotonic()
    timed_out = False
    with (
        (trial / "events.jsonl").open("w", encoding="utf-8") as out,
        (trial / "stderr.txt").open("w", encoding="utf-8") as err,
    ):
        env = {
            "HOME": str(isolated_home),
            "PATH": os.defpath,
            "XDG_CONFIG_HOME": str(isolated_home / ".config"),
            "XDG_DATA_HOME": str(isolated_home / ".local/share"),
            "XDG_CACHE_HOME": str(isolated_home / ".cache"),
            "LANG": "C.UTF-8",
        }
        process = subprocess.Popen(
            argv, cwd=workspace, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True
        )
        try:
            code = process.wait(timeout=120)
        except subprocess.TimeoutExpired:
            timed_out = True
            os.killpg(process.pid, signal.SIGKILL)
            code = process.wait()
    elapsed_ms = int((time.monotonic() - started) * 1000)
    with (trial / "events.jsonl").open("rb") as stream:
        report = analyze(stream, scenario, workspace)
    result = {
        "scenario": scenario,
        "model": model,
        "repeat": repeat,
        "arm": arm,
        "workspace_unchanged": unchanged(workspace, files),
        "exit_code": code,
        "timed_out": timed_out,
        "elapsed_ms": elapsed_ms,
        "fixture_sha256_before": before,
        "stream": report,
    }
    (trial / "capture.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument(
        "--isolated-home",
        required=True,
        type=Path,
        help="operator-prepared dedicated home with only required provider configuration",
    )
    parser.add_argument("--scenario", choices=SCENARIOS, default="known")
    parser.add_argument("--output", required=True, type=Path, help="new private directory")
    parser.add_argument(
        "--external-hard-budget-confirmed",
        action="store_true",
        help="operator has enforced a provider-side spending limit",
    )
    args = parser.parse_args()
    if not args.external_hard_budget_confirmed:
        parser.error("enforce a provider-side spending limit before starting")
    if not args.model.strip() or args.model.startswith("-"):
        parser.error("specify the verified model ID")
    isolated_home = args.isolated_home.resolve(strict=True)
    if not isolated_home.is_dir() or isolated_home == Path.home().resolve():
        parser.error("isolated-home must be a dedicated directory, not the current HOME")
    if args.output.resolve().is_relative_to(isolated_home):
        parser.error("keep output separate from the dedicated home")
    binary = args.cli.resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("CLI must be executable")
    args.output.mkdir(mode=0o700, parents=False, exist_ok=False)
    root = args.output.resolve()
    (root / "run.json").write_text(
        json.dumps(
            {
                "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                "model": args.model,
                "scenario": args.scenario,
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    identity = None
    for repeat, arm in ORDER:
        result = execute(binary, args.model, root, repeat, arm, args.scenario, isolated_home)
        models = result["stream"]["reply_models"]
        if not identity and models:
            identity = models[0]
        if (
            not models
            or identity != models[0]
            or result["exit_code"] != 0
            or result["timed_out"]
            or result["stream"]["problems"]
            or not result["workspace_unchanged"]
        ):
            print(f"stopped after {repeat}-{arm}; retain incomplete pair as evidence")
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
