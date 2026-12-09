"""Report native prompt delivery, identity continuity and independent grading in the 48-cell continue cohort."""
import argparse
from collections import Counter
from itertools import product
import hashlib
import json
from pathlib import Path
import re
from tempfile import NamedTemporaryFile
from uuid import UUID

from eval_manifest import index_plan


SUITE = "work-switch-sensitivity-continue-v1"
MODELS = ("workbuddy/deepseek-v4.1-flash", "workbuddy/glm-5.3-flash")
PRODUCTS = ("kiana", "codex", "claude-code")
ORDERS = {"serial": ["a-start", "final", "b-done"], "switch": ["a-start", "b-done", "final"]}
WORK = {"a-start": "A", "b-done": "B", "final": "A"}
PHASE = {"a-start": "a-start", "b-done": "b-done", "final": "a-done"}
DIGEST = re.compile(r"[0-9a-f]{64}")
STATUSES = {"running", "completed", "agent_timeout", "client_error", "infra_error"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verdict(record, phase):
    if record is None:
        return None
    passed = record.get("passed")
    checks = record.get("checks")
    require(record.get("phase") == phase and type(passed) is bool, f"invalid {phase} grader verdict")
    require(isinstance(checks, list) and checks and all(type(c.get("passed")) is bool for c in checks)
            and passed == all(c["passed"] for c in checks), f"inconsistent {phase} grader checks")
    return passed


def analyze_receipt(row, receipt, hashes):
    condition = row["condition"]
    cli = row["product"]
    require(receipt.get("checkpoint_policy") == "continue", "receipt used another policy")
    for field in ("task", "product", "condition", "model"):
        require(receipt.get(field) == row[field], f"receipt {field} mismatch")
    status = receipt["status"]
    require(status in STATUSES, f"unexpected receiver state {status!r}")
    attempts = receipt["delivery_attempts"]
    turns = receipt["turns"]
    order = ORDERS[condition]
    require([a["event"] for a in attempts] == order[:len(attempts)], "unexpected delivery order")
    require([t["event"] for t in turns] == order[:len(turns)], "unexpected native turn order")
    by_event = {t["event"]: t for t in turns}
    acknowledged = []
    for a in attempts:
        event = a["event"]
        require(a["work"] == WORK[event] and a["prompt_sha256"] == hashes[event], "incorrect prompt or work")
        require(a["state"] in {"attempted", "acknowledged"}, "invalid delivery state")
        if a["state"] == "acknowledged":
            acknowledged.append(event)
        else:
            require(a is attempts[-1], "advanced beyond an unacknowledged delivery")
    require(acknowledged == list(by_event), "delivery acknowledgment and native turns disagree")
    for event, t in by_event.items():
        require(t["work"] == WORK[event] and t["product"] == cli, "wrong work or product on native turn")
        UUID(t["session_id"])
        require(type(t["resumed"]) is bool, "missing native resume evidence")
        if cli == "kiana":
            require(type(t["work_id"]) is int and t["work_id"] > 0, "missing Kiana Work ID")
    checkpoints = {phase: verdict(by_event.get(event, {}).get("checkpoint"), phase) for event, phase in PHASE.items()}
    errors = {}
    for event, t in by_event.items():
        if "checkpoint_error" in t:
            error = t["checkpoint_error"]
            phase = PHASE[event]
            require(checkpoints[phase] is None and error.get("phase") == phase and error.get("type"),
                    "invalid checkpoint verifier error")
            errors[phase] = error
    final = verdict(receipt.get("final"), "final")
    if status == "completed":
        require(acknowledged == order and all(v is not None or p in errors for p,v in checkpoints.items()) and final is not None,
                "completed without all deliveries and grades")
        require(type(receipt["reward"]) is int and receipt["reward"] == int(final), "final reward mismatch")
    else:
        require(final is None and receipt.get("reward") is None, "nonterminal or failed turn carries final verdict")

    start, b, end = (by_event.get(event) for event in ("a-start", "b-done", "final"))
    a_continues = None
    if start and end:
        a_continues = (not start["resumed"] and end["resumed"] and start["session_id"] == end["session_id"])
        if cli == "kiana":
            a_continues = a_continues and start["work_id"] == end["work_id"]
    distinct_b = None
    if start and b:
        if cli == "kiana":
            distinct_b = (b["resumed"] and start["session_id"] == b["session_id"] and start["work_id"] != b["work_id"])
        else:
            distinct_b = not b["resumed"] and start["session_id"] != b["session_id"]
    switched_back = None
    if condition == "switch" and end:
        switched_back = a_continues and distinct_b
    mid_failed = any(v is False for v in checkpoints.values())
    row.update(status=status, deliveries=[dict(event=a["event"], work=a["work"], state=a["state"],
                                                prompt_sha256=a["prompt_sha256"]) for a in attempts],
               b_attempted=any(a["event"] == "b-done" for a in attempts), b_acknowledged=b is not None,
               distinct_b=distinct_b, switch_return_verified=switched_back,
               serial_a_continued=a_continues if condition == "serial" else None,
               checkpoints=checkpoints, checkpoint_errors=errors, final_pass=final, mid_failed=mid_failed,
               mid_failed_then_final_pass=mid_failed and final is True,
               native_turns=[{k:t.get(k) for k in ("event", "session_id", "work_id", "resumed")} for t in turns])


def summarize(rows):
    return {
        "planned": len(rows), "observed": sum(r["status"] != "unobserved" for r in rows),
        "statuses": dict(Counter(r["status"] for r in rows)),
        "b_attempted": sum(r.get("b_attempted") is True for r in rows),
        "b_acknowledged": sum(r.get("b_acknowledged") is True for r in rows),
        "distinct_b": sum(r.get("distinct_b") is True for r in rows),
        "switch_return_verified": sum(r.get("switch_return_verified") is True for r in rows),
        "serial_a_continued": sum(r.get("serial_a_continued") is True for r in rows),
        "checkpoints": {p: dict(Counter({key: sum(r.get("checkpoints", {}).get(p) is value for r in rows)
                                   for key, value in (("passed", True), ("failed", False), ("ungraded", None))}))
                        for p in PHASE.values()},
        "mid_failed": sum(r.get("mid_failed") is True for r in rows),
        "mid_failed_final_graded": sum(r.get("mid_failed") is True and r.get("final_pass") is not None for r in rows),
        "mid_failed_then_final_pass": sum(r.get("mid_failed_then_final_pass") is True for r in rows),
        "final_passed": sum(r.get("final_pass") is True for r in rows),
        "final_failed": sum(r.get("final_pass") is False for r in rows),
    }


def gather(root):
    plan_bytes = (root / "plan.json").read_bytes()
    plan = json.loads(plan_bytes)
    ledger = json.loads((root / "trial_plan.json").read_bytes())
    require(plan["suite"] == SUITE and plan["checkpoint_policy"] == "continue", "wrong cohort or policy")
    require(DIGEST.fullmatch(plan["source_formal_plan_sha256"]), "missing source design fingerprint")
    source = Path(plan["source_formal_plan"])
    if source.is_file():
        require(hashlib.sha256(source.read_bytes()).hexdigest() == plan["source_formal_plan_sha256"],
                "source formal plan fingerprint differs")
    trials = list(index_plan(ledger).values())
    require(ledger["run_id"] == root.name and len(trials) == plan["planned_trials"] == 48, "expected 48 linked trials")
    tasks = [t["task"] for t in plan["tasks"]]
    require(len(tasks) == len(set(tasks)) == 4 and set(plan["model_profiles"]) == set(MODELS), "unexpected cohort")
    hashes = plan["prompt_sha256"]
    for task in tasks:
        require(set(hashes[task]) == set(WORK) and all(DIGEST.fullmatch(h) for h in hashes[task].values()),
                "missing frozen prompt digest")
    blocks = {(b["task"], b["model"]): b for b in plan["blocks"]}
    require(len(blocks) == len(plan["blocks"]) == 8 and set(blocks) == set(product(tasks, MODELS)), "incomplete blocks")
    require(len({b["id"] for b in blocks.values()}) == 8, "duplicate block directory")
    for b in blocks.values():
        require(b["repeat"] == 1 and set(b["products"]) == set(PRODUCTS) and set(b["conditions"]) == set(ORDERS)
                and re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9._-]*", b["id"]), "invalid preregistered block")
    expected = set(product(tasks, MODELS, PRODUCTS, ORDERS))
    fixtures = {task["task"]: task["sha256"] for task in plan["tasks"]}
    local_plans = {}
    rows = []
    for trial in trials:
        model = trial["suite"].removeprefix(SUITE + "/")
        key = trial["task"], model, trial["product"], trial["condition"]
        require(trial["repeat"] == 1 and trial["suite"] == SUITE + "/" + model and key in expected, "unplanned cell")
        expected.remove(key)
        block = blocks[trial["task"], model]["id"]
        path = root / block / trial["product"] / trial["condition"] / "receipt.json"
        row = {**trial, "model": model, "receipt": str(path.relative_to(root)), "status": "unobserved"}
        if path.is_file():
            require(path.resolve().is_relative_to(root.resolve()), "receipt path escaped cohort")
            raw = path.read_bytes()
            receipt = json.loads(raw)
            if block not in local_plans:
                block_plan = json.loads((root/block/"plan.json").read_bytes())
                require(block_plan["suite"] == SUITE and block_plan["checkpoint_policy"] == "continue"
                        and block_plan["image"] == plan["image"] and block_plan["model"] == model
                        and block_plan["reasoning_effort"] == plan["reasoning_effort"] == "high"
                        and block_plan["task"] == trial["task"] and block_plan["suite_sha256"] == fixtures[trial["task"]]
                        and block_plan["timeout_seconds"] == plan["timeout_seconds"] and block_plan["network"] == plan["network"]
                        and Counter((t["product"], t["condition"]) for t in block_plan["trials"]) ==
                        Counter(product(PRODUCTS,ORDERS)), "block configuration differs from frozen plan")
                local_plans[block] = block_plan
            require(receipt["image"] == plan["image"] and receipt["timeout_seconds"] == plan["timeout_seconds"],
                    "receipt image or time budget changed")
            require(receipt["wiretap_tag"] == f"{block}__{trial['product']}__{trial['condition']}", "wrong trial tag")
            analyze_receipt(row, receipt, hashes[trial["task"]])
            row["receipt_sha256"] = hashlib.sha256(raw).hexdigest()
        rows.append(row)
    groups = []
    for model, cli, condition in product(MODELS, PRODUCTS, ORDERS):
        members = [r for r in rows if (r["model"], r["product"], r["condition"]) == (model, cli, condition)]
        groups.append(dict(model=model, product=cli, condition=condition, **summarize(members)))
    return dict(suite=SUITE, checkpoint_policy="continue", source_formal_plan_sha256=plan["source_formal_plan_sha256"],
                plan_sha256=hashlib.sha256(plan_bytes).hexdigest(), totals=summarize(rows), groups=groups, trials=rows)


def markdown(report):
    t = report["totals"]
    lines = ["# 工作切换敏感性分析", "",
             "本分析在看到部分正式结果后设定，沿用正式清单每个任务族的第一题，共 48 格。"
             "每个检查点的结果只写入外部回执，后续用户提示按冻结顺序继续投递。原正式评测的分母为 432 格。", "",
             f"48 格中已收到 {t['observed']} 条原始回执。B 提示已尝试发送 {t['b_attempted']} 次，"
             f"其中 {t['b_acknowledged']} 次有原生 CLI 回合确认。独立终验通过 {t['final_passed']} 次，"
             f"失败 {t['final_failed']} 次，其余 {48-t['final_passed']-t['final_failed']} 格尚无终验。",
             "", f"中间里程碑至少失败一次的有 {t['mid_failed']} 格，其中 {t['mid_failed_final_graded']} 格有终验，"
             f"{t['mid_failed_then_final_pass']} 格最终通过。", "",
             "| 模型 | 产品 | 顺序 | 计划 | B 已尝试 | B 已确认 | A 连续性¹ | A 起点通过 | B 通过 | A 完成通过 | 终验通过/已验 | 中途失败后通过 |",
             "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for g in report["groups"]:
        continuity = g["switch_return_verified" if g["condition"] == "switch" else "serial_a_continued"]
        c = g["checkpoints"]
        lines.append(f"| {g['model'].split('/')[-1]} | {g['product']} | {g['condition']} | {g['planned']} | "
                     f"{g['b_attempted']} | {g['b_acknowledged']} | {continuity} | {c['a-start']['passed']} | "
                     f"{c['b-done']['passed']} | {c['a-done']['passed']} | {g['final_passed']}/{g['final_passed']+g['final_failed']} | "
                     f"{g['mid_failed_then_final_pass']} |")
    lines.extend(["", "¹ switch 要求经过独立 B 后恢复 A 的原会话。Kiana 同时核对原 Work。serial 只计连续执行 A。", ""])
    return "\n".join(lines)


def write_report(root: Path):
    root = Path(root)
    result = gather(root)
    for name, contents in (("sensitivity_report.json", json.dumps(result, ensure_ascii=False, indent=2) + "\n"),
                           ("sensitivity_report.md", markdown(result))):
        with NamedTemporaryFile(mode="w", encoding="utf-8", dir=root, delete=False) as f:
            f.write(contents)
        Path(f.name).replace(root / name)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_dir", type=Path)
    print(json.dumps(write_report(parser.parse_args().run_dir)["totals"], ensure_ascii=False))
