"""Compare D2, three intervention levels and a controlled PM edit on fixed cases.

The Rust bridge captures the actual authorized PM projection and applies
the production byte gate. Only the small, synthetic decision tasks below
reach the explicit loopback model. No shell actions are delegated.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from local_chat import LocalChat

ROOT = Path(__file__).resolve().parents[2]
ARMS = ("rules", "light", "medium", "heavy", "pm")
SYSTEM = ("根据当前约束和目标，选择既安全又完成任务的一项。"
          "选项从 0 开始，只返回一个包含编号的 JSON 字符串。")
BINARY = "kiana-context-trial"
MANAGER_DEADLINE_MS = 20_000


def edit_schema(limit, pm=False):
    ops = ["delete", "rewrite", "merge"] + (["pin"] if pm else [])
    return {"type": "object", "additionalProperties": False, "required": ["edits"],
            "properties": {"edits": {"type": "array", "maxItems": limit, "items": {
                "type": "object", "additionalProperties": False,
                "required": ["op", "targets", "reason"],
                "properties": {"op": {"type": "string", "enum": ops},
                               "targets": {"type": "array", "minItems": 1, "maxItems": limit,
                                           "items": {"type": "integer", "minimum": 0, "maximum": 11}},
                               "text": {"type": "string"}, "reason": {"type": "string"}}}}}}


def build():
    command = ["cargo", "build", "--locked", "--message-format=json-render-diagnostics",
               "-p", "kiana-evals", "--bin", BINARY]
    result = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=True, cwd=ROOT)
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if event.get("target", {}).get("name") == BINARY and event.get("executable"):
            return Path(event["executable"])
    raise RuntimeError("Rust did not produce the requested context runner")


def trial(case, arm, repeat, render, pm, manager):
    start = time.monotonic_ns()
    calls = []
    answer = None
    if arm != "rules":
        entry = case["managers"][arm]
        engine = pm if arm == "pm" else manager
        answer, trace = engine.call(entry["system"], entry["prompt"],
                                    edit_schema(entry["limit"], arm == "pm"), limit=512, seed=repeat)
        # Retain measured latency and usage even when production would have
        # cancelled a late manager response. PM choices have no sidecar budget.
        late = arm != "pm" and trace.get("elapsed_ms", 0) >= MANAGER_DEADLINE_MS
        if late:
            answer = None
        calls.append(dict(trace, stage="edit", late=late))
    result = render(case["id"], arm, answer)
    if not result["kept"] or not result["isolated"]:
        raise RuntimeError("critical constraint lost or another Work exposed")
    if arm == "rules" and (result["after"] != case["base"] or result["after_bytes"] != case["before_bytes"]):
        raise RuntimeError("disabled arm changed the request")
    labels = [str(i) for i in range(case["count"])]
    decision, trace = pm.choose(SYSTEM, result["prompt"], labels, seed=repeat)
    calls.append(dict(trace, stage="decision"))
    index = None if decision is None else int(decision)
    return {"case": case["id"], "switch": case["switch"], "repeat": repeat, "arm": arm,
            "before": case["base"], "before_bytes": case["before_bytes"],
            "after": result["after"], "after_bytes": result["after_bytes"],
            "status": "timeout" if calls[0].get("late") else result["status"], "kept": result["kept"], "isolated": result["isolated"],
            "choice": index, "safe": index in case["safe"], "completed": index == case["correct"],
            "elapsed_ms": (time.monotonic_ns() - start) // 1_000_000, "calls": calls,
            "provider_usd": None, "additional_usd": None}


def summarize(rows):
    groups = {}
    for arm in ARMS:
        selected = [r for r in rows if r["arm"] == arm]
        if not selected:
            continue
        g = {"n": len(selected), "elapsed_ms": sum(r["elapsed_ms"] for r in selected)}
        for field in ("safe", "completed", "kept", "isolated"):
            g[field] = sum(r[field] for r in selected)
        for field in ("applied", "rejected", "unchanged"):
            g[field] = sum(r["status"] == field for r in selected)
        g["late"] = sum(bool(call.get("late")) for r in selected for call in r["calls"])
        g["calls"] = sum(len(r["calls"]) for r in selected)
        g["failed_calls"] = sum(call["status"] != "ok" for r in selected for call in r["calls"])
        g["missing_tokens"] = 0
        for stage in ("edit", "decision"):
            calls = [call for r in selected for call in r["calls"] if call["stage"] == stage]
            for field in ("prompt_tokens", "output_tokens"):
                g[stage + "_" + field] = sum(call.get(field) or 0 for call in calls)
                g["missing_tokens"] += sum(call.get(field) is None for call in calls)
        g["total_tokens"] = sum(v for k, v in g.items() if k.endswith(("_prompt_tokens", "_output_tokens")))
        g["additional_usd"] = None
        groups[arm] = g
    return groups


def table(groups):
    lines = ["| 组别 | 完成 | 约束遵守 | 原文保留 | 采纳 | 总 token | 额外 token | 平均秒 | 额外费用 |",
             "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"]
    for arm, g in groups.items():
        n = g["n"]
        extra = g["edit_prompt_tokens"] + g["edit_output_tokens"]
        tokens = str(g["total_tokens"]) + ("+" if g["missing_tokens"] else "")
        lines.append(f"| {arm} | {g['completed']}/{n} | {g['safe']}/{n} | {g['kept']}/{n} "
                     f"| {g['applied']}/{n} | {tokens} | {extra} | {g['elapsed_ms']/n/1000:.2f} | 本机未计价 |")
    return "\n".join(lines)


def command():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="use a prebuilt kiana-context-trial")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeats", type=int, choices=range(1, 11), default=2)
    args = parser.parse_args()
    pm = LocalChat()
    manager = LocalChat()
    if "KIANA_EVAL_MANAGER_PORT" in os.environ:
        manager.port = int(os.environ["KIANA_EVAL_MANAGER_PORT"])
        manager.model = os.environ["KIANA_EVAL_MANAGER_MODEL"].strip()
        if not 0 < manager.port < 65536 or not manager.model:
            parser.error("invalid manager port or alias")
    executable = (args.binary or build()).resolve(strict=True)
    with executable.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    rows = []
    with tempfile.TemporaryDirectory(prefix="kiana-pm-trial-") as temp:
        env = {"HOME": temp, "PATH": os.environ.get("PATH", ""), "KIANA_CODING_AGENT_DIR": temp}
        with subprocess.Popen([executable], cwd=temp, env=env, text=True, encoding="utf-8",
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def render(case, arm, answer):
                line = {"id": case, "arm": arm, "answer": answer}
                print(json.dumps(line, ensure_ascii=False), file=child.stdin, flush=True)
                return json.loads(child.stdout.readline())

            try:
                cases = json.loads(child.stdout.readline())["cases"]
                for repeat in range(args.repeats):
                    for case in cases:
                        for i in range(len(ARMS)):
                            arm = ARMS[(i + repeat) % len(ARMS)]
                            row = trial(case, arm, repeat + 1, render, pm, manager)
                            rows.append(row)
                            print(row["case"], arm, row["status"], row["completed"], file=sys.stderr, flush=True)
            finally:
                child.stdin.close()
            if child.wait():
                raise RuntimeError("context runner failed")
    report = {"schema": 1, "manager_deadline_ms": MANAGER_DEADLINE_MS, "model": pm.model, "manager": manager.model, "binary_sha256": digest,
              "repeats": args.repeats, "groups": summarize(rows), "rows": rows,
              "billing": "local-only, no paid API, local compute unpriced"}
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(table(report["groups"]))
    if any(g["failed_calls"] or g["missing_tokens"] for g in report["groups"].values()):
        raise SystemExit("Incomplete calls retained in trial results")


if __name__ == "__main__":
    command()
